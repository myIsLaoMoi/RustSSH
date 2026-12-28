use super::*;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    io::SeekFrom,
    path::Path,
    sync::{LazyLock, Mutex},
    time::Instant,
};
use tokio::{
    fs,
    io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt},
    sync::Semaphore,
};

static SLOTS: Semaphore = Semaphore::const_new(2);
static DESTINATIONS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);
struct Lease(String);
impl Lease {
    fn claim(name: String) -> Result<Self> {
        ensure!(
            DESTINATIONS.lock().unwrap().insert(name.clone()),
            "相同目标正在传输或编辑"
        );
        Ok(Self(name))
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        DESTINATIONS.lock().unwrap().remove(&self.0);
    }
}
fn regular(a: &Attr) -> bool {
    a.is_regular() || a.permissions.is_none_or(|p| p & 0o170000 == 0)
}
pub(super) fn windows_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    valid_name(name)
        && !name.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
        && !name.ends_with([' ', '.'])
        && !matches!(
            stem.as_str(),
            "CON" | "AUX" | "NUL" | "PRN" | "CONIN$" | "CONOUT$"
        )
        && !["COM", "LPT"].iter().any(|p| {
            stem.strip_prefix(p)
                .is_some_and(|s| s.chars().count() == 1 && "0123456789¹²³".contains(s))
        })
}
fn partial(id: &str) -> String {
    let key: [u8; 16] = Sha256::digest(id.as_bytes())[..16].try_into().unwrap();
    format!(".rustssh-{:032x}.part", u128::from_be_bytes(key))
}
fn stamp(a: &Attr) -> (Option<u64>, Option<u32>, Option<u32>) {
    (a.size, a.mtime, a.permissions)
}
async fn local_info(path: &Path) -> Result<Option<(u64, std::time::SystemTime)>> {
    use std::os::windows::fs::MetadataExt;
    match fs::symlink_metadata(path).await {
        Ok(a) => {
            ensure!(
                a.is_file() && a.file_attributes() & 0x400 == 0,
                "仅支持普通本地文件"
            );
            Ok(Some((a.len(), a.modified()?)))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
async fn confirm(task: &Task, sink: &Sink, message: String) -> Result<()> {
    task.check()?;
    let (tx, mut rx) = oneshot::channel();
    sink.send(Update::Question(task.id, message, tx));
    loop {
        tokio::select! {
            result=&mut rx=>{ensure!(result.unwrap_or(false),"已跳过");return Ok(())}
            _=tokio::time::sleep(Duration::from_millis(250))=>task.check()?,
        }
    }
}
async fn pump<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    src: &mut R,
    dst: &mut W,
    start: u64,
    total: u64,
    task: &Task,
    sink: &Sink,
) -> Result<()> {
    let mut buf = vec![0u8; 64 * 1024];
    let mut offset = start;
    let begin = Instant::now();
    let mut tick = begin;
    sink.send(Update::Progress(
        task.id,
        format!("从 {} 开始", ui::bytes(start)),
        start as f32 / total.max(1) as f32,
    ));
    while offset < total {
        task.check()?;
        let cap = (total - offset).min(buf.len() as u64) as usize;
        let n = src.read(&mut buf[..cap]).await?;
        ensure!(n != 0, "源文件提前结束");
        dst.write_all(&buf[..n]).await?;
        offset += n as u64;
        if task.rate_limit > 0 {
            let transferred = offset.saturating_sub(start);
            let expected = Duration::from_secs_f64(transferred as f64 / task.rate_limit as f64);
            let elapsed = begin.elapsed();
            if expected > elapsed {
                let mut remaining = expected - elapsed;
                while !remaining.is_zero() {
                    task.check()?;
                    let pause = remaining.min(Duration::from_millis(100));
                    tokio::time::sleep(pause).await;
                    remaining = expected.saturating_sub(begin.elapsed());
                }
            }
        }
        if tick.elapsed() >= Duration::from_millis(160) || offset == total {
            let speed = ((offset - start) as f64 / begin.elapsed().as_secs_f64().max(0.001)) as u64;
            sink.send(Update::Progress(
                task.id,
                format!(
                    "{} / {}   {}/s",
                    ui::bytes(offset),
                    ui::bytes(total),
                    ui::bytes(speed)
                ),
                offset as f32 / total as f32,
            ));
            tick = Instant::now();
        }
    }
    dst.flush().await?;
    task.check()
}

// Validate every byte of an existing prefix, including the middle of sparse
// partial files left by an interrupted pipelined write. Keep memory bounded.
async fn check_part(
    s: &Sftp,
    remote: &str,
    local: &mut fs::File,
    len: u64,
    t: &Task,
    sink: &Sink,
) -> Result<()> {
    if len == 0 {
        return Ok(());
    }
    sink.send(Update::Progress(
        t.id,
        format!("正在校验已传的 {}", ui::bytes(len)),
        0.,
    ));
    let mut r = s.open(remote).await?;
    let (mut a, mut b) = (vec![0u8; 65536], vec![0u8; 65536]);
    let mut left = len;
    while left > 0 {
        t.check()?;
        let n = left.min(a.len() as u64) as usize;
        tokio::try_join!(r.read_exact(&mut a[..n]), local.read_exact(&mut b[..n]))?;
        ensure!(
            a[..n] == b[..n],
            "续传校验失败，已保留临时文件，请检查后移走该文件"
        );
        left -= n as u64;
    }
    r.close().await?;
    Ok(())
}

async fn open_partial(path: &Path, new: bool, expected: u64) -> Result<fs::File> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
        GetFileInformationByHandle,
    };
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(new)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .await?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the open file owns the live handle throughout this synchronous call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    ensure!(
        info.nNumberOfLinks == 1 && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "拒绝写入链接或重解析点：{}",
        path.display()
    );
    ensure!(file.metadata().await?.len() == expected, "临时文件已变化");
    Ok(file)
}

