use super::*;
async fn server() -> Sftp {
    let (a, b) = tokio::io::duplex(131072);
    russh_sftp::server::run(b, fixture::Memory::demo()).await;
    Sftp::new(a).await.unwrap()
}
fn job(path: &str, work: Work) -> Task {
    Task {
        id: 1,
        remote: path.into(),
        work,
        endpoint: "test".into(),
        rate_limit: 0,
        stop: Default::default(),
    }
}
fn events() -> (Sink, mpsc::UnboundedReceiver<Update>) {
    let (tx, rx) = mpsc::unbounded_channel();
    (
        Sink {
            tx,
            ctx: Default::default(),
        },
        rx,
    )
}
fn removal(mode: RemoveMode, items: &[(&str, bool)]) -> Removal {
    Removal {
        items: items
            .iter()
            .map(|&(path, directory)| Target {
                path: path.into(),
                directory,
            })
            .collect(),
        mode,
        stop: Default::default(),
    }
}
#[test]
fn path_rules_and_destinations() {
    assert_eq!(child("/", "abc"), "/abc");
    assert_eq!(parent("/abc"), "/");
    for p in [
        "..",
        "a/b",
        "a\\b",
        "com1.txt",
        "AUX ",
        "Lpt².foo",
        "a:b",
        "CON.txt",
        "a.",
        "a\rb",
    ] {
        assert!(!windows_name(p), "{p}");
    }
    assert!(windows_name("测试 01.txt"));
    let lease = Lease::claim("exclusive".into()).unwrap();
    assert!(Lease::claim("exclusive".into()).is_err());
    drop(lease);
    assert!(Lease::claim("exclusive".into()).is_ok());
}
#[tokio::test]
async fn directory_and_file_changes() -> Result<()> {
    let s = server().await;
    let (root, rows) = list(&s, ".").await?;
    assert_eq!(root, "/");
    assert_eq!(rows[0].name, "docs");
    assert_eq!(rows[1].name, ".config");
    change(&s, Change::Create("/tmp".into(), true)).await?;
    change(&s, Change::Create("/tmp/new".into(), false)).await?;
    assert!(
        change(&s, Change::Create("/tmp/new".into(), false))
            .await
            .is_err()
    );
    let report = removal(RemoveMode::Plain, &[("/tmp", true)])
        .run(&s, &events().0)
        .await;
    assert_eq!((report.succeeded, report.skipped, report.failed), (0, 1, 0));
    change(&s, Change::Rename("/tmp/new".into(), "/tmp/重命名".into())).await?;
    change(&s, Change::Mode("/tmp/重命名".into(), 0o640)).await?;
    assert_eq!(
        list(&s, "/tmp").await?.1[0].attr.permissions,
        Some(0o100640)
    );
    let report = removal(RemoveMode::Plain, &[("/tmp/重命名", false), ("/tmp", true)])
        .run(&s, &events().0)
        .await;
    assert_eq!(report.succeeded, 2);
    assert!(lookup(&s, "/tmp").await?.is_none());
    Ok(())
}

#[tokio::test]
async fn batch_remove_continues_after_nonempty_directory_and_missing_file() -> Result<()> {
    let s = server().await;
    let report = removal(
        RemoveMode::Plain,
        &[("/docs", true), ("/missing", false), ("/hello.txt", false)],
    )
    .run(&s, &events().0)
    .await;
    assert_eq!((report.succeeded, report.skipped, report.failed), (1, 1, 1));
    assert!(report.details[0].contains("/docs"));
    assert!(report.details[1].contains("/missing"));
    assert!(lookup(&s, "/docs/test.txt").await?.is_some());
    assert!(lookup(&s, "/hello.txt").await?.is_none());
    Ok(())
}

#[tokio::test]
async fn recursive_remove_includes_hidden_children_and_unlinks_symlinks() -> Result<()> {
    let s = server().await;
    for (path, dir) in [
        ("/docs/.cache", true),
        ("/docs/.cache/子目录", true),
        ("/docs/.cache/子目录/.env", false),
        ("/other", true),
        ("/other/keep", false),
    ] {
        change(&s, Change::Create(path.into(), dir)).await?;
    }
    s.symlink("/docs/.link", "/other").await?;
    assert!(s.symlink_metadata("/docs/.link").await?.is_symlink());
    let (sink, mut rx) = events();
    let report = removal(
        RemoveMode::Recursive,
        &[("/docs", true), ("/中文示例.txt", false)],
    )
    .run(&s, &sink)
    .await;
    assert!(matches!(rx.try_recv(), Ok(Update::Removing(_))));
    assert_eq!(
        (report.succeeded, report.deleted),
        (2, 7),
        "{:?}",
        report.details
    );
    assert!(lookup(&s, "/docs").await?.is_none());
    assert!(lookup(&s, "/docs/.cache/子目录/.env").await?.is_none());
    assert!(lookup(&s, "/other/keep").await?.is_some());
    assert!(lookup(&s, "/.config").await?.is_some());
    Ok(())
}

