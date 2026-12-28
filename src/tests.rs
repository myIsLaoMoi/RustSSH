use super::*;
use russh::{
    Channel, ChannelId, Pty,
    keys::{Algorithm, HashAlg, PrivateKey},
    server,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{net::TcpListener, time::timeout};

// An ephemeral server bound only to loopback, with no OS accounts or command execution.
struct Echo {
    channels: std::collections::HashMap<ChannelId, Channel<server::Msg>>,
    shell: Option<ChannelId>,
    allow_sftp: bool,
    samples: u64,
    flexible_size: bool,
    allowed: Option<russh::keys::PublicKey>,
    attempted: Arc<AtomicBool>,
    deny_shell: bool,
}
impl server::Handler for Echo {
    type Error = russh::Error;
    async fn auth_publickey(
        &mut self,
        user: &str,
        key: server::VerifiedPublicKey<'_>,
    ) -> Result<server::Auth, Self::Error> {
        self.attempted.store(true, Ordering::SeqCst);
        Ok(
            if user == "guest" && self.allowed.as_ref() == Some(key.public_key) {
                server::Auth::Accept
            } else {
                server::Auth::reject()
            },
        )
    }
    async fn auth_password(
        &mut self,
        user: &str,
        password: &str,
    ) -> Result<server::Auth, Self::Error> {
        self.attempted.store(true, Ordering::SeqCst);
        Ok(if user == "guest" && password == "fixture" {
            server::Auth::Accept
        } else {
            server::Auth::reject()
        })
    }
    async fn channel_open_session(
        &mut self,
        channel: Channel<server::Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut server::Session,
    ) -> Result<(), Self::Error> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }
    async fn pty_request(
        &mut self,
        id: ChannelId,
        term: &str,
        w: u32,
        h: u32,
        _: u32,
        _: u32,
        _: &[(Pty, u32)],
        s: &mut server::Session,
    ) -> Result<(), Self::Error> {
        if term == "xterm-256color" && (self.flexible_size || (w, h) == (100, 30)) {
            s.channel_success(id)
        } else {
            s.channel_failure(id)
        }
    }
    async fn shell_request(
        &mut self,
        id: ChannelId,
        s: &mut server::Session,
    ) -> Result<(), Self::Error> {
        self.channels.remove(&id);
        self.shell = Some(id);
        if self.deny_shell {
            s.channel_failure(id)
        } else {
            s.channel_success(id)
        }
    }
    async fn exec_request(
        &mut self,
        id: ChannelId,
        cmd: &[u8],
        s: &mut server::Session,
    ) -> Result<(), Self::Error> {
        self.channels.remove(&id);
        if self.flexible_size
            && let Some(data) = monitor::tests::response(cmd, self.samples)
        {
            self.samples += 1;
            s.channel_success(id)?;
            for chunk in data.as_bytes().chunks(47) {
                s.data(id, chunk.to_vec())?;
            }
            s.exit_status_request(id, 0)?;
            s.eof(id)?;
        } else {
            s.channel_failure(id)?;
        }
        s.close(id)
    }
    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        s: &mut server::Session,
    ) -> Result<(), Self::Error> {
        let channel = self.channels.remove(&id).unwrap();
        if name == "sftp" && self.allow_sftp {
            s.channel_success(id)?;
            russh_sftp::server::run(channel.into_stream(), files::fixture::Memory::demo()).await;
            Ok(())
        } else {
            s.channel_failure(id)
        }
    }
    async fn data(
        &mut self,
        id: ChannelId,
        data: &[u8],
        s: &mut server::Session,
    ) -> Result<(), Self::Error> {
        if Some(id) != self.shell {
            return Ok(());
        }
        if data == b"exit\r" {
            s.eof(id)?;
            s.close(id)
        } else {
            s.data(id, data.to_vec())
        }
    }
    async fn window_change_request(
        &mut self,
        id: ChannelId,
        w: u32,
        h: u32,
        _: u32,
        _: u32,
        s: &mut server::Session,
    ) -> Result<(), Self::Error> {
        s.data(id, format!("{w}x{h}").into_bytes())
    }
}
struct Fixture {
    client: Session,
    auth: Arc<AtomicBool>,
    trust: oneshot::Sender<bool>,
    done: tokio::task::JoinHandle<()>,
}
async fn next(client: &mut Session) -> Event {
    timeout(Duration::from_secs(6), client.events.recv())
        .await
        .expect("event timed out")
        .expect("unexpected close")
}
async fn fixture(password: &str, deny_shell: bool) -> Fixture {
    fixture_with_key(password, deny_shell, None).await
}
async fn fixture_with_key(
    password: &str,
    deny_shell: bool,
    keyfile: Option<(String, russh::keys::PublicKey, bool)>,
) -> Fixture {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut cfg = server::Config::default();
    cfg.auth_rejection_time = Duration::ZERO;
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let expected = key.public_key().fingerprint(HashAlg::Sha256).to_string();
    cfg.keys.push(key);
    let auth = Arc::new(AtomicBool::new(false));
    let handler = Echo {
        channels: Default::default(),
        shell: None,
        allow_sftp: false,
        samples: 0,
        flexible_size: false,
        allowed: keyfile.as_ref().map(|k| k.1.clone()),
        attempted: auth.clone(),
        deny_shell,
    };
    let done = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        if let Ok(session) = server::run_stream(Arc::new(cfg), stream, handler).await {
            let _ = session.await;
        }
    });
    let mut client = Session::start(
        &tokio::runtime::Handle::current(),
        Login {
            key: keyfile.as_ref().map(|k| k.0.clone()),
            host: "127.0.0.1".into(),
            user: "guest".into(),
            password: Zeroizing::new(password.into()),
            port,
            connect_timeout_secs: 12,
            keepalive_secs: 30,
        },
        (100, 30),
        egui::Context::default(),
    );
    if keyfile.is_some_and(|k| k.2) {
        let Event::Unlock(reply) = next(&mut client).await else {
            panic!("missing passphrase prompt")
        };
        reply.send(Zeroizing::new("local fixture".into())).unwrap();
    }
    let Event::Verify {
        answer,
        fingerprint,
        ..
    } = next(&mut client).await
    else {
        panic!("missing host key prompt")
    };
    assert_eq!(fingerprint, expected);
    assert!(!auth.load(Ordering::SeqCst));
    Fixture {
        client,
        auth,
        trust: answer,
        done,
    }
}

