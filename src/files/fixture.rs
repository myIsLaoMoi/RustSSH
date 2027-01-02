//! An in-memory SFTP v3 server. All paths are virtual, even in the desktop benchmark.
use super::*;
use StatusCode::{Failure, NoSuchFile};
use russh_sftp::protocol::{Attrs, Data, File, Handle, Name, SftpHandle, SftpString, Status};
use std::collections::BTreeMap;

type Reply<T> = Result<T, StatusCode>;
#[derive(Default)]
pub(crate) struct Memory {
    nodes: BTreeMap<String, (u32, Vec<u8>)>,
    read_dir: bool,
}
fn attrs(mode: u32, len: usize) -> Attr {
    Attr {
        permissions: Some(mode),
        size: Some(len as u64),
        atime: Some(1735689600),
        mtime: Some(1735689600),
        ..Default::default()
    }
}
fn ok(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: String::new(),
        language_tag: String::new(),
    }
}
fn key(h: &SftpHandle) -> &str {
    std::str::from_utf8(h.as_bytes()).unwrap()
}
impl Memory {
    fn is_directory(&self, path: &str) -> bool {
        self.nodes
            .get(path)
            .is_some_and(|(m, _)| m & 0o170000 == 0o040000)
    }

    pub(crate) fn demo() -> Self {
        let mut m = Self::default();
        m.nodes.insert("/docs".into(), (0o40755, vec![]));
        for p in ["/.config", "/hello.txt", "/中文示例.txt", "/docs/test.txt"] {
            m.nodes
                .insert(p.into(), (0o100644, b"RustSSH demo\n".to_vec()));
        }
        m
    }
}
impl russh_sftp::server::Handler for Memory {
    type Error = StatusCode;
    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }
    async fn realpath(&mut self, id: u32, path: SftpString) -> Reply<Name> {
        let p = path.to_string();
        Ok(Name {
            id,
            files: vec![File::dummy(if p == "." { "/" } else { &p })],
        })
    }
    async fn opendir(&mut self, id: u32, path: SftpString) -> Reply<Handle> {
        if path != "/" && !self.is_directory(&path) {
            return Err(Failure);
        }
        self.read_dir = false;
        Ok(Handle {
            id,
            handle: path.into(),
        })
    }
    async fn readdir(&mut self, id: u32, h: SftpHandle) -> Reply<Name> {
        if self.read_dir {
            return Err(StatusCode::Eof);
        }
        self.read_dir = true;
        let files = self
            .nodes
            .iter()
            .filter(|(p, _)| parent(p) == key(&h))
            .map(|(p, (m, v))| File::new(p.rsplit('/').next().unwrap(), attrs(*m, v.len())))
            .collect();
        Ok(Name { id, files })
    }
    async fn open(&mut self, id: u32, p: SftpString, f: Flags, a: Attr) -> Reply<Handle> {
        let k = p.to_string();
        if let Some(node) = self.nodes.get_mut(&k) {
            if f.contains(Flags::EXCLUDE) {
                return Err(Failure);
            }
            if f.contains(Flags::TRUNCATE) {
                node.1.clear();
            }
        } else if f.contains(Flags::CREATE) {
            self.nodes
                .insert(k, (0o100000 | a.permissions.unwrap_or(0o644), vec![]));
        } else {
            return Err(NoSuchFile);
        }
        Ok(Handle {
            id,
            handle: p.into(),
        })
    }
    async fn close(&mut self, id: u32, _: SftpHandle) -> Reply<Status> {
        Ok(ok(id))
    }
    async fn read(&mut self, id: u32, h: SftpHandle, offset: u64, len: u32) -> Reply<Data> {
        let v = &self.nodes.get(key(&h)).ok_or(NoSuchFile)?.1;
        let i = offset as usize;
        if i >= v.len() {
            return Err(StatusCode::Eof);
        }
        Ok(Data {
            id,
            data: v[i..v.len().min(i + len as usize)].to_vec(),
        })
    }
    async fn write(&mut self, id: u32, h: SftpHandle, offset: u64, data: Vec<u8>) -> Reply<Status> {
        let v = &mut self.nodes.get_mut(key(&h)).ok_or(NoSuchFile)?.1;
        let i = offset as usize;
        let end = i.checked_add(data.len()).ok_or(Failure)?;
        if end > 32 * 1024 * 1024 {
            return Err(Failure);
        }
        v.resize(v.len().max(end), 0);
        v[i..end].copy_from_slice(&data);
        Ok(ok(id))
    }
    async fn lstat(&mut self, id: u32, p: SftpString) -> Reply<Attrs> {
        let (m, v) = self.nodes.get(&p.to_string()).ok_or(NoSuchFile)?;
        Ok(Attrs {
            id,
            attrs: attrs(*m, v.len()),
        })
    }
    async fn setstat(&mut self, id: u32, p: SftpString, a: Attr) -> Reply<Status> {
        let (m, _) = self.nodes.get_mut(&p.to_string()).ok_or(NoSuchFile)?;
        *m = (*m & 0o170000) | a.permissions.ok_or(Failure)?;
        Ok(ok(id))
    }
    async fn mkdir(&mut self, id: u32, p: SftpString, _: Attr) -> Reply<Status> {
        self.nodes.insert(p.to_string(), (0o40755, vec![]));
        Ok(ok(id))
    }
    async fn rename(&mut self, id: u32, p: SftpString, q: SftpString) -> Reply<Status> {
        if self.nodes.contains_key(&q.to_string()) {
            return Err(Failure);
        }
        let node = self.nodes.remove(&p.to_string()).ok_or(NoSuchFile)?;
        self.nodes.insert(q.to_string(), node);
        Ok(ok(id))
    }
    async fn symlink(&mut self, id: u32, link: SftpString, target: SftpString) -> Reply<Status> {
        self.nodes
            .insert(link.to_string(), (0o120777, target.into_bytes()));
        Ok(ok(id))
    }
    async fn remove(&mut self, id: u32, p: SftpString) -> Reply<Status> {
        if self.is_directory(&p) {
            return Err(Failure);
        }
        self.nodes.remove(&p.to_string()).ok_or(NoSuchFile)?;
        Ok(ok(id))
    }
    async fn rmdir(&mut self, id: u32, p: SftpString) -> Reply<Status> {
        if self.nodes.keys().any(|k| parent(k) == p) || !self.is_directory(&p) {
            return Err(Failure);
        }
        self.nodes.remove(&p.to_string());
        Ok(ok(id))
    }
}