#[tokio::test]
async fn recursive_remove_rejects_unsafe_or_changed_targets_and_honors_stop() -> Result<()> {
    let s = server().await;
    let report = removal(
        RemoveMode::Recursive,
        &[
            ("/", true),
            ("/docs/..", true),
            ("/./docs", true),
            ("//docs", true),
            ("docs", true),
            ("/docs", false),
            ("/hello.txt", true),
        ],
    )
    .run(&s, &events().0)
    .await;
    assert_eq!((report.failed, report.deleted), (7, 0));
    let request = removal(
        RemoveMode::Recursive,
        &[("/docs", true), ("/hello.txt", false)],
    );
    let stop = request.stop.clone();
    let (sink, mut rx) = events();
    let (report, ()) = tokio::join!(request.run(&s, &sink), async {
        assert!(matches!(rx.recv().await, Some(Update::Removing(_))));
        stop.store(true, Ordering::Relaxed);
    });
    assert_eq!((report.unfinished, report.deleted), (2, 0));
    assert!(lookup(&s, "/docs/test.txt").await?.is_some());
    assert!(lookup(&s, "/hello.txt").await?.is_some());
    Ok(())
}
#[tokio::test]
async fn resume_in_both_directions() -> Result<()> {
    let s = server().await;
    let (sink, mut rx) = events();
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("输入.dat");
    let bytes = (0..400123).map(|i| (i % 251) as u8).collect::<Vec<_>>();
    fs::write(&path, &bytes).await?;
    let remote = "/resume";
    let version = local_info(&path).await?.unwrap();
    let part = child(
        "/",
        &partial(&format!("upload:{path:?}:{version:?}:{remote}")),
    );
    s.write(part.as_str(), &bytes[..111111]).await?;
    run(&s, &job(remote, Work::Upload(path)), &sink).await?;
    assert!(matches!(rx.try_recv(),Ok(Update::Progress(_,msg,0.)) if msg.contains("校验")));
    assert!(matches!(rx.try_recv(),Ok(Update::Progress(_,_,f)) if f>0.25));
    assert_eq!(s.read(remote).await?, bytes);
    assert!(lookup(&s, &part).await?.is_none());
    let dest = dir.path().join("输出.dat");
    let part = dest.with_file_name(partial(&format!(
        "download:test:{remote}:{:?}",
        stamp(&s.symlink_metadata(remote).await?)
    )));
    fs::write(&part, &bytes[..222222]).await?;
    let (sink, mut rx) = events();
    run(&s, &job(remote, Work::Download(dest.clone())), &sink).await?;
    assert!(matches!(rx.try_recv(),Ok(Update::Progress(_,msg,0.)) if msg.contains("校验")));
    assert!(matches!(rx.try_recv(),Ok(Update::Progress(_,_,f)) if f>0.5));
    assert_eq!(fs::read(dest).await?, bytes);
    assert!(!part.exists());
    Ok(())
}
#[tokio::test]
async fn confirm_overwrite_or_cancel() -> Result<()> {
    let s = server().await;
    let dir = tempfile::tempdir()?;
    let dest = dir.path().join("original.txt");
    let task = job("/hello.txt", Work::Download(dest.clone()));
    fs::write(&dest, b"keep").await?;
    for answer in [Some(false), None, Some(true)] {
        let (sink, mut rx) = events();
        task.stop.store(false, Ordering::Relaxed);
        let ask = async {
            let Some(Update::Question(_, _, mut reply)) = rx.recv().await else {
                panic!("expected overwrite prompt")
            };
            if let Some(a) = answer {
                reply.send(a).unwrap()
            } else {
                task.stop.store(true, Ordering::Relaxed);
                reply.closed().await;
            }
        };
        let (result, ()) = tokio::join!(run(&s, &task, &sink), ask);
        if answer == Some(true) {
            result?;
            assert_eq!(fs::read(&dest).await?, b"RustSSH demo\n");
        } else {
            assert!(result.is_err());
            assert_eq!(fs::read(&dest).await?, b"keep");
        }
    }
    Ok(())
}
#[tokio::test]
async fn edit_keeps_mode_and_stops_on_conflict() -> Result<()> {
    let s = server().await;
    let t = job("/hello.txt", Work::Edit);
    let (a, bytes) = read_edit(&s, &t.remote).await?;
    save_edit(&s, &t, &bytes, b"changed").await?;
    let (b, now) = read_edit(&s, &t.remote).await?;
    assert_eq!(a.permissions, b.permissions);
    assert_eq!(now, b"changed");
    s.write("/hello.txt", b"outside").await?;
    assert!(save_edit(&s, &t, &now, b"new").await.is_err());
    assert_eq!(s.read("/hello.txt").await?, b"outside");
    s.write("/hello.txt", b"\0binary").await?;
    assert!(read_edit(&s, &t.remote).await.is_err());
    Ok(())
}

