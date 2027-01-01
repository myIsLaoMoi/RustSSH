//! Each tab owns a separate UI endpoint. The service is polled alongside its shell.
mod cwd;
#[cfg(test)]
pub(crate) mod fixture;
mod transfer;
mod ui;

use anyhow::{Context, Result, bail, ensure};
use eframe::egui;
use russh_sftp::{
    client::{SftpSession as Sftp, error::Error},
    protocol::{FileAttributes as Attr, OpenFlags as Flags, StatusCode},
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};
pub use ui::{Panel, browser, empty_queue};

#[derive(Clone)]
struct Entry {
    name: String,
    attr: Attr,
}
impl Entry {
    fn kind(&self) -> &'static str {
        if self.attr.is_dir() {
            "目录"
        } else if self.attr.is_symlink() {
            "链接"
        } else {
            "文件"
        }
    }
}
fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && !matches!(s, "." | "..")
        && !s.contains('/')
        && !s.chars().any(char::is_control)
        && !s.contains('\u{fffd}')
}
fn child(dir: &str, name: &str) -> String {
    format!("{}/{name}", dir.trim_end_matches('/'))
}
fn parent(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit_once('/')
        .map(|(d, _)| d)
        .filter(|s| !s.is_empty())
        .unwrap_or("/")
}
async fn lookup(s: &Sftp, path: &str) -> Result<Option<Attr>> {
    match s.symlink_metadata(path).await {
        Ok(a) => Ok(Some(a)),
        Err(Error::Status(st)) if st.status_code == StatusCode::NoSuchFile => Ok(None),
        Err(e) => Err(e.into()),
    }
}
enum Change {
    Create(String, bool),
    Rename(String, String),
    Mode(String, u32),
    Remove(Vec<String>),
}
enum Cmd {
    List(String),
    Change(Change),
    Job(Task),
    Reset,
}
#[derive(Clone, PartialEq, Eq)]
enum Work {
    Upload(PathBuf),
    Download(PathBuf),
    Edit,
    Preview,
}
#[derive(Clone)]
struct Task {
    id: u64,
    remote: String,
    endpoint: String,
    work: Work,
    /// Maximum payload rate for this task in bytes per second. Zero means unlimited.
    rate_limit: u64,
    stop: Arc<AtomicBool>,
}
impl Task {
    fn cancelled(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
    fn check(&self) -> Result<()> {
        ensure!(!self.cancelled(), "已取消");
        Ok(())
    }
}
enum Update {
    Listing(Result<(String, Vec<Entry>)>),
    Changed(Result<()>),
    Progress(u64, String, f32),
    Question(u64, String, oneshot::Sender<bool>),
    Synced(u64, PathBuf),
    Preview(u64, Vec<u8>),
    Finished(u64, Result<()>),
}
#[derive(Clone)]
struct Sink {
    tx: mpsc::UnboundedSender<Update>,
    ctx: egui::Context,
}
impl Sink {
    fn send(&self, event: Update) {
        if self.tx.send(event).is_ok() {
            self.ctx.request_repaint();
        }
    }
}
pub struct Pipe {
    rx: mpsc::UnboundedReceiver<Cmd>,
    sink: Sink,
}
pub fn pair(ctx: egui::Context, endpoint: String) -> (Panel, Pipe) {
    let (sender, rx) = mpsc::unbounded_channel();
    let (tx, results) = mpsc::unbounded_channel();
    (
        Panel::new(sender, results, endpoint),
        Pipe {
            rx,
            sink: Sink { tx, ctx },
        },
    )
}

async fn open(ssh: &russh::client::Handle<crate::ssh::Handler>) -> Result<Arc<Sftp>> {
    let mut channel = ssh.channel_open_session().await?;
    channel.request_subsystem(true, "sftp").await?;
    loop {
        match channel.wait().await {
            Some(russh::ChannelMsg::Success) => break,
            Some(
                russh::ChannelMsg::Failure | russh::ChannelMsg::Close | russh::ChannelMsg::Eof,
            )
            | None => bail!("服务器未启用 SFTP 或拒绝打开通道"),
            _ => (),
        }
    }
    let config = russh_sftp::client::Config {
        max_concurrent_reads: 4,
        max_concurrent_writes: 8,
        request_timeout_secs: 20,
        ..Default::default()
    };
    Ok(Arc::new(
        Sftp::new_with_config(channel.into_stream(), config).await?,
    ))
}
async fn list(s: &Sftp, path: &str) -> Result<(String, Vec<Entry>)> {
    let dir = s.canonicalize(path).await?;
    ensure!(
        dir.starts_with('/') && !dir.chars().any(char::is_control) && !dir.contains('\u{fffd}'),
        "无效的远程路径"
    );
    let mut rows = Vec::new();
    for f in s.read_dir(dir.as_str()).await? {
        let name = f.file_name();
        if valid_name(&name) {
            rows.push(Entry {
                name,
                attr: f.metadata(),
            });
        }
    }
    rows.sort_by(|a, b| {
        b.attr
            .is_dir()
            .cmp(&a.attr.is_dir())
            .then(a.name.cmp(&b.name))
    });
    Ok((dir, rows))
}
async fn change(s: &Sftp, op: Change) -> Result<()> {
    match op {
        Change::Create(path, true) => s.create_dir(path).await?,
        Change::Create(path, false) => {
            s.open_with_flags(path, Flags::CREATE | Flags::WRITE | Flags::EXCLUDE)
                .await?
                .close()
                .await?
        }
        Change::Rename(path, new) => {
            ensure!(lookup(s, &new).await?.is_none(), "目标名称已存在");
            s.rename(path, new).await?;
        }
        Change::Mode(path, mode) => {
            ensure!(
                mode <= 0o7777 && !s.symlink_metadata(path.as_str()).await?.is_symlink(),
                "无法修改链接或无效权限"
            );
            s.set_metadata(
                path,
                Attr {
                    permissions: Some(mode),
                    ..Default::default()
                },
            )
            .await?;
        }
        Change::Remove(items) => {
            for p in items {
                if s.symlink_metadata(p.as_str()).await?.is_dir() {
                    s.remove_dir(p.as_str())
                        .await
                        .with_context(|| format!("删除目录失败，请确认目录为空：{p}"))?;
                } else {
                    s.remove_file(p.as_str())
                        .await
                        .with_context(|| format!("删除失败：{p}"))?;
                }
            }
        }
    }
    Ok(())
}
impl Pipe {
    pub async fn serve(mut self, ssh: &russh::client::Handle<crate::ssh::Handler>) {
        let mut client = None;
        let mut jobs = tokio::task::JoinSet::new();
        loop {
            let cmd = tokio::select! {
                cmd=self.rx.recv()=>match cmd{Some(cmd)=>cmd,None=>return},
                _=jobs.join_next(),if !jobs.is_empty()=>continue,
            };
            if matches!(cmd, Cmd::Reset) {
                client = None;
                continue;
            }
            if client.is_none() {
                match tokio::time::timeout(Duration::from_secs(20), open(ssh))
                    .await
                    .context("SFTP 打开超时")
                    .and_then(|r| r)
                {
                    Ok(s) => client = Some(s),
                    Err(e) => {
                        self.sink.send(match cmd {
                            Cmd::Job(t) => Update::Finished(t.id, Err(e)),
                            Cmd::Change(_) => Update::Changed(Err(e)),
                            _ => Update::Listing(Err(e)),
                        });
                        continue;
                    }
                }
            }
            let s = client.as_ref().unwrap();
            match cmd {
                Cmd::List(path) => {
                    let result = list(s, &path).await;
                    if result.is_err() && jobs.is_empty() {
                        client = None;
                    }
                    self.sink.send(Update::Listing(result));
                }
                Cmd::Change(op) => self.sink.send(Update::Changed(change(s, op).await)),
                Cmd::Job(task) => {
                    let sink = self.sink.clone();
                    let s = s.clone();
                    jobs.spawn(async move {
                        let result = transfer::run(&s, &task, &sink).await;
                        sink.send(Update::Finished(task.id, result));
                    });
                }
                Cmd::Reset => unreachable!(),
            }
        }
    }
}
