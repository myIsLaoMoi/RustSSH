use anyhow::{Context, Result, ensure};
use redb::{Database, TableDefinition};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub id: u64,
    pub name: String,
    pub folder: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub note: String,
    pub favorite: bool,
    pub key: Option<String>,
    pub agent: bool,
    pub encrypted: Option<Vec<u8>>,
    pub connect_timeout_secs: u16,
    pub keepalive_secs: u16,
    pub auto_reconnect: bool,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            id: 0,
            name: String::new(),
            folder: String::new(),
            host: String::new(),
            port: 22,
            user: String::new(),
            note: String::new(),
            favorite: false,
            key: None,
            agent: false,
            encrypted: None,
            connect_timeout_secs: 12,
            keepalive_secs: 30,
            auto_reconnect: false,
        }
    }
}

impl Profile {
    pub fn endpoint(&self) -> String {
        format!("[{}]:{}", self.host.to_ascii_lowercase(), self.port)
    }
    pub fn label(&self) -> String {
        format!("{}@{}:{}", self.user, self.host, self.port)
    }
    pub fn same_login(&self, p: &Self) -> bool {
        self.endpoint() == p.endpoint()
            && self.user == p.user
            && self.key == p.key
            && self.agent == p.agent
    }
    pub fn validate(&mut self) -> Result<()> {
        self.host = self.host.trim().to_owned();
        self.user = self.user.trim().to_owned();
        self.name = self.name.trim().to_owned();
        self.folder = folder_path(&self.folder)?;
        ensure!(
            !self.host.is_empty()
                && !self
                    .host
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control() || "/\\[]@".contains(c))
                && (!self.host.contains(':') || self.host.parse::<std::net::Ipv6Addr>().is_ok()),
            "请输入主机名或 IP 地址，端口请单独填写"
        );
        ensure!(self.port > 0, "端口应在 1 到 65535 之间");
        ensure!(!self.user.is_empty(), "请输入用户名");
        ensure!(
            !self.agent || self.key.is_none(),
            "SSH Agent 认证不能同时指定私钥文件"
        );
        ensure!(
            (3..=120).contains(&self.connect_timeout_secs),
            "连接超时应在 3 到 120 秒之间"
        );
        ensure!(
            self.keepalive_secs <= 3600,
            "Keepalive 间隔应在 0 到 3600 秒之间"
        );
        if self.name.is_empty() {
            self.name = self.host.clone();
        }
        if let Some(path) = &self.key {
            ensure!(!path.trim().is_empty(), "请选择私钥文件");
            self.encrypted = None;
        }
        if self.agent {
            self.encrypted = None;
        }
        Ok(())
    }
    pub fn protect(&mut self, password: &str) -> Result<()> {
        ensure!(
            self.key.is_none() && !password.is_empty(),
            "请输入需要保存的密码"
        );
        self.encrypted = Some(dpapi(password.as_bytes(), &self.label(), true)?);
        Ok(())
    }
    pub fn password(&self) -> Result<Zeroizing<String>> {
        let data = self.encrypted.as_deref().context("没有保存密码")?;
        let bytes = Zeroizing::new(
            dpapi(data, &self.label(), false)
                .context("无法解密，请在原 Windows 账户下打开或重新输入密码")?,
        );
        Ok(Zeroizing::new(std::str::from_utf8(&bytes)?.to_owned()))
    }
}

