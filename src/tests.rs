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

#[test]
fn form_validation_and_password_transfer() {
    let mut f = Form {
        host: " example.org ".into(),
        port: "0".into(),
        user: " user ".into(),
        password: Zeroizing::new("test".into()),
        ..Default::default()
    };
    assert!(f.login().is_err());
    f.port = "65536".into();
    assert!(f.login().is_err());
    f.port = "22".into();
    let l = f.login().unwrap();
    assert_eq!((l.host.as_str(), l.user.as_str()), ("example.org", "user"));
    assert!(f.password.is_empty());
}

// An ephemeral server bound only to loopback, with no OS accounts or command execution.
struct Echo {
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
        _: Channel<server::Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut server::Session,
    ) -> Result<(), Self::Error> {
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
        if (term, w, h) == ("xterm-256color", 100, 30) {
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
        if self.deny_shell {
            s.channel_failure(id)
        } else {
            s.channel_success(id)
        }
    }
    async fn data(
        &mut self,
        id: ChannelId,
        data: &[u8],
        s: &mut server::Session,
    ) -> Result<(), Self::Error> {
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

#[test]
fn login_dialog_keyboard_navigation_and_cancel() {
    let ctx = egui::Context::default();
    let mut app = App::new();
    app.open(false);
    let frame = |app: &mut App, events| {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(900., 620.))),
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| app.dialogs(ui.ctx()))
            .textures_delta
            .clear();
    };
    let key = |key| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&mut app, vec![]);
    frame(&mut app, vec![]);
    frame(&mut app, vec![egui::Event::Text("localhost".into())]);
    assert_eq!(app.form.host, "localhost");
    frame(&mut app, vec![key(Key::Tab)]);
    frame(&mut app, vec![]);
    assert_eq!(
        ctx.memory(|m| m.focused()),
        Some(egui::Id::unique(("login", "端口")))
    );
    *app.form.password = "fixture".into();
    frame(&mut app, vec![key(Key::Escape)]);
    assert!(!app.editing);
    assert!(app.form.password.is_empty());
    assert!(app.session.is_none());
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