#[tokio::test]
async fn untrusted_key_never_receives_password() {
    let mut f = fixture("fixture", false).await;
    f.trust.send(false).unwrap();
    assert!(matches!(next(&mut f.client).await, Event::Closed(Err(_))));
    assert!(!f.auth.load(Ordering::SeqCst));
}
#[tokio::test]
async fn cancel_pending_handshake() {
    let f = fixture("fixture", false).await;
    drop(f.client);
    timeout(Duration::from_secs(4), f.done)
        .await
        .unwrap()
        .unwrap();
    assert!(!f.auth.load(Ordering::SeqCst));
}
#[tokio::test]
async fn failed_auth_or_shell_must_not_signal_ready() {
    for (password, deny) in [("incorrect", false), ("fixture", true)] {
        let mut f = fixture(password, deny).await;
        f.trust.send(true).unwrap();
        assert!(matches!(next(&mut f.client).await, Event::Closed(Err(_))));
        assert!(f.auth.load(Ordering::SeqCst));
    }
}
#[tokio::test]
async fn login_resize_echo_and_remote_exit() {
    let mut f = fixture("fixture", false).await;
    f.trust.send(true).unwrap();
    assert!(matches!(next(&mut f.client).await, Event::Ready));
    f.client.size.send((128, 41)).unwrap();
    assert!(matches!(next(&mut f.client).await,Event::Data(d) if d==b"128x41"));
    let text = "中文 abc \x03\r";
    f.client.input.send(text.as_bytes().to_vec()).await.unwrap();
    assert!(matches!(next(&mut f.client).await,Event::Data(d) if d==text.as_bytes()));
    f.client.input.send(b"exit\r".to_vec()).await.unwrap();
    assert!(matches!(next(&mut f.client).await, Event::Closed(Ok(()))));
}

