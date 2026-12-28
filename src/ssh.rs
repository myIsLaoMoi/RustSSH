use anyhow::{Context, Result, bail};
use eframe::egui;
use russh::{
    ChannelMsg, Disconnect, client,
    keys::{HashAlg, PublicKeyOrCertificate},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::timeout;
use zeroize::Zeroizing;

pub type Size = (u32, u32);
pub struct Login {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub key: Option<String>,
    pub agent: bool,
    pub password: Zeroizing<String>,
    pub connect_timeout_secs: u16,
    pub keepalive_secs: u16,
}

fn client_config(seconds: u16) -> client::Config {
    let mut config = client::Config::default();
    config.keepalive_interval = (seconds != 0).then(|| Duration::from_secs(seconds.into()));
    config
}

pub fn transport_failure(error: &anyhow::Error) -> bool {
    use russh::Error;
    error.is::<tokio::time::error::Elapsed>()
        || matches!(
            error.downcast_ref::<Error>(),
            Some(
                Error::Disconnect
                    | Error::HUP
                    | Error::ConnectionTimeout
                    | Error::KeepaliveTimeout
                    | Error::InactivityTimeout
                    | Error::SendError
                    | Error::IO(_)
            )
        )
}

#[test]
fn keepalive_can_be_disabled_per_connection() {
    assert_eq!(client_config(0).keepalive_interval, None);
    assert_eq!(
        client_config(37).keepalive_interval,
        Some(Duration::from_secs(37))
    );
}

pub enum Event {
    Unlock(oneshot::Sender<Zeroizing<String>>),
    Verify {
        algorithm: String,
        fingerprint: String,
        answer: oneshot::Sender<bool>,
    },
    Ready,
    Data(Vec<u8>),
    Closed(Result<()>),
}

#[derive(Clone)]
struct Events {
    tx: mpsc::Sender<Event>,
    ctx: egui::Context,
    visible: Arc<AtomicBool>,
}
impl Events {
    async fn send(&self, event: Event) -> Result<()> {
        let background = matches!(event, Event::Data(_)) && !self.visible.load(Ordering::Relaxed);
        self.tx
            .send(event)
            .await
            .map_err(|_| anyhow::anyhow!("窗口已关闭"))?;
        if background {
            self.ctx.request_repaint_after(Duration::from_millis(40));
        } else {
            self.ctx.request_repaint();
        }
        Ok(())
    }
}

// Each attempt owns its own queues. Dropping the session cancels even an
// unfinished handshake and prevents events leaking into the next session.
pub struct Session {
    pub files: crate::files::Panel,
    pub monitor: crate::monitor::Panel,
    pub events: mpsc::Receiver<Event>,
    pub input: mpsc::Sender<Vec<u8>>,
    pub size: watch::Sender<Size>,
    visible: Arc<AtomicBool>,
    _cancel: oneshot::Sender<()>,
}

impl Session {
    pub fn set_visible(&self, visible: bool) {
        self.visible.store(visible, Ordering::Relaxed);
    }
    pub fn start(
        rt: &tokio::runtime::Handle,
        login: Login,
        size: Size,
        ctx: egui::Context,
    ) -> Self {
        let (tx, events) = mpsc::channel(64);
        let (input, rx) = mpsc::channel(64);
        let (size, sizes) = watch::channel(size);
        let (cancel, stop) = oneshot::channel();
        let visible = Arc::new(AtomicBool::new(true));
        let (monitor, sampler) = crate::monitor::pair(ctx.clone());
        let (files, pipe) = crate::files::pair(
            ctx.clone(),
            format!("{}@[{}]:{}", login.user, login.host, login.port),
        );
        let sink = Events {
            tx,
            ctx,
            visible: visible.clone(),
        };
        rt.spawn(async move {
            tokio::select! {
                biased;
                _ = stop => (),
                result = run(login, rx, sizes, &sink, pipe, sampler) => {
                    let _ = sink.send(Event::Closed(result)).await;
                }
            }
        });
        Self {
            files,
            monitor,
            events,
            input,
            size,
            visible,
            _cancel: cancel,
        }
    }
}

pub(crate) struct Handler(Events);
impl client::Handler for Handler {
    type Error = russh::Error;
    async fn check_server_key(
        &mut self,
        host: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key = host.public_key();
        let (answer, decision) = oneshot::channel();
        let prompt = Event::Verify {
            algorithm: key.algorithm().to_string(),
            fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
            answer,
        };
        if self.0.send(prompt).await.is_err() {
            return Ok(false);
        }
        tokio::select! {
            biased;
            _ = self.0.tx.closed() => Ok(false),
            answer = decision => Ok(answer.unwrap_or(false)),
        }
    }
}

type Channel = russh::Channel<client::Msg>;
async fn accepted(ch: &mut Channel, events: &Events, name: &str) -> Result<()> {
    loop {
        match ch.wait().await {
            Some(ChannelMsg::Success) => return Ok(()),
            Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                events.send(Event::Data(data.to_vec())).await?
            }
            Some(ChannelMsg::Failure) => bail!("服务器拒绝了 {name} 请求"),
            Some(ChannelMsg::Eof | ChannelMsg::Close) | None => {
                bail!("服务器在启动 {name} 时关闭了连接")
            }
            _ => (),
        }
    }
}