async fn publish(s: &Sftp, part: &str, dest: &str, old: Option<&Attr>) -> Result<()> {
    ensure!(
        lookup(s, dest).await?.as_ref().map(stamp) == old.map(stamp),
        "传输期间远端目标发生变化，未覆盖"
    );
    if let Some(attr) = old {
        if let Some(mode) = attr.permissions {
            s.set_metadata(
                part,
                Attr {
                    permissions: Some(mode & 0o777),
                    ..Default::default()
                },
            )
            .await?;
        }
        if s.posix_rename(part, dest).await? {
            return Ok(());
        }
        // SFTP v3 rename cannot replace an existing file on many servers.
        let backup = format!("{part}.bak");
        ensure!(
            lookup(s, &backup).await?.is_none(),
            "备份已存在，请检查 {backup}"
        );
        s.rename(dest, backup.as_str()).await?;
        if let Err(e) = s.rename(part, dest).await {
            s.rename(backup.as_str(), dest)
                .await
                .with_context(|| format!("替换失败，原文件保存在 {backup}"))?;
            return Err(e.into());
        }
        s.remove_file(backup.as_str())
            .await
            .with_context(|| format!("已替换，原文件备份待清理：{backup}"))?;
    } else {
        s.rename(part, dest).await?;
    }
    Ok(())
}