#[tokio::test]
async fn broken_prefix_and_hard_links_are_rejected() -> Result<()> {
    let s = server().await;
    let (sink, _rx) = events();
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("partial");
    let mut data = vec![42; 150000];
    s.write("/bytes", &data).await?;
    data[70000] = 0;
    fs::write(&path, &data).await?;
    let mut file = open_partial(&path, false, 150000).await?;
    let task = job("/bytes", Work::Download(path.clone()));
    assert!(
        check_part(&s, "/bytes", &mut file, 150000, &task, &sink)
            .await
            .is_err()
    );
    drop(file);
    fs::hard_link(&path, dir.path().join("other")).await?;
    assert!(open_partial(&path, false, 150000).await.is_err());
    assert_eq!(fs::read(path).await?, data);
    Ok(())
}

#[tokio::test]
async fn watch_local_save_sync_and_stop() -> Result<()> {
    let s = server().await;
    let (sink, mut rx) = events();
    let t = job("/hello.txt", Work::Edit);
    let simulate = async {
        let Some(Update::Synced(_, path)) = rx.recv().await else {
            panic!("no local copy")
        };
        assert_eq!(fs::read(&path).await?, b"RustSSH demo\n");
        let before = std::fs::metadata(&path)?.modified()?;
        fs::write(&path, b"saved locally").await?;
        std::fs::File::options()
            .write(true)
            .open(&path)?
            .set_modified(before)?;
        assert_eq!(std::fs::metadata(&path)?.modified()?, before);
        assert!(matches!(rx.recv().await, Some(Update::Progress(..))));
        assert!(matches!(rx.recv().await, Some(Update::Synced(..))));
        t.stop.store(true, Ordering::Relaxed);
        Ok::<_, anyhow::Error>(path)
    };
    let (res, path) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(edit(&s, &t, &sink), simulate)
    })
    .await?;
    res?;
    assert!(!path?.exists());
    assert_eq!(s.read("/hello.txt").await?, b"saved locally");
    Ok(())
}

#[tokio::test]
async fn cancelled_stream_retains_only_the_written_prefix() -> Result<()> {
    let (sink, mut rx) = events();
    let task = job("/cancel", Work::Upload("sample".into()));
    let (mut sender, mut reader) = tokio::io::duplex(256);
    let mut dst = Vec::new();
    let drive = async {
        assert!(matches!(rx.recv().await, Some(Update::Progress(..))));
        sender.write_all(b"first").await?;
        tokio::task::yield_now().await;
        task.stop.store(true, Ordering::Relaxed);
        sender.write_all(b"x").await?;
        Ok::<_, anyhow::Error>(())
    };
    let (result, sent) = tokio::join!(pump(&mut reader, &mut dst, 0, 1024, &task, &sink), drive);
    sent?;
    assert!(result.unwrap_err().to_string().contains("已取消"));
    assert!(dst.starts_with(b"first") && dst.len() < 1024);
    Ok(())
}
#[tokio::test]
async fn empty_file_round_trip() -> Result<()> {
    let s = server().await;
    let (sink, _) = events();
    let dir = tempfile::tempdir()?;
    let input = dir.path().join("empty.txt");
    fs::write(&input, []).await?;
    run(&s, &job("/empty", Work::Upload(input)), &sink).await?;
    let out = dir.path().join("empty-2.txt");
    run(&s, &job("/empty", Work::Download(out.clone())), &sink).await?;
    assert_eq!(fs::metadata(out).await?.len(), 0);
    Ok(())
}