async fn load_key(
    path: String,
    secret: Zeroizing<String>,
    events: &Events,
) -> Result<russh::keys::PrivateKey> {
    use russh::keys::{Error, decode_secret_key};
    let mut text =
        tokio::task::spawn_blocking(move || std::fs::read_to_string(path).map(Zeroizing::new))
            .await?
            .context("无法读取私钥文件")?;
    let mut pass = secret;
    loop {
        let ask = pass.is_empty();
        let (source, result) = tokio::task::spawn_blocking(move || {
            let key = decode_secret_key(&text, (!ask).then_some(pass.as_str()));
            (text, key)
        })
        .await?;
        match result {
            Err(Error::KeyIsEncrypted) if ask => {
                let (tx, rx) = oneshot::channel();
                events.send(Event::Unlock(tx)).await?;
                pass = rx.await.context("已取消输入私钥口令")?;
                text = source;
            }
            other => return other.context("私钥无法加载，请检查文件格式和私钥口令"),
        }
    }
}

#[cfg(windows)]
type AgentClient = russh::keys::agent::client::AgentClient<
    Box<dyn russh::keys::agent::client::AgentStream + Send + Unpin>,
>;

#[cfg(windows)]
async fn connect_agent() -> Result<(AgentClient, Vec<russh::keys::agent::AgentIdentity>)> {
    use russh::keys::agent::client::AgentClient as Client;
    let mut paths = Vec::new();
    if let Ok(path) = std::env::var("SSH_AUTH_SOCK")
        && path.starts_with("\\\\.\\pipe\\")
    {
        paths.push(path);
    }
    let default_path = r"\\.\pipe\openssh-ssh-agent";
    if !paths.iter().any(|path| path == default_path) {
        paths.push(default_path.into());
    }
    let mut failures = Vec::new();
    for path in paths {
        match Client::connect_named_pipe(&path).await {
            Ok(mut agent) => match agent.request_identities().await {
                Ok(identities) if !identities.is_empty() => {
                    return Ok((agent.dynamic(), identities));
                }
                Ok(_) => failures.push(format!("{path} 没有可用密钥")),
                Err(error) => failures.push(format!("{path} 读取密钥失败：{error}")),
            },
            Err(error) => failures.push(format!("{path} 不可用：{error}")),
        }
    }
    match Client::connect_pageant().await {
        Ok(mut agent) => match agent.request_identities().await {
            Ok(identities) if !identities.is_empty() => Ok((agent.dynamic(), identities)),
            Ok(_) => bail!("Pageant 中没有可用密钥"),
            Err(error) => bail!("读取 Pageant 密钥失败：{error}"),
        },
        Err(error) => {
            failures.push(format!("Pageant 不可用：{error}"));
            bail!("未找到可用的 Windows SSH Agent。{}", failures.join("；"))
        }
    }
}