async fn upload(s: &Sftp, t: &Task, sink: &Sink, path: &Path) -> Result<()> {
    let remote = t.remote.as_str();
    let old = lookup(s, remote).await?;
    if let Some(attr) = &old {
        ensure!(regular(attr), "远端目标不是普通文件");
        confirm(
            t,
            sink,
            format!("上传将替换远端文件\n{remote}\n本地来源：{}", path.display()),
        )
        .await?;
    }
    let version = local_info(path).await?.context("找不到本地文件")?;
    let total = version.0;
    let part = child(
        parent(remote),
        &partial(&format!("upload:{path:?}:{version:?}:{remote}")),
    );
    let previous = lookup(s, &part).await?;
    let start = match &previous {
        Some(a) => {
            ensure!(regular(a), "临时路径不是普通文件");
            a.size.context("未知的续传大小")?
        }
        None => 0,
    };
    ensure!(start <= total, "远端临时文件比源文件大，请检查 {part}");
    let mut src = fs::File::open(path).await?;
    check_part(s, &part, &mut src, start, t, sink)
        .await
        .with_context(|| format!("无法续传 {part}"))?;
    t.check()?;

    let flags = if previous.is_some() {
        Flags::WRITE
    } else {
        Flags::WRITE | Flags::CREATE | Flags::EXCLUDE
    };
    let mut dst = s
        .open_with_flags_and_attributes(
            part.as_str(),
            flags,
            Attr {
                permissions: Some(0o600),
                ..Default::default()
            },
        )
        .await?;
    dst.seek(SeekFrom::Start(start)).await?;
    let result = pump(&mut src, &mut dst, start, total, t, sink).await;
    dst.close().await?;
    result?;
    ensure!(
        local_info(path).await? == Some(version),
        "本地源文件已修改，未替换远端文件"
    );
    ensure!(
        s.symlink_metadata(part.as_str()).await?.size == Some(total),
        "远端写入大小不符"
    );
    t.check()?;
    publish(s, &part, remote, old.as_ref()).await
}
async fn download(s: &Sftp, t: &Task, sink: &Sink, path: &Path) -> Result<()> {
    let remote = t.remote.as_str();
    let source = s.symlink_metadata(remote).await?;
    ensure!(regular(&source), "仅支持下载普通文件");
    let total = source.size.context("服务器未返回文件大小")?;
    let old = local_info(path).await?;
    if old.is_some() {
        confirm(
            t,
            sink,
            format!("下载将替换本地文件\n{}\n远端来源：{remote}", path.display()),
        )
        .await?;
    }
    let part = path.with_file_name(partial(&format!(
        "download:{}:{remote}:{:?}",
        t.endpoint,
        stamp(&source)
    )));
    let previous = local_info(&part).await?;
    let start = previous.map_or(0, |a| a.0);
    ensure!(start <= total, "本地临时文件大小异常：{}", part.display());
    let mut dst = open_partial(&part, previous.is_none(), start).await?;
    check_part(s, remote, &mut dst, start, t, sink)
        .await
        .with_context(|| format!("无法续传 {}", part.display()))?;
    t.check()?;
    let mut src = s.open(remote).await?;
    src.seek(SeekFrom::Start(start)).await?;
    pump(&mut src, &mut dst, start, total, t, sink).await?;
    dst.sync_all().await?;
    ensure!(dst.metadata().await?.len() == total, "下载写入大小不符");
    drop(dst);
    src.close().await?;
    ensure!(
        stamp(&s.symlink_metadata(remote).await?) == stamp(&source),
        "下载期间远端文件变化，未替换本地文件"
    );
    ensure!(local_info(path).await? == old, "本地目标已变化，未覆盖");
    t.check()?;
    if old.is_none() {
        use std::os::windows::ffi::OsStrExt;
        let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
        let from = wide(&part);
        let to = wide(path);
        // SAFETY: both UTF-16 buffers remain valid and terminated until MoveFileW returns.
        if unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileW(from.as_ptr(), to.as_ptr()) }
            == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
    } else {
        fs::rename(&part, path).await?;
    }
    Ok(())
}

