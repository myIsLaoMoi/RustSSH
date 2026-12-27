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
    assert!(
        change(&s, Change::Remove(vec!["/tmp".into()]))
            .await
            .is_err()
    );
    change(&s, Change::Rename("/tmp/new".into(), "/tmp/重命名".into())).await?;
    change(&s, Change::Mode("/tmp/重命名".into(), 0o640)).await?;
    assert_eq!(
        list(&s, "/tmp").await?.1[0].attr.permissions,
        Some(0o100640)
    );
    change(
        &s,
        Change::Remove(vec!["/tmp/重命名".into(), "/tmp".into()]),
    )
    .await?;
    assert!(lookup(&s, "/tmp").await?.is_none());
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
    assert!(matches!(rx.recv().await,Some(Update::Progress(_,_,f)) if f>0.25));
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
    assert!(matches!(rx.recv().await,Some(Update::Progress(_,_,f)) if f>0.5));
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
