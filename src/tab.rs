use super::*;
use manager::Request;
use std::time::{Duration, Instant};
use storage::{Profile, Store};

struct Verify {
    algorithm: String,
    fingerprint: String,
    answer: oneshot::Sender<bool>,
}
struct Prompt {
    reply: oneshot::Sender<Zeroizing<String>>,
    secret: Zeroizing<String>,
    focus: bool,
}
pub struct Tab {
    pub id: u64,
    pub profile: Profile,
    pub session: Option<Session>,
    pub terminal: Terminal,
    pub live: bool,
    pub status: &'static str,
    error: Option<String>,
    verify: Option<Verify>,
    prompt: Option<Prompt>,
    reconnect_attempts: u8,
    retry_at: Option<Instant>,
}
impl Tab {
    fn login(profile: &Profile, secret: Zeroizing<String>) -> Login {
        Login {
            host: profile.host.clone(),
            port: profile.port,
            user: profile.user.clone(),
            key: profile.key.clone(),
            password: secret,
            connect_timeout_secs: profile.connect_timeout_secs,
            keepalive_secs: profile.keepalive_secs,
        }
    }
    fn reconnect_login(profile: &Profile) -> Login {
        let secret = if profile.key.is_none() {
            profile.password().unwrap_or_default()
        } else {
            Default::default()
        };
        Self::login(profile, secret)
    }
    pub fn start(
        id: u64,
        req: Request,
        size: ssh::Size,
        rt: &tokio::runtime::Handle,
        ctx: &egui::Context,
    ) -> Self {
        let Request {
            profile,
            mut secret,
        } = req;
        let mut error = None;
        if profile.encrypted.is_some() && profile.key.is_none() && secret.is_empty() {
            match profile.password() {
                Ok(s) => secret = s,
                Err(e) => error = Some(e.to_string()),
            }
        }
        let login = Self::login(&profile, secret);
        Self {
            id,
            profile,
            terminal: Terminal::new(size),
            session: Some(Session::start(rt, login, size, ctx.clone())),
            live: false,
            status: "正在连接",
            error,
            verify: None,
            prompt: None,
            reconnect_attempts: 0,
            retry_at: None,
        }
    }
    fn schedule_reconnect(&mut self) {
        self.session = None;
        self.live = false;
        self.verify = None;
        self.prompt = None;
        self.error = None;
        self.reconnect_attempts += 1;
        let delay = match self.reconnect_attempts {
            1 => 2,
            2 => 5,
            _ => 10,
        };
        self.retry_at = Some(Instant::now() + Duration::from_secs(delay));
        self.status = "连接中断，准备重连";
    }
    pub fn reconnect_if_due(
        &mut self,
        ctx: &egui::Context,
        rt: &tokio::runtime::Handle,
        size: ssh::Size,
    ) {
        if self.profile.auto_reconnect
            && self.reconnect_attempts <= 3
            && self.retry_at.is_some_and(|at| Instant::now() >= at)
        {
            self.retry_at = None;
            self.status = "正在重连";
            self.session = Some(Session::start(
                rt,
                Self::reconnect_login(&self.profile),
                size,
                ctx.clone(),
            ));
            ctx.request_repaint_after(Duration::from_millis(250));
        } else if self.retry_at.is_some() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
    pub fn reconnect_now(
        &mut self,
        ctx: &egui::Context,
        rt: &tokio::runtime::Handle,
        size: ssh::Size,
    ) {
        self.retry_at = None;
        self.reconnect_attempts = 0;
        self.error = None;
        self.live = false;
        self.status = "正在重连";
        self.session = Some(Session::start(
            rt,
            Self::reconnect_login(&self.profile),
            size,
            ctx.clone(),
        ));
    }
    pub fn pending(&self) -> bool {
        self.error.is_some()
            || self.terminal.pending_paste.is_some()
            || self.verify.is_some()
            || self.prompt.is_some()
            || self.session.as_ref().is_some_and(|s| s.files.pending())
    }
    pub fn dot(&self) -> Color {
        if self.live {
            Color::from_rgb(31, 174, 121)
        } else if self.session.is_some() {
            Color::from_rgb(221, 155, 47)
        } else if self.error.is_some() {
            RED
        } else {
            Color::from_rgb(139, 155, 175)
        }
    }
    pub fn end(&mut self, status: &'static str, err: Option<String>) {
        let mut err = err;
        if let Some(s) = &self.session {
            let copies = s.files.recovery_paths();
            if !copies.is_empty() {
                err = Some(format!(
                    "{}\n自动回传已停止，请检查本地副本：\n{}",
                    err.as_deref().unwrap_or(status),
                    copies.join("\n")
                ));
            }
        }
        self.terminal.pending_paste = None;
        self.session = None;
        self.live = false;
        self.verify = None;
        self.prompt = None;
        self.retry_at = None;
        self.reconnect_attempts = 0;
        self.status = status;
        self.error = err;
    }
    pub fn send(&mut self, bytes: Vec<u8>) {
        if !bytes.is_empty()
            && let Some(s) = &self.session
            && (bytes.len() > 1024 * 1024 || s.input.try_send(bytes).is_err())
        {
            self.error = Some("本次输入未发送，请检查连接并分段输入（每次不超过 1 MiB）。".into());
        }
    }
    fn check(&mut self, store: &Store, v: Verify, approve: bool) {
        match store.check(&self.profile.endpoint(), &v.fingerprint, approve) {
            Ok(true) => {
                if v.answer.send(true).is_ok() {
                    self.status = "正在认证";
                }
            }
            Ok(false) => {
                self.verify = Some(v);
                self.status = "等待确认指纹";
            }
            Err(e) => self.end("指纹验证失败", Some(format!("{e:#}"))),
        }
    }
    pub fn poll(&mut self, ctx: &egui::Context, store: &mut Store, active: bool) {
        let mut budget: usize = if active { 256 * 1024 } else { 64 * 1024 };
        if let Some(s) = &mut self.session {
            s.set_visible(active);
            s.files.poll();
            s.monitor.set_active(active);
            s.monitor.poll();
        }
        while let Some(s) = &mut self.session {
            match s.events.try_recv() {
                Ok(Event::Unlock(reply)) => {
                    self.prompt = Some(Prompt {
                        reply,
                        secret: Default::default(),
                        focus: true,
                    });
                    self.status = "等待输入凭据";
                }
                Ok(Event::Verify {
                    algorithm,
                    fingerprint,
                    answer,
                }) => self.check(
                    store,
                    Verify {
                        algorithm,
                        fingerprint,
                        answer,
                    },
                    false,
                ),
                Ok(Event::Ready) => {
                    self.live = true;
                    self.status = "已连接";
                    self.retry_at = None;
                    self.reconnect_attempts = 0;
                    if self.profile.id != 0
                        && store.catalog.recent.first() != Some(&self.profile.id)
                        && let Err(e) = store.update(|c| {
                            c.record(&self.profile);
                            Ok(())
                        })
                    {
                        self.error = Some(format!("无法更新最近连接记录\n{e}"));
                    }
                }
                Ok(Event::Data(bytes)) => {
                    s.files.observe(&bytes);
                    self.terminal.feed(&bytes);
                    budget = budget.saturating_sub(bytes.len());
                    if budget == 0 {
                        if active {
                            ctx.request_repaint();
                        } else {
                            ctx.request_repaint_after(std::time::Duration::from_millis(20));
                        }
                        break;
                    }
                }
                Ok(Event::Closed(Ok(()))) => self.end("远程会话已结束", None),
                Ok(Event::Closed(Err(e))) => {
                    if self.profile.auto_reconnect && self.reconnect_attempts < 3 {
                        self.schedule_reconnect();
                    } else {
                        self.end("连接失败", Some(format!("{e:#}")));
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.profile.auto_reconnect && self.reconnect_attempts < 3 {
                        self.schedule_reconnect();
                    } else {
                        self.end("连接中断", Some("网络任务已退出".into()));
                    }
                }
            }
        }
        let bytes = self.terminal.replies(ctx);
        self.send(bytes);
    }
    pub fn dialogs(&mut self, ctx: &egui::Context, store: &Store) {
        if let Some(s) = &mut self.session
            && s.files.pending()
        {
            let input = s.files.dialog(ctx);
            self.send(input);
        } else if let Some(error) = &self.error {
            let m = dialog("error").show(ctx, |ui| {
                ui.set_width(460.);
                ui.label(RichText::new(self.profile.label()).color(RED).size(18.));
                egui::ScrollArea::vertical()
                    .max_height(230.)
                    .show(ui, |ui| {
                        ui.label(error);
                    });
                ui.add(primary("关闭")).clicked()
            });
            if m.inner || m.should_close() {
                self.error = None;
            }
        } else if self.live && self.terminal.pending_paste.is_some() {
            let input = self.terminal.confirm_paste(ctx, &self.profile.label());
            self.send(input);
        } else if let Some(p) = &mut self.prompt {
            let key = self.profile.key.is_some();
            let m = dialog("unlock").show(ctx, |ui| {
                ui.set_width(350.);
                ui.heading(if key {
                    "输入私钥口令"
                } else {
                    "输入登录密码"
                });
                ui.label(self.profile.label());
                manager::secret_input(ui, &mut p.secret, "仅本次使用", p.focus);
                p.focus = false;
                ui.horizontal(|ui| {
                    let cancel = ui.button("取消").clicked();
                    let ok = ui
                        .add_enabled(!p.secret.is_empty(), primary("连接"))
                        .clicked()
                        || ctx.input(|i| i.key_pressed(Key::Enter));
                    (cancel, ok && !p.secret.is_empty())
                })
                .inner
            });
            if m.should_close() || m.inner.0 {
                manager::clear_secret(ctx);
                self.end("已取消连接", None);
            } else if m.inner.1 {
                manager::clear_secret(ctx);
                let p = self.prompt.take().unwrap();
                let _ = p.reply.send(p.secret);
                self.status = "正在连接";
            }
        } else if let Some(v) = &self.verify {
            let m = dialog("verify").show(ctx, |ui| {
                ui.set_width(480.);
                ui.label(
                    RichText::new("首次连接，请核对服务器指纹")
                        .strong()
                        .size(20.)
                        .color(INK),
                );
                ui.label(self.profile.label());
                ui.label(&v.algorithm);
                Frame::NONE
                    .inner_margin(10)
                    .corner_radius(4)
                    .fill(LIGHT)
                    .show(ui, |ui| {
                        ui.monospace(&v.fingerprint);
                    });
                ui.label("请通过可信渠道核对 SHA256 指纹。确认后保存到本机，后续连接自动校验。");
                ui.horizontal(|ui| {
                    (
                        ui.button("  拒绝  ").clicked(),
                        ui.add(primary("信任并保存")).clicked(),
                    )
                })
                .inner
            });
            if m.inner.0 || m.should_close() {
                self.end("已取消连接", None);
            } else if m.inner.1 {
                let v = self.verify.take().unwrap();
                self.check(store, v, true);
            }
        }
    }
}