#[tokio::test]
async fn plain_and_encrypted_openssh_keys() {
    let dir = storage::tests::Temp::new();
    let path = dir.0.join("测试.key");
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    for encrypted in [false, true] {
        let file = if encrypted {
            key.encrypt(&mut rand::rng(), "local fixture").unwrap()
        } else {
            key.clone()
        };
        let text = file.to_openssh(Default::default()).unwrap();
        std::fs::write(&path, text.as_bytes()).unwrap();
        let mut f = fixture_with_key(
            "",
            false,
            Some((
                path.to_string_lossy().to_string(),
                key.public_key().clone(),
                encrypted,
            )),
        )
        .await;
        f.trust.send(true).unwrap();
        assert!(matches!(next(&mut f.client).await, Event::Ready));
        assert!(f.auth.load(Ordering::SeqCst));
    }
}

fn loopback(
    rt: &tokio::runtime::Runtime,
    store: &mut Store,
    pin: bool,
) -> (storage::Profile, Arc<AtomicBool>) {
    let listener = rt.block_on(TcpListener::bind(("127.0.0.1", 0))).unwrap();
    let port = listener.local_addr().unwrap().port();
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let mut p = storage::Profile {
        host: "127.0.0.1".into(),
        name: "本机回显".into(),
        user: "guest".into(),
        folder: "本地/演示".into(),
        favorite: true,
        port,
        ..Default::default()
    };
    p.protect("fixture").unwrap();
    let p = store.update(|c| c.save(p)).unwrap();
    if pin {
        store
            .check(
                &p.endpoint(),
                &key.public_key().fingerprint(HashAlg::Sha256).to_string(),
                true,
            )
            .unwrap();
    }
    let mut cfg = server::Config::default();
    cfg.keys.push(key);
    let cfg = Arc::new(cfg);
    let auth = Arc::new(AtomicBool::new(false));
    let attempted = auth.clone();
    rt.spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let handler = Echo {
                channels: Default::default(),
                shell: None,
                allow_sftp: true,
                samples: 0,
                flexible_size: true,
                allowed: None,
                attempted: attempted.clone(),
                deny_shell: false,
            };
            let cfg = cfg.clone();
            tokio::spawn(async move {
                if let Ok(session) = server::run_stream(cfg, stream, handler).await {
                    let _ = session.await;
                }
            });
        }
    });
    (p, auth)
}

fn wait_for(app: &mut App, ctx: &egui::Context, ready: impl Fn(&App) -> bool) {
    for _ in 0..500 {
        for t in &mut app.tabs {
            t.poll(ctx, &mut app.store, t.id == app.active);
        }
        if ready(app) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!(
        "sessions timed out: {:?}",
        app.tabs.iter().map(|t| t.status).collect::<Vec<_>>()
    )
}

#[test]
fn changed_key_blocks_automatic_login() {
    let dir = storage::tests::Temp::new();
    let mut app = App::new(dir.open()).unwrap();
    let ctx = egui::Context::default();
    let (profile, attempted) = loopback(&app.rt, &mut app.store, false);
    app.store
        .check(&profile.endpoint(), "SHA256:other", true)
        .unwrap();
    app.start(
        &ctx,
        Request {
            profile,
            secret: Default::default(),
        },
        None,
    );
    wait_for(&mut app, &ctx, |a| a.tabs[0].session.is_none());
    assert_eq!(app.tabs[0].status, "指纹验证失败");
    assert!(!attempted.load(Ordering::SeqCst));
    assert!(app.store.catalog.recent.is_empty());
}

#[test]
fn independent_tabs_shortcuts_and_confirmation() {
    let dir = storage::tests::Temp::new();
    let mut app = App::new(dir.open()).unwrap();
    app.manager.visible = false;
    let ctx = egui::Context::default();
    for _ in 0..2 {
        let (profile, _) = loopback(&app.rt, &mut app.store, true);
        app.start(
            &ctx,
            Request {
                profile,
                secret: Default::default(),
            },
            None,
        );
    }
    wait_for(&mut app, &ctx, |a| a.tabs.iter().all(|t| t.live));
    let key = |app: &mut App, key, modifiers| {
        let events = vec![egui::Event::Key {
            key,
            pressed: true,
            physical_key: None,
            repeat: false,
            modifiers,
        }];
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1080., 700.))),
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| app.frame(ui)).textures_delta.clear();
    };
    use egui::Modifiers as M;
    key(&mut app, Key::D, M::CTRL | M::SHIFT);
    wait_for(&mut app, &ctx, |a| {
        a.tabs.len() == 3 && a.tabs.iter().all(|t| t.live)
    });
    assert_eq!(app.store.catalog.recent.len(), 2);
    key(&mut app, Key::Tab, M::CTRL);
    assert_eq!(app.active, 1);
    key(&mut app, Key::Tab, M::CTRL | M::SHIFT);
    assert_eq!(app.active, 3);
    key(&mut app, Key::Num2, M::ALT);
    assert_eq!(app.active, 2);
    app.perform(&ctx, Action::Move(3, 1));
    assert_eq!(app.tabs[0].id, 3);
    key(&mut app, Key::W, M::CTRL | M::SHIFT);
    assert!(app.closing.take().is_some());
    assert_eq!(app.tabs.len(), 3);
    app.perform(&ctx, Action::Close(Close::Others(1)));
    let confirm = app.closing.take().unwrap();
    app.close(&ctx, confirm);
    assert_eq!(app.active, 1);
    assert_eq!(app.tabs.len(), 1);
    app.tabs[0].send(b"exit\r".to_vec());
    wait_for(&mut app, &ctx, |a| a.tabs[0].session.is_none());
    assert_eq!(app.tabs[0].status, "远程会话已结束");
}