#[cfg(windows)]
async fn authenticate_agent<H: client::Handler>(
    session: &mut client::Handle<H>,
    user: &str,
) -> Result<()> {
    use russh::keys::agent::AgentIdentity;
    let (mut agent, identities) = connect_agent().await?;
    if let Some(binding) = session.agent_session_binding().cloned() {
        let _ = agent.bind_session(&binding, false).await;
    }
    let mut last_error = None;
    for identity in identities {
        let result = match identity {
            AgentIdentity::PublicKey { key, .. } => {
                let hash = session.best_supported_rsa_hash().await?.flatten();
                session
                    .authenticate_publickey_with(user.to_owned(), key, hash, &mut agent)
                    .await
                    .map_err(anyhow::Error::from)
            }
            AgentIdentity::Certificate { certificate, .. } => {
                let hash = session.best_supported_rsa_hash().await?.flatten();
                session
                    .authenticate_certificate_with(user.to_owned(), certificate, hash, &mut agent)
                    .await
                    .map_err(anyhow::Error::from)
            }
        };
        match result {
            Ok(auth) if auth.success() => return Ok(()),
            Ok(_) => (),
            Err(error) => last_error = Some(error.to_string()),
        }
    }
    if let Some(error) = last_error {
        bail!("SSH Agent 密钥认证失败：{error}")
    }
    bail!("服务器未接受 SSH Agent 中的任何密钥")
}

async fn run(
    mut login: Login,
    mut input: mpsc::Receiver<Vec<u8>>,
    mut size: watch::Receiver<Size>,
    events: &Events,
    pipe: crate::files::Pipe,
    sampler: crate::monitor::Service,
) -> Result<()> {
    if login.key.is_none() && !login.agent && login.password.is_empty() {
        let (tx, rx) = oneshot::channel();
        events.send(Event::Unlock(tx)).await?;
        login.password = rx.await.context("已取消输入密码")?;
    }
    let key = match login.key.take() {
        Some(path) => Some(load_key(path, std::mem::take(&mut login.password), events).await?),
        None => None,
    };
    let config = client_config(login.keepalive_secs);
    let connect_timeout = Duration::from_secs(login.connect_timeout_secs as u64);
    let tcp = timeout(
        connect_timeout,
        tokio::net::TcpStream::connect((login.host.as_str(), login.port)),
    )
    .await
    .context("连接超时")?
    .map_err(russh::Error::IO)
    .context("无法连接主机")?;
    tcp.set_nodelay(true)?;
    let mut session = timeout(
        connect_timeout.saturating_mul(10),
        client::connect_stream(Arc::new(config), tcp, Handler(events.clone())),
    )
    .await
    .context("SSH 握手或指纹确认超时")?
    .context("SSH 握手失败")?;
    let mut channel = timeout(connect_timeout.saturating_mul(2), async {
        let auth = if let Some(key) = key {
            let hash = session.best_supported_rsa_hash().await?.flatten();
            session
                .authenticate_publickey(
                    login.user.clone(),
                    russh::keys::key::PrivateKeyWithHashAlg::new(Arc::new(key), hash),
                )
                .await?
                .success()
        } else if login.agent {
            authenticate_agent(&mut session, &login.user).await?;
            true
        } else {
            let password = std::mem::take(&mut *login.password);
            session
                .authenticate_password(login.user.clone(), password)
                .await?
                .success()
        };
        if !auth {
            bail!("认证失败，请检查用户名、密码或私钥，以及服务器的认证设置")
        }
        let mut ch = session.channel_open_session().await?;
        let (cols, rows) = *size.borrow_and_update();
        ch.request_pty(true, "xterm-256color", cols, rows, 0, 0, &[])
            .await?;
        accepted(&mut ch, events, "PTY").await?;
        ch.request_shell(true).await?;
        accepted(&mut ch, events, "Shell").await?;
        Ok::<_, anyhow::Error>(ch)
    })
    .await
    .context("认证或终端启动超时")??;
    events.send(Event::Ready).await?;
    let service = pipe.serve(&session);
    let monitor = sampler.serve(&session);
    tokio::pin!(service, monitor);
    loop {
        tokio::select! {
            _ = &mut service => break,
            _ = &mut monitor => break,
            msg = channel.wait() => match msg {
                Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                    events.send(Event::Data(data.to_vec())).await?;
                }
                Some(ChannelMsg::Eof | ChannelMsg::Close) => break,
                Some(ChannelMsg::ExitSignal { .. }) => bail!("远程终端异常退出"),
                None => return Err(russh::Error::Disconnect).context("SSH 连接已中断"),
                _ => (),
            },
            data = input.recv() => match data {
                Some(bytes) => channel.data_bytes(bytes).await.context("发送失败")?,
                None => break,
            },
            changed = size.changed() => {
                if changed.is_err() { break }
                let (cols, rows) = *size.borrow_and_update();
                channel.window_change(cols, rows, 0, 0).await?;
            }
        }
    }
    let _ = session.disconnect(Disconnect::ByApplication, "", "").await;
    Ok(())
}
