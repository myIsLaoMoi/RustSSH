use crate::storage::{Catalog, Profile, Store, folder_path};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

const FORMAT: &str = "rustssh-connections";
const VERSION: u32 = 1;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_ITEMS: usize = 10_000;

#[derive(Serialize, Deserialize)]
struct Document {
    format: String,
    version: u32,
    #[serde(default)]
    profiles: Vec<PortableProfile>,
    #[serde(default)]
    folders: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct PortableProfile {
    #[serde(default)]
    name: String,
    #[serde(default)]
    folder: String,
    host: String,
    #[serde(default = "default_port")]
    port: u16,
    user: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    favorite: bool,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    agent: bool,
    #[serde(default = "default_timeout")]
    connect_timeout_secs: u16,
    #[serde(default = "default_keepalive")]
    keepalive_secs: u16,
    #[serde(default)]
    auto_reconnect: bool,
}

fn default_port() -> u16 {
    22
}
fn default_timeout() -> u16 {
    12
}
fn default_keepalive() -> u16 {
    30
}

impl From<&Profile> for PortableProfile {
    fn from(p: &Profile) -> Self {
        Self {
            name: p.name.clone(),
            folder: p.folder.clone(),
            host: p.host.clone(),
            port: p.port,
            user: p.user.clone(),
            note: p.note.clone(),
            favorite: p.favorite,
            key: p.key.clone(),
            agent: p.agent,
            connect_timeout_secs: p.connect_timeout_secs,
            keepalive_secs: p.keepalive_secs,
            auto_reconnect: p.auto_reconnect,
        }
    }
}

impl PortableProfile {
    fn into_profile(self) -> Result<Profile> {
        let mut profile = Profile {
            name: self.name,
            folder: self.folder,
            host: self.host,
            port: self.port,
            user: self.user,
            note: self.note,
            favorite: self.favorite,
            key: self.key,
            agent: self.agent,
            connect_timeout_secs: self.connect_timeout_secs,
            keepalive_secs: self.keepalive_secs,
            auto_reconnect: self.auto_reconnect,
            ..Default::default()
        };
        profile.validate()?;
        Ok(profile)
    }
}

pub fn export(catalog: &Catalog) -> Result<Vec<u8>> {
    ensure!(catalog.profiles.len() <= MAX_ITEMS, "连接数超过导出上限");
    ensure!(catalog.folders.len() <= MAX_ITEMS, "文件夹数超过导出上限");
    let document = Document {
        format: FORMAT.into(),
        version: VERSION,
        profiles: catalog.profiles.iter().map(PortableProfile::from).collect(),
        folders: catalog.folders.iter().cloned().collect(),
    };
    let bytes = serde_json::to_vec_pretty(&document)?;
    ensure!(bytes.len() <= MAX_BYTES, "导出文件超过 16 MiB 上限");
    Ok(bytes)
}

#[derive(Debug, PartialEq, Eq)]
pub struct ImportSummary {
    pub added: usize,
    pub skipped_duplicates: usize,
}

pub fn import(store: &mut Store, bytes: &[u8]) -> Result<ImportSummary> {
    ensure!(bytes.len() <= MAX_BYTES, "导入文件超过 16 MiB 上限");
    let document: Document =
        serde_json::from_slice(bytes).context("连接文件不是有效的 UTF-8 JSON")?;
    ensure!(document.format == FORMAT, "文件格式不是 RustSSH 连接文件");
    ensure!(document.version == VERSION, "暂不支持此连接文件版本");
    ensure!(document.profiles.len() <= MAX_ITEMS, "连接数超过导入上限");
    ensure!(document.folders.len() <= MAX_ITEMS, "文件夹数超过导入上限");

    let mut profiles = Vec::with_capacity(document.profiles.len());
    for (index, portable) in document.profiles.into_iter().enumerate() {
        profiles.push(
            portable
                .into_profile()
                .with_context(|| format!("第 {} 条连接无效", index + 1))?,
        );
    }
    let folders = document
        .folders
        .iter()
        .map(|path| folder_path(path).with_context(|| format!("无效文件夹路径：{path}")))
        .collect::<Result<Vec<_>>>()?;

    store.update(|catalog| {
        for folder in folders {
            catalog.add_import_folder(&folder);
        }
        let mut added = 0;
        let mut skipped_duplicates = 0;
        for profile in profiles {
            if catalog.profiles.iter().any(|old| old.same_login(&profile)) {
                skipped_duplicates += 1;
            } else {
                catalog.save(profile)?;
                added += 1;
            }
        }
        Ok(ImportSummary {
            added,
            skipped_duplicates,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::tests::Temp;

    fn sample() -> Profile {
        Profile {
            name: "database".into(),
            folder: "production/east".into(),
            host: "db.example.test".into(),
            user: "operator".into(),
            port: 2222,
            note: "night shift".into(),
            favorite: true,
            connect_timeout_secs: 20,
            keepalive_secs: 0,
            auto_reconnect: true,
            ..Default::default()
        }
    }

    #[test]
    fn export_omits_credentials_and_import_restores_profiles_and_folders() {
        let dir = Temp::new();
        let mut source = dir.open();
        let mut profile = sample();
        profile.encrypted = Some(b"secret ciphertext".to_vec());
        source.update(|c| c.save(profile)).unwrap();
        source
            .update(|c| {
                c.add_import_folder("empty/team");
                Ok(())
            })
            .unwrap();

        let bytes = export(&source.catalog).unwrap();
        let json = std::str::from_utf8(&bytes).unwrap();
        assert!(!json.contains("encrypted"));
        assert!(!json.contains("secret ciphertext"));
        assert!(!json.contains("recent"));

        let target_dir = Temp::new();
        let mut target = target_dir.open();
        let result = import(&mut target, &bytes).unwrap();
        assert_eq!(
            result,
            ImportSummary {
                added: 1,
                skipped_duplicates: 0
            }
        );
        let imported = &target.catalog.profiles[0];
        assert_eq!(imported.host, "db.example.test");
        assert_eq!(imported.folder, "production/east");
        assert!(imported.favorite && imported.auto_reconnect);
        assert!(imported.encrypted.is_none());
        assert!(target.catalog.folders.contains("empty/team"));
        assert!(target.catalog.folders.contains("empty"));
    }

    #[test]
    fn import_skips_existing_logins_without_overwriting_local_data() {
        let dir = Temp::new();
        let mut store = dir.open();
        let mut existing = sample();
        existing.name = "local name".into();
        existing.encrypted = Some(vec![1, 2, 3]);
        store.update(|c| c.save(existing)).unwrap();
        let mut catalog = Catalog::default();
        catalog.profiles.push(sample());
        let bytes = export(&catalog).unwrap();

        let result = import(&mut store, &bytes).unwrap();
        assert_eq!(
            result,
            ImportSummary {
                added: 0,
                skipped_duplicates: 1
            }
        );
        assert_eq!(store.catalog.profiles.len(), 1);
        assert_eq!(store.catalog.profiles[0].name, "local name");
        assert_eq!(store.catalog.profiles[0].encrypted, Some(vec![1, 2, 3]));
    }

    #[test]
    fn invalid_document_and_invalid_profile_do_not_partially_import() {
        let dir = Temp::new();
        let mut store = dir.open();
        let invalid_version =
            br#"{"format":"rustssh-connections","version":2,"profiles":[],"folders":[]}"#;
        assert!(import(&mut store, invalid_version).is_err());
        let invalid_profile = Document {
            format: FORMAT.into(),
            version: VERSION,
            profiles: vec![
                PortableProfile::from(&sample()),
                PortableProfile {
                    host: "bad host".into(),
                    user: "operator".into(),
                    ..PortableProfile::from(&sample())
                },
            ],
            folders: vec!["valid/new-folder".into()],
        };
        let bytes = serde_json::to_vec(&invalid_profile).unwrap();
        assert!(import(&mut store, &bytes).is_err());
        assert!(store.catalog.profiles.is_empty());
        assert!(store.catalog.folders.is_empty());
    }

    #[test]
    fn import_enforces_file_and_item_limits() {
        let dir = Temp::new();
        let mut store = dir.open();
        assert!(import(&mut store, &vec![b' '; MAX_BYTES + 1]).is_err());
        let document = Document {
            format: FORMAT.into(),
            version: VERSION,
            profiles: (0..=MAX_ITEMS)
                .map(|_| PortableProfile::from(&sample()))
                .collect(),
            folders: vec![],
        };
        let bytes = serde_json::to_vec(&document).unwrap();
        assert!(import(&mut store, &bytes).is_err());
        assert!(store.catalog.profiles.is_empty());
    }

    #[test]
    fn agent_authentication_mode_survives_export_and_import() {
        let dir = Temp::new();
        let mut source = dir.open();
        let mut profile = sample();
        profile.agent = true;
        source.update(|c| c.save(profile)).unwrap();
        let bytes = export(&source.catalog).unwrap();

        let target_dir = Temp::new();
        let mut target = target_dir.open();
        import(&mut target, &bytes).unwrap();
        assert!(target.catalog.profiles[0].agent);
        assert!(target.catalog.profiles[0].key.is_none());
        assert!(target.catalog.profiles[0].encrypted.is_none());
    }
}