// Manual release benchmark. A separate process keeps the server's memory out of the client.
#[test]
#[ignore = "Windows desktop benchmark, run with --ignored --nocapture after cargo build --release"]
fn desktop_benchmark() {
    let dir = storage::tests::Temp::new();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut store = Store::open(dir.0.join("data")).unwrap();
    loopback(&rt, &mut store, true);
    store
        .save_commands(
            [
                ("查看磁盘空间", "df -h", "Linux", "按易读单位显示容量", true),
                ("查看内存", "free -h", "Linux", "内存与交换空间", false),
                ("查看时间", "date -u", "系统", "UTC", false),
            ]
            .into_iter()
            .map(|(name, text, group, note, favorite)| commands::Command {
                name: name.into(),
                text: text.into(),
                group: group.into(),
                note: note.into(),
                favorite,
            })
            .collect(),
        )
        .unwrap();
    drop(store);
    let exe = dir.0.join("RustSSH-bench.exe");
    std::fs::copy("target/release/rustssh.exe", &exe).unwrap();
    let mut app = std::process::Command::new(exe).spawn().unwrap();
    println!("benchmark PID {}", app.id());
    assert!(app.wait().unwrap().success());
}

#[tokio::test]
async fn dropping_one_live_session_releases_only_its_connection() {
    let mut a = fixture("fixture", false).await;
    let mut b = fixture("fixture", false).await;
    a.trust.send(true).unwrap();
    b.trust.send(true).unwrap();
    assert!(matches!(next(&mut a.client).await, Event::Ready));
    assert!(matches!(next(&mut b.client).await, Event::Ready));
    drop(a.client);
    timeout(Duration::from_secs(4), a.done)
        .await
        .unwrap()
        .unwrap();
    b.client.input.send(b"still here".to_vec()).await.unwrap();
    assert!(matches!(next(&mut b.client).await,Event::Data(d) if d==b"still here"));
    drop(b.client);
    timeout(Duration::from_secs(4), b.done)
        .await
        .unwrap()
        .unwrap();
}

