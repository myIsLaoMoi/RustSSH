use super::*;
use manager::Request;
use std::time::{Duration, Instant};
use storage::{Profile, Store};

const RETRY_SECONDS: [u64; 3] = [2, 5, 10];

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
    pub docks: Docks,
    pub live: bool,
    pub status: &'static str,
    pub startup_command: Option<String>,
    error: Option<String>,
    verify: Option<Verify>,
    prompt: Option<Prompt>,
    reconnect_attempts: usize,
    recovery_notice: Option<String>,
    retry_at: Option<Instant>,
}
impl Tab {
    fn login(profile: &Profile, secret: Zeroizing<String>) -> Login {
        Login {
            host: profile.host.clone(),
            port: profile.port,
            user: profile.user.clone(),
            key: profile.key.clone(),
            agent: profile.agent,
            password: secret,
            connect_timeout_secs: profile.connect_timeout_secs,
            keepalive_secs: profile.keepalive_secs,
        }
    }
    pub fn start(
        id: u64,
        req: Request,
        size: ssh::Size,
        rt: &tokio::runtime::Handle,
        ctx: &egui::Context,
    ) -> Self {
        let mut tab = Self {
            id,
            profile: req.profile,
            terminal: Terminal::new(size),
            docks: Docks::default(),
            session: None,
            live: false,
            status: "正在连接",
            startup_command: None,
            error: None,
            recovery_notice: None,
            verify: None,
            prompt: None,
            reconnect_attempts: 0,
            retry_at: None,
        };
        tab.connect(req.secret, rt, ctx);
        tab
    }
    fn connect(
        &mut self,
        mut secret: Zeroizing<String>,
        rt: &tokio::runtime::Handle,
        ctx: &egui::Context,
    ) {
        if self.profile.encrypted.is_some()
            && self.profile.key.is_none()
            && !self.profile.agent
            && secret.is_empty()
        {
            match self.profile.password() {
                Ok(s) => secret = s,
                Err(e) => self.error = Some(e.to_string()),
            }
        }
        // Only the catalog may keep a saved password between attempts.
        self.profile.encrypted = None;
        self.session = Some(Session::start(
            rt,
            Self::login(&self.profile, secret),
            self.terminal.size,
            ctx.clone(),
        ));
    }
    fn refresh_profile(&mut self, store: &Store) {
        if self.profile.id == 0 {
            return;
        }
        if let Some(p) = store
            .catalog
            .get(self.profile.id)
            .filter(|p| p.same_login(&self.profile))
        {
            self.profile = p.clone();
        } else {
            self.profile.auto_reconnect = false;
        }
    }
    fn failed(&mut self, error: anyhow::Error, now: Instant) {
        let attempt = self.reconnect_attempts;
        if self.profile.auto_reconnect
            && (self.live || attempt > 0)
            && self.verify.is_none()
            && ssh::transport_failure(&error)
            && let Some(&delay) = RETRY_SECONDS.get(attempt)
        {
            self.end("连接中断，准备重连", None);
            self.reconnect_attempts = attempt + 1;
            self.retry_at = Some(now + Duration::from_secs(delay));
        } else if attempt > 0 {
            self.end(
                "重连失败",
                Some(format!(
                    "第 {attempt} 次自动重连失败，已停止重试。\n{error:#}"
                )),
            );
        } else {
            self.end(
                if self.live {
                    "连接中断"
                } else {
                    "连接失败"
                },
                Some(format!("{error:#}")),
            );
        }
    }
    pub fn waiting(&self) -> bool {
        self.retry_at.is_some()
    }
    pub fn countdown(&self) -> Option<String> {
        let left = self.retry_at?.saturating_duration_since(Instant::now());
        Some(format!(
            "{} 秒后重连（{}/{}）",
            left.as_millis().div_ceil(1000),
            self.reconnect_attempts,
            RETRY_SECONDS.len()
        ))
    }
    pub fn reconnect_if_due(
        &mut self,
        ctx: &egui::Context,
        rt: &tokio::runtime::Handle,
        store: &Store,
        now: Instant,
        visible: bool,
    ) {
        let Some(at) = self.retry_at else { return };
        if now < at {
            let left = at - now;
            ctx.request_repaint_after(if visible {
                left.min(Duration::from_secs(1))
            } else {
                left
            });
            return;
        }
        self.reconnect(ctx, rt, store, true);
    }
    pub fn reconnect(
        &mut self,
        ctx: &egui::Context,
        rt: &tokio::runtime::Handle,
        store: &Store,
        automatic: bool,
    ) {
        if self.session.is_some() {
            return;
        }
        self.refresh_profile(store);
        if automatic && !self.profile.auto_reconnect {
            self.profile.encrypted = None;
            self.end("自动重连已取消", None);
            return;
        }
        if !automatic {
            self.reconnect_attempts = 0;
        }
        self.retry_at = None;
        self.error = None;
        self.status = "正在重连";
        self.terminal.new_shell();
        self.connect(Default::default(), rt, ctx);
        ctx.request_repaint();
    }
    pub fn pending(&self) -> bool {
        self.error.is_some()
            || self.recovery_notice.is_some()
            || self.terminal.pending_paste.is_some()
            || self.verify.is_some()
            || self.prompt.is_some()
            || self.session.as_ref().is_some_and(|s| s.files.pending())
    }
    pub fn dot(&self) -> Color {
        if self.live {
            palette::ONLINE
        } else if self.session.is_some() || self.waiting() {
            palette::AMBER
        } else if self.error.is_some() {
            RED
        } else {
            palette::MUTED
        }
    }
    pub fn end(&mut self, status: &'static str, err: Option<String>) {
        if let Some(s) = &self.session {
            let copies = s.files.recovery_paths();
            if !copies.is_empty() {
                self.recovery_notice = Some(format!(
                    "自动回传已停止，请检查本地副本：\n{}",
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
    pub fn poll(&mut self, ctx: &egui::Context, store: &mut Store, active: bool, visible: bool) {
        let mut budget: usize = if visible { 256 * 1024 } else { 64 * 1024 };
        let mut startup_command = None;
        if let Some(s) = &mut self.session {
            s.set_visible(visible);
            s.files.poll();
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
                    startup_command = self.startup_command.take();
                }
                Ok(Event::Data(bytes)) => {
                    if matches!(self.docks.tool, Tool::Files | Tool::Tasks) {
                        s.files.observe(&bytes);
                    }
                    self.terminal.feed(&bytes);
                    budget = budget.saturating_sub(bytes.len());
                    if budget == 0 {
                        if visible {
                            ctx.request_repaint();
                        } else {
                            ctx.request_repaint_after(std::time::Duration::from_millis(20));
                        }
                        break;
                    }
                }
                Ok(Event::Closed(Ok(()))) => self.end("远程会话已结束", None),
                Ok(Event::Closed(Err(e))) => self.failed(e, Instant::now()),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.end("连接中断", Some("网络任务已退出".into()));
                }
            }
        }
        self.sync_panels(active);
        let bytes = self.terminal.replies(ctx);
        self.send(bytes);
        if let Some(command) = startup_command {
            self.send(command.into_bytes());
        }
    }
    // A layout can already be visible during authentication or after disconnect.
    // Only the foreground shell may start file browsing and monitoring.
    pub fn sync_panels(&mut self, active: bool) {
        if let Some(s) = &mut self.session {
            if s.files.take_queue_request() {
                self.docks.tool = Tool::Tasks;
            }
            s.monitor
                .set_active(self.live && active && self.docks.monitor);
            s.files
                .set_visible(self.live && active && self.docks.tool == Tool::Files);
        }
    }
    pub fn dialogs(&mut self, ctx: &egui::Context, store: &Store) {
        if let Some(s) = &mut self.session
            && s.files.pending()
        {
            let input = s.files.dialog(ctx);
            self.send(input);
        } else if let Some(error) = self.recovery_notice.as_ref().or(self.error.as_ref()) {
            let m = dialog("error").show(ctx, |ui| {
                ui.set_width(460.);
                ui.heading(if self.recovery_notice.is_some() {
                    "自动回传已停止"
                } else {
                    self.status
                });
                ui.colored_label(QUIET, self.profile.label());
                egui::ScrollArea::vertical()
                    .max_height(230.)
                    .show(ui, |ui| {
                        ui.colored_label(RED, error);
                    });
                ui.separator();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add(primary("关闭")).clicked()
                })
                .inner
            });
            if (m.inner || m.should_close()) && self.recovery_notice.take().is_none() {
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
                let ready = !p.secret.is_empty();
                let (cancel, ok) = dialog_actions(ui, "取消", primary("连接"), ready);
                (
                    cancel,
                    ready && (ok || ctx.input(|i| i.key_pressed(Key::Enter))),
                )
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
                ui.colored_label(QUIET, &v.algorithm);
                Frame::NONE
                    .inner_margin(10)
                    .corner_radius(4)
                    .fill(palette::HOVER)
                    .stroke((1., palette::TINT))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.label(RichText::new(&v.fingerprint).monospace().color(INK));
                    });
                ui.label("请通过可信渠道核对 SHA256 指纹。确认后保存到本机，后续连接自动校验。");
                dialog_actions(ui, "拒绝", primary("信任并保存"), true)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{recovery_app, wait_for};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    #[test]
    fn recovery_keeps_edit_notice_even_after_login() {
        let dir = storage::tests::Temp::new();
        let ctx = egui::Context::default();
        let mut app = recovery_app(&dir, &ctx, Arc::default());
        let tab = &mut app.tabs[0];
        tab.session.as_mut().unwrap().files = files::Panel::with_test_edit();
        tab.failed(russh::Error::Disconnect.into(), Instant::now());
        assert!(tab.waiting());
        tab.reconnect(&ctx, app.rt.handle(), &app.store, false);
        wait_for(&mut app, &ctx, |a| a.tabs[0].live);
        let tab = &app.tabs[0];
        assert!(tab.pending());
        assert!(
            tab.recovery_notice
                .as_ref()
                .unwrap()
                .contains("fixture-edit.txt")
        );
    }

    #[test]
    fn recovery_resets_on_success_and_stops_after_three_real_attempts() {
        let dir = storage::tests::Temp::new();
        let ctx = egui::Context::default();
        let offline = Arc::new(AtomicBool::new(false));
        let mut app = recovery_app(&dir, &ctx, offline.clone());
        for outage in [false, true] {
            offline.store(outage, Ordering::SeqCst);
            app.tabs[0].send(b"fixture-drop-transport".to_vec());
            for (attempt, seconds) in [2, 5, 10].into_iter().enumerate() {
                let start = Instant::now();
                wait_for(&mut app, &ctx, |a| a.tabs[0].session.is_none());
                let tab = &mut app.tabs[0];
                assert_eq!(tab.reconnect_attempts, attempt + 1, "{:?}", tab.error);
                let due = tab.retry_at.unwrap();
                let delay = Duration::from_secs(seconds);
                assert!((start + delay..=Instant::now() + delay).contains(&due));
                tab.reconnect_if_due(
                    &ctx,
                    app.rt.handle(),
                    &app.store,
                    due - Duration::from_millis(1),
                    false,
                );
                assert!(tab.session.is_none());
                tab.reconnect_if_due(&ctx, app.rt.handle(), &app.store, due, false);
                assert!(tab.session.is_some() && !tab.waiting());
                if !outage {
                    wait_for(&mut app, &ctx, |a| a.tabs[0].live);
                    assert_eq!(app.tabs[0].reconnect_attempts, 0);
                    break;
                }
            }
        }
        wait_for(&mut app, &ctx, |a| a.tabs[0].session.is_none());
        let tab = &app.tabs[0];
        assert!(!tab.waiting());
        assert!(
            tab.error
                .as_deref()
                .unwrap()
                .contains("第 3 次自动重连失败")
        );
    }
}