// Bind each blob to the current Windows user and the specific SSH login.
fn dpapi(data: &[u8], login: &str, protect: bool) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    fn blob(bytes: &[u8]) -> Result<CRYPT_INTEGER_BLOB> {
        Ok(CRYPT_INTEGER_BLOB {
            cbData: bytes.len().try_into()?,
            pbData: bytes.as_ptr().cast_mut(),
        })
    }
    let input = blob(data)?;
    let entropy = blob(login.as_bytes())?;
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: input slices stay valid through the synchronous calls. DPAPI owns
    // the returned allocation until we wipe and release it with LocalFree.
    unsafe {
        let ok = if protect {
            CryptProtectData(
                &input,
                null(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        ensure!(!out.pbData.is_null(), "DPAPI 未返回数据");
        let buf = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let copy = buf.to_vec();
        buf.zeroize();
        LocalFree(out.pbData.cast());
        Ok(copy)
    }
}

pub fn folder_path(path: &str) -> Result<String> {
    let parts: Vec<_> = path
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    ensure!(
        parts
            .iter()
            .all(|s| !matches!(*s, "." | "..") && !s.contains('\\')),
        "用 / 分隔文件夹，请勿使用 . 或 .."
    );
    Ok(parts.join("/"))
}
pub fn inside(path: &str, parent: &str) -> bool {
    parent.is_empty()
        || path == parent
        || path
            .strip_prefix(parent)
            .is_some_and(|s| s.starts_with('/'))
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Catalog {
    next_id: u64,
    pub profiles: Vec<Profile>,
    pub folders: BTreeSet<String>,
    pub recent: Vec<u64>,
}
impl Catalog {
    pub fn get(&self, id: u64) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.id == id)
    }
    fn add_parents(&mut self, path: &str) {
        for (i, _) in path.match_indices('/') {
            self.folders.insert(path[..i].to_owned());
        }
        if !path.is_empty() {
            self.folders.insert(path.to_owned());
        }
    }
    pub(crate) fn add_import_folder(&mut self, path: &str) {
        self.add_parents(path);
    }
    pub fn folder(&mut self, old: &str, new: &str) -> Result<String> {
        let new = folder_path(new)?;
        ensure!(
            !new.is_empty() && !self.folders.contains(&new),
            "文件夹名称为空或已存在"
        );
        if !old.is_empty() {
            ensure!(
                self.folders.contains(old) && !inside(&new, old),
                "不能移动到自身的子目录"
            );
            let rename = |path: &mut String| {
                if inside(path, old) {
                    path.replace_range(..old.len(), &new)
                }
            };
            self.folders = std::mem::take(&mut self.folders)
                .into_iter()
                .map(|mut f| {
                    rename(&mut f);
                    f
                })
                .collect();
            for p in &mut self.profiles {
                rename(&mut p.folder);
            }
        }
        self.add_parents(&new);
        Ok(new)
    }
    pub fn remove_folder(&mut self, path: &str) -> Result<()> {
        ensure!(
            !self.profiles.iter().any(|p| inside(&p.folder, path))
                && !self.folders.iter().any(|f| f != path && inside(f, path)),
            "请先移走连接和子文件夹"
        );
        self.folders.remove(path);
        Ok(())
    }
    pub fn save(&mut self, mut p: Profile) -> Result<Profile> {
        p.validate()?;
        self.add_parents(&p.folder);
        if p.id == 0 {
            self.next_id += 1;
            p.id = self.next_id;
            self.profiles.push(p.clone());
        } else {
            let old = self
                .profiles
                .iter_mut()
                .find(|x| x.id == p.id)
                .context("连接已删除")?;
            if !old.same_login(&p) {
                self.recent.retain(|id| *id != p.id);
            }
            *old = p.clone();
        }
        Ok(p)
    }
    pub fn remove(&mut self, id: u64) {
        self.profiles.retain(|p| p.id != id);
        self.recent.retain(|i| *i != id);
    }
    pub fn record(&mut self, p: &Profile) {
        if self.get(p.id).is_some_and(|x| x.same_login(p)) {
            self.recent.retain(|i| *i != p.id);
            self.recent.insert(0, p.id);
            self.recent.truncate(30);
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub terminal: crate::preferences::Preferences,
    pub show_manager: bool,
}
const TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("catalog");
pub struct Store {
    db: Database,
    dir: PathBuf,
    pub catalog: Catalog,
    pub commands: Vec<crate::commands::Command>,
    pub settings: Settings,
}

fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes)?;
    fs::rename(tmp, path)?;
    Ok(())
}

impl Store {
    pub fn open(dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&dir)?;
        let db = Database::builder()
            .set_cache_size(2 * 1024 * 1024)
            .create(dir.join("rustssh.redb"))
            .context("无法打开连接库，请检查目录权限，或关闭同一目录下的另一个 RustSSH")?;
        let tx = db.begin_write()?;
        let (catalog, commands) = {
            let table = tx.open_table(TABLE)?;
            use redb::ReadableTable;
            let catalog = match table.get("v1")? {
                Some(v) => serde_json::from_slice(v.value()).context("连接库格式错误")?,
                None => Catalog::default(),
            };
            let commands = match table.get("commands-v1")? {
                Some(v) => serde_json::from_slice(v.value()).context("常用命令格式错误")?,
                None => vec![],
            };
            (catalog, commands)
        };
        tx.commit()?;
        let path = dir.join("config.toml");
        let mut settings: Settings = if path.try_exists()? {
            toml::from_str(&fs::read_to_string(path)?).context("config.toml 配置错误")?
        } else {
            let s = Settings {
                show_manager: true,
                terminal: Default::default(),
            };
            replace(&path, toml::to_string(&s)?.as_bytes())?;
            s
        };
        settings.terminal.normalize();
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("known_hosts"))?;
        Ok(Self {
            dir,
            db,
            catalog,
            commands,
            settings,
        })
    }
    pub fn startup(&mut self, show_manager: bool) -> Result<()> {
        self.save_settings(Settings {
            show_manager,
            ..self.settings.clone()
        })
    }
    pub fn save_commands(&mut self, commands: Vec<crate::commands::Command>) -> Result<()> {
        let bytes = serde_json::to_vec(&commands)?;
        let tx = self.db.begin_write()?;
        tx.open_table(TABLE)?
            .insert("commands-v1", bytes.as_slice())?;
        tx.commit()?;
        self.commands = commands;
        Ok(())
    }
    pub fn save_settings(&mut self, s: Settings) -> Result<()> {
        replace(
            &self.dir.join("config.toml"),
            toml::to_string(&s)?.as_bytes(),
        )?;
        self.settings = s;
        Ok(())
    }
    pub fn update<T>(&mut self, edit: impl FnOnce(&mut Catalog) -> Result<T>) -> Result<T> {
        let mut catalog = self.catalog.clone();
        let result = edit(&mut catalog)?;
        let bytes = serde_json::to_vec(&catalog)?;
        let tx = self.db.begin_write()?;
        tx.open_table(TABLE)?.insert("v1", bytes.as_slice())?;
        tx.commit()?;
        self.catalog = catalog;
        Ok(result)
    }
    // Prompt and approval both recheck the file, including two simultaneous first connections.
    pub fn check(&self, endpoint: &str, fingerprint: &str, approve: bool) -> Result<bool> {
        let path = self.dir.join("known_hosts");
        let mut text = fs::read_to_string(&path).context("无法读取 known_hosts，已阻止连接")?;
        let mut found = false;
        for line in text
            .lines()
            .filter(|s| !s.trim().is_empty() && !s.starts_with('#'))
        {
            let mut fields = line.split_whitespace();
            let host = fields.next().unwrap();
            let saved = fields.next().context("known_hosts 记录损坏，已阻止连接")?;
            ensure!(
                saved.starts_with("SHA256:") && fields.next().is_none(),
                "known_hosts 格式错误，已阻止连接"
            );
            if host == endpoint {
                ensure!(
                    saved == fingerprint,
                    "警告！服务器指纹已变化，已阻止连接。\n{endpoint}\n原指纹  {saved}\n新指纹  {fingerprint}\n请联系管理员核实，切勿直接信任新密钥。"
                );
                found = true;
            }
        }
        if !found && approve {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&format!("{endpoint} {fingerprint}\n"));
            replace(&path, text.as_bytes()).context("无法保存服务器指纹")?;
        }
        Ok(found || approve)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    pub struct Temp(pub PathBuf);
    impl Temp {
        pub fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("rustssh-{}", rand::random::<u64>()));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
        pub fn open(&self) -> Store {
            Store::open(self.0.clone()).unwrap()
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn persistence_and_pins() -> Result<()> {
        let dir = Temp::new();
        let mut s = dir.open();
        let mut p = Profile {
            host: "test".into(),
            port: 22,
            user: "abc".into(),
            folder: "a/b/c".into(),
            ..Default::default()
        };
        p.protect("样本-password")?;
        let p = s.update(|c| c.save(p))?;
        s.update(|c| {
            c.record(&p);
            c.record(&p);
            c.folder("a/b", "x/y")
        })?;
        assert!(s.update(|c| c.remove_folder("x")).is_err());
        s.startup(false)?;
        assert!(!s.check("[test]:22", "SHA256:first", false)?);
        assert!(s.check("[test]:22", "SHA256:first", true)?);
        drop(s);
        let mut s = dir.open();
        assert!(s.check("[test]:22", "SHA256:first", false)?);
        assert!(s.check("[test]:22", "SHA256:changed", true).is_err());
        assert!(!s.check("[test]:23", "SHA256:first", false)?);
        assert!(!s.settings.show_manager);
        assert_eq!(s.catalog.recent, vec![p.id]);
        let mut saved = s.catalog.get(p.id).unwrap().clone();
        assert_eq!(saved.folder, "x/y/c");
        assert_eq!(saved.password()?.as_str(), "样本-password");
        saved.user = "other".into();
        assert!(saved.password().is_err());
        s.update(|c| {
            c.remove(p.id);
            Ok(())
        })?;
        assert!(s.catalog.recent.is_empty());
        Ok(())
    }

    #[test]
    fn upgrade_plain_config_preserves_startup_and_connections() -> Result<()> {
        let dir = Temp::new();
        fs::write(dir.0.join("config.toml"), "show_manager = false\n")?;
        let mut s = dir.open();
        assert!(!s.settings.show_manager);
        assert_eq!(s.settings.terminal.history, 10000);
        let p = s.update(|c| {
            c.save(Profile {
                host: "example".into(),
                port: 22,
                user: "test".into(),
                ..Default::default()
            })
        })?;
        let mut settings = s.settings.clone();
        settings.terminal.size = 20;
        settings.terminal.history = 1200;
        settings.terminal.font = "Consolas".into();
        settings.terminal.theme = crate::preferences::Theme::Sand;
        s.save_settings(settings.clone())?;
        s.startup(true)?;
        s.save_commands(vec![crate::commands::Command {
            name: "日期".into(),
            text: "date".into(),
            ..Default::default()
        }])?;
        drop(s);
        let s = dir.open();
        assert!(s.settings.show_manager && s.settings.terminal == settings.terminal);
        assert_eq!(s.catalog.get(p.id).unwrap().host, "example");
        assert_eq!(s.commands[0].text, "date");
        Ok(())
    }

    #[test]
    fn old_profile_data_gets_connection_defaults() -> Result<()> {
        let old = serde_json::json!({
            "id": 7,
            "name": "旧连接",
            "folder": "",
            "host": "example.test",
            "port": 22,
            "user": "guest",
            "note": "",
            "favorite": false,
            "key": null,
            "encrypted": null
        });
        let profile: Profile = serde_json::from_value(old)?;
        assert_eq!(profile.connect_timeout_secs, 12);
        assert_eq!(profile.keepalive_secs, 30);
        assert!(!profile.agent);
        assert!(!profile.auto_reconnect);
        Ok(())
    }

    #[test]
    fn connection_settings_validate_ranges() {
        let mut profile = Profile {
            host: "example.test".into(),
            user: "guest".into(),
            ..Default::default()
        };
        profile.connect_timeout_secs = 2;
        assert!(profile.validate().is_err());
        profile.connect_timeout_secs = 12;
        profile.keepalive_secs = 3601;
        assert!(profile.validate().is_err());
        profile.keepalive_secs = 0;
        assert!(profile.validate().is_ok());
        profile.agent = true;
        assert!(profile.validate().is_ok());
        profile.key = Some("identity".into());
        assert!(profile.validate().is_err());
    }
}