async fn wait_files(s: &mut Session, ready: impl Fn(&files::Panel) -> bool) {
    timeout(Duration::from_secs(6), async {
        loop {
            s.files.poll();
            if ready(&s.files) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("SFTP callback");
}
#[tokio::test]
async fn refused_sftp_leaves_shell_alive() {
    let mut f = fixture("fixture", false).await;
    f.trust.send(true).unwrap();
    assert!(matches!(next(&mut f.client).await, Event::Ready));
    f.client.files.toggle();
    wait_files(&mut f.client, files::Panel::refused).await;
    f.client.input.send(b"alive".to_vec()).await.unwrap();
    assert!(matches!(next(&mut f.client).await,Event::Data(b) if b==b"alive"));
}
#[test]
fn files_and_shell_share_authenticated_connection() {
    let dir = storage::tests::Temp::new();
    let mut app = App::new(dir.open()).unwrap();
    let ctx = egui::Context::default();
    let (profile, attempted) = loopback(&app.rt, &mut app.store, true);
    app.start(
        &ctx,
        Request {
            profile,
            secret: Default::default(),
        },
        None,
    );
    wait_for(&mut app, &ctx, |a| a.tabs[0].live);
    attempted.store(false, Ordering::SeqCst);
    let s = app.tabs[0].session.as_mut().unwrap();
    app.rt.block_on(async {
        s.files.toggle();
        wait_files(s, files::Panel::listed).await;
        let dest = dir.0.join("demo.txt");
        s.files.download_demo(dest.clone());
        s.input.send(b"echo".to_vec()).await.unwrap();
        assert!(matches!(next(s).await,Event::Data(d) if d==b"echo"));
        wait_files(s, |p| p.running() == 0).await;
        assert_eq!(std::fs::read(dest).unwrap(), b"RustSSH demo\n");
        assert!(!attempted.load(Ordering::SeqCst));
    });
}

#[tokio::test]
async fn rejected_monitor_does_not_end_shell() {
    let mut f = fixture("fixture", false).await;
    f.trust.send(true).unwrap();
    let client = &mut f.client;
    assert!(matches!(next(client).await, Event::Ready));
    client.monitor.set_active(true);
    client.monitor.toggle();
    timeout(Duration::from_secs(4), async {
        loop {
            client.monitor.poll();
            if client.monitor.failed() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    client.input.send(b"ok".to_vec()).await.unwrap();
    assert!(matches!(next(client).await, Event::Data(d) if d==b"ok"));
}
#[test]
fn monitor_and_sftp_share_session_and_pause_when_hidden() {
    let dir = storage::tests::Temp::new();
    let mut app = App::new(dir.open()).unwrap();
    let ctx = egui::Context::default();
    let (profile, auth) = loopback(&app.rt, &mut app.store, true);
    app.start(
        &ctx,
        Request {
            profile,
            secret: Default::default(),
        },
        None,
    );
    wait_for(&mut app, &ctx, |a| a.tabs[0].live);
    auth.store(false, Ordering::SeqCst);
    app.perform(&ctx, Action::Monitor);
    app.perform(&ctx, Action::Files);
    wait_for(&mut app, &ctx, |a| {
        let s = a.tabs[0].session.as_ref().unwrap();
        s.files.listed() && s.monitor.has_data()
    });
    wait_for(&mut app, &ctx, |a| {
        a.tabs[0].session.as_ref().unwrap().monitor.reading() == Some(0.3)
    });
    let s = app.tabs[0].session.as_mut().unwrap();
    s.monitor.show_processes();
    wait_for(&mut app, &ctx, |a| {
        a.tabs[0].session.as_ref().unwrap().monitor.process_count() == 3
    });
    assert!(!auth.load(Ordering::SeqCst));
    app.perform(&ctx, Action::Duplicate(1));
    wait_for(&mut app, &ctx, |a| a.tabs[1].live);
    assert!(!app.tabs[0].session.as_ref().unwrap().monitor.has_data());
    assert!(!app.tabs[1].session.as_ref().unwrap().monitor.visible);
    app.perform(&ctx, Action::Select(1));
    wait_for(&mut app, &ctx, |a| {
        a.tabs[0].session.as_ref().unwrap().monitor.has_data()
    });
    assert!(
        app.tabs[0]
            .session
            .as_ref()
            .unwrap()
            .monitor
            .reading()
            .is_none()
    );
    app.perform(&ctx, Action::Monitor);
    assert!(!app.tabs[0].session.as_ref().unwrap().monitor.has_data());
}

fn ui_frame(app: &mut App, ctx: &egui::Context, events: Vec<egui::Event>) {
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1080., 700.))),
        events,
        ..Default::default()
    };
    ctx.run_ui(raw, |ui| app.frame(ui)).textures_delta.clear();
}
fn press(key: Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

#[test]
fn command_inserts_only_into_active_session_and_waits_for_enter() {
    let dir = storage::tests::Temp::new();
    let mut app = App::new(dir.open()).unwrap();
    app.manager.visible = false;
    let ctx = egui::Context::default();
    let (profile, _) = loopback(&app.rt, &mut app.store, true);
    app.store
        .save_commands(vec![commands::Command {
            name: "磁盘".into(),
            text: "df -h".into(),
            ..Default::default()
        }])
        .unwrap();
    app.start(
        &ctx,
        Request {
            profile,
            secret: Default::default(),
        },
        None,
    );
    app.perform(&ctx, Action::Duplicate(1));
    wait_for(&mut app, &ctx, |a| a.tabs.iter().all(|t| t.live));
    app.perform(&ctx, Action::Commands);
    app.perform(&ctx, Action::Fill(0));
    app.rt.block_on(async {
        let first = app.tabs[0].session.as_mut().unwrap();
        first.input.send(b"first".to_vec()).await.unwrap();
        assert!(matches!(next(first).await,Event::Data(d) if d==b"first"));
        let second = app.tabs[1].session.as_mut().unwrap();
        assert!(matches!(next(second).await,Event::Data(d) if d==b"df -h"));
        second.input.send(b"\r".to_vec()).await.unwrap();
        assert!(matches!(next(second).await,Event::Data(d) if d==b"\r"));
    });
    app.perform(&ctx, Action::Files);
    assert!(app.commands.open.is_none());
    assert!(app.tabs[1].session.as_ref().unwrap().files.visible);
    app.perform(&ctx, Action::Commands);
    assert!(!app.tabs[1].session.as_ref().unwrap().files.visible);
    assert_eq!(app.commands.open, Some(2));
}

#[test]
fn search_zoom_and_cancelled_paste_do_not_send_input() {
    use egui::Modifiers as M;
    let dir = storage::tests::Temp::new();
    let mut app = App::new(dir.open()).unwrap();
    app.manager.visible = false;
    let ctx = egui::Context::default();
    let (profile, _) = loopback(&app.rt, &mut app.store, true);
    app.start(
        &ctx,
        Request {
            profile,
            secret: Default::default(),
        },
        None,
    );
    wait_for(&mut app, &ctx, |a| a.tabs[0].live);
    for (key, size) in [
        (Key::Plus, 17),
        (Key::Minus, 16),
        (Key::Minus, 15),
        (Key::Num0, 16),
    ] {
        ui_frame(&mut app, &ctx, vec![press(key, M::CTRL)]);
        assert_eq!(app.store.settings.terminal.size, size);
    }
    ui_frame(&mut app, &ctx, vec![press(Key::F, M::CTRL | M::SHIFT)]);
    assert!(App::editing(&ctx, 1));
    ui_frame(&mut app, &ctx, vec![egui::Event::Text("needle".into())]);
    ui_frame(&mut app, &ctx, vec![press(Key::Enter, M::NONE)]);
    assert!(App::editing(&ctx, 1));
    ui_frame(&mut app, &ctx, vec![press(Key::Escape, M::NONE)]);
    assert!(!App::editing(&ctx, 1));
    ui_frame(
        &mut app,
        &ctx,
        vec![
            egui::Event::Paste("one\r\ntwo\r".into()),
            press(Key::Enter, M::NONE),
        ],
    );
    assert!(app.tabs[0].terminal.pending_paste.is_some());
    ui_frame(&mut app, &ctx, vec![]);
    ui_frame(&mut app, &ctx, vec![press(Key::Escape, M::NONE)]);
    assert!(!app.blocked());
    ui_frame(&mut app, &ctx, vec![egui::Event::Paste("done".into())]);
    app.rt.block_on(async {
        let s = app.tabs[0].session.as_mut().unwrap();
        loop {
            let Event::Data(d) = next(s).await else {
                panic!("unexpected disconnect")
            };
            if d == b"done" {
                break;
            }
            let response = String::from_utf8(d).unwrap();
            let (w, h) = response
                .split_once('x')
                .unwrap_or_else(|| panic!("unexpected input {response:?}"));
            assert!(w.parse::<usize>().is_ok() && h.parse::<usize>().is_ok());
        }
    });
}