const EDIT_LIMIT: u64 = 8 * 1024 * 1024;
const PREVIEW_LIMIT: u64 = 32 * 1024 * 1024;
async fn preview(s: &Sftp, t: &Task, sink: &Sink) -> Result<()> {
    let a = s.symlink_metadata(&t.remote).await?;
    ensure!(
        regular(&a) && a.size.is_some_and(|n| n <= PREVIEW_LIMIT),
        "图片预览仅支持 32 MiB 以内的普通文件"
    );
    let mut data = Vec::new();
    s.open(&t.remote)
        .await?
        .take(PREVIEW_LIMIT + 1)
        .read_to_end(&mut data)
        .await?;
    ensure!(
        data.len() as u64 == a.len() && data.len() as u64 <= PREVIEW_LIMIT,
        "预览期间文件发生变化或超过 32 MiB"
    );
    t.check()?;
    sink.send(Update::Preview(t.id, data));
    Ok(())
}
async fn read_edit(s: &Sftp, remote: &str) -> Result<(Attr, Vec<u8>)> {
    let a = s.symlink_metadata(remote).await?;
    ensure!(
        regular(&a) && a.size.is_some_and(|n| n <= EDIT_LIMIT),
        "仅支持编辑 8 MiB 以内的普通文本文件"
    );
    let mut bytes = vec![];
    s.open(remote)
        .await?
        .take(EDIT_LIMIT + 1)
        .read_to_end(&mut bytes)
        .await?;
    ensure!(
        bytes.len() as u64 == a.len() && !bytes.contains(&0),
        "文件已变化或含二进制数据"
    );
    ensure!(
        std::str::from_utf8(&bytes).is_ok(),
        "内置编辑器目前只支持 UTF-8 文本"
    );
    Ok((a, bytes))
}
async fn save_edit(s: &Sftp, t: &Task, previous: &[u8], next: &[u8]) -> Result<()> {
    let remote = t.remote.as_str();
    let (old, bytes) = read_edit(s, remote).await?;
    ensure!(bytes == previous, "远端内容已修改，已停止自动回传");
    let part = child(
        parent(remote),
        &partial(&format!("edit:{remote}:{:?}", std::time::SystemTime::now())),
    );
    let mut dst = s
        .open_with_flags_and_attributes(
            part.as_str(),
            Flags::WRITE | Flags::CREATE | Flags::EXCLUDE,
            Attr {
                permissions: Some(0o600),
                ..Default::default()
            },
        )
        .await?;
    let result = async {
        dst.write_all(next).await?;
        dst.close().await?;
        t.check()?;
        ensure!(
            read_edit(s, remote).await?.1 == previous,
            "回传期间远端内容发生变化"
        );
        publish(s, &part, remote, Some(&old)).await
    }
    .await;
    if result.is_err() {
        let _ = s.remove_file(part).await;
    }
    result
}
async fn edit(s: &Sftp, t: &Task, sink: &Sink) -> Result<()> {
    let mut saved = {
        let _slot = slot(t).await?;
        t.check()?;
        read_edit(s, &t.remote).await?.1
    };
    let dir = tempfile::Builder::new().prefix("RustSSH-").tempdir()?;
    let path = dir.path().join("edit.txt");
    fs::write(&path, &saved).await?;
    let mut last = local_info(&path).await?;
    t.check()?;
    // Keep a recoverable copy across network loss, program exit or conflicting saves.
    let dir = dir.keep();
    sink.send(Update::Synced(t.id, path.clone()));
    // Editors can preserve modification times. Periodically compare the
    // bounded local copy even if metadata has not changed.
    let mut checked = Instant::now();
    loop {
        tokio::time::sleep(Duration::from_millis(650)).await;
        let info = local_info(&path).await?;
        if t.cancelled() {
            if info.is_some_and(|v| v.0 == saved.len() as u64) && fs::read(&path).await? == saved {
                let _ = fs::remove_file(&path).await;
                let _ = fs::remove_dir(dir).await;
                return Ok(());
            }
            bail!("有未回传内容，保留副本：{}", path.display());
        }
        if info.is_none() {
            last = None;
            continue;
        }
        if info == last && checked.elapsed() < Duration::from_secs(3) {
            continue;
        }
        ensure!(
            info.unwrap().0 <= EDIT_LIMIT,
            "编辑文件超过 8 MiB，已停止回传"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
        if local_info(&path).await? != info {
            continue;
        }
        let mut next = Vec::new();
        fs::File::open(&path)
            .await?
            .take(EDIT_LIMIT + 1)
            .read_to_end(&mut next)
            .await?;
        if local_info(&path).await? != info {
            continue;
        }
        ensure!(
            !next.contains(&0) && next.len() as u64 <= EDIT_LIMIT,
            "仅支持普通文本，已停止回传"
        );
        if next != saved {
            let _slot = slot(t).await?;
            t.check()?;
            sink.send(Update::Progress(t.id, "正在回传".into(), 0.));
            save_edit(s, t, &saved, &next).await?;
            saved = next;
            sink.send(Update::Synced(t.id, path.clone()));
        }
        checked = Instant::now();
        last = info;
    }
}
async fn slot(t: &Task) -> Result<tokio::sync::SemaphorePermit<'static>> {
    let acquire = SLOTS.acquire();
    tokio::pin!(acquire);
    loop {
        t.check()?;
        tokio::select! {
            permit=&mut acquire=>return Ok(permit?),
            _=tokio::time::sleep(Duration::from_millis(250))=>(),
        }
    }
}
pub(super) async fn run(s: &Sftp, t: &Task, sink: &Sink) -> Result<()> {
    let target = match &t.work {
        Work::Download(p) => format!("local:{}", p.display()).to_lowercase(),
        _ => format!("remote:{}:{}", t.endpoint, t.remote),
    };
    let _lease = Lease::claim(target)?;
    if t.work == Work::Edit {
        return edit(s, t, sink).await;
    }
    if t.work == Work::Preview {
        return preview(s, t, sink).await;
    }
    let _slot = slot(t).await?;
    t.check()?;
    match &t.work {
        Work::Upload(path) => upload(s, t, sink, path).await,
        Work::Download(path) => download(s, t, sink, path).await,
        Work::Edit | Work::Preview => unreachable!(),
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
