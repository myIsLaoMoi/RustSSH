#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod manager;
mod ssh;
mod storage;
mod terminal;
#[cfg(test)]
mod tests;

use eframe::egui::{
    self, Align, Align2, Button, Color32 as Color, FontId, Frame, Key, Layout, Margin, Rect,
    RichText, Ui, vec2,
};
use ssh::{Event, Login, Session};
use terminal::{BG, Terminal};
use tokio::sync::{mpsc::error::TryRecvError, oneshot};
use zeroize::{Zeroize, Zeroizing};

const BLUE: Color = Color::from_rgb(30, 102, 212);
const INK: Color = Color::from_rgb(29, 48, 75);
const QUIET: Color = Color::from_rgb(86, 105, 130);
const LIGHT: Color = Color::from_rgb(241, 245, 250);
const RED: Color = Color::from_rgb(187, 54, 59);

fn primary(text: &str) -> Button<'_> {
    Button::new(RichText::new(text).size(14.).color(Color::WHITE))
        .fill(BLUE)
        .stroke(egui::Stroke::NONE)
        .corner_radius(5)
        .min_size(vec2(92., 32.))
}

fn dialog(id: &str) -> egui::Modal {
    egui::Modal::new(egui::Id::unique(id)).frame(
        Frame::NONE
            .fill(Color::WHITE)
            .inner_margin(24)
            .corner_radius(10),
    )
}

#[derive(Default)]
struct Form {
    host: String,
    port: String,
    user: String,
    password: Zeroizing<String>,
    error: String,
    focus: bool,
}
impl Form {
    fn login(&mut self) -> Result<Login, &'static str> {
        let host = self.host.trim();
        let user = self.user.trim();
        if host.is_empty() || host.chars().any(char::is_whitespace) || host.contains('/') {
            return Err("请输入主机名或 IP 地址");
        }
        let port = self
            .port
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|p| *p != 0)
            .ok_or("端口应在 1 到 65535 之间")?;
        if user.is_empty() {
            return Err("请输入用户名");
        }
        if self.password.is_empty() {
            return Err("请输入密码");
        }
        Ok(Login {
            key: None,
            host: host.to_owned(),
            user: user.to_owned(),
            port,
            password: std::mem::take(&mut self.password),
        })
    }
}

struct Verify {
    algorithm: String,
    fingerprint: String,
    answer: oneshot::Sender<bool>,
}

struct App {
    runtime: tokio::runtime::Runtime,
    form: Form,
    editing: bool,
    verify: Option<Verify>,
    session: Option<Session>,
    live: bool,
    label: String,
    status: String,
    error: Option<String>,
    terminal: Terminal,
}

impl App {
    fn new() -> Self {
        Self {
            runtime: tokio::runtime::Runtime::new().unwrap(),
            form: Form {
                port: "22".into(),
                ..Form::default()
            },
            editing: false,
            verify: None,
            session: None,
            live: false,
            status: "未连接".into(),
            label: String::new(),
            error: None,
            terminal: Terminal::new((100, 30)),
        }
    }
    fn open(&mut self, retry: bool) {
        if !retry {
            self.form = Form {
                port: "22".into(),
                ..Form::default()
            };
        }
        self.form.error.clear();
        self.form.focus = true;
        self.editing = true;
    }
    fn end(&mut self, status: &str, err: Option<String>) {
        self.session = None;
        self.live = false;
        self.verify = None;
        self.status = status.into();
        self.error = err;
    }
    fn start(&mut self, ctx: &egui::Context) {
        let login = match self.form.login() {
            Ok(l) => l,
            Err(msg) => {
                self.form.error = msg.into();
                return;
            }
        };
        self.editing = false;
        self.error = None;
        self.label = format!("{}@{}:{}", login.user, login.host, login.port);
        self.terminal = Terminal::new(self.terminal.size);
        self.status = "正在连接".into();
        self.session = Some(Session::start(
            self.runtime.handle(),
            login,
            self.terminal.size,
            ctx.clone(),
        ));
    }
    fn send(&mut self, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        if let Some(s) = &self.session
            && (bytes.len() > 1024 * 1024 || s.input.try_send(bytes).is_err())
        {
            self.error = Some("本次输入未发送，请检查连接并分段输入（每次不超过 1 MiB）。".into());
        }
    }
    fn poll(&mut self, ctx: &egui::Context) {
        let mut budget = 256 * 1024_i64;
        while let Some(s) = &mut self.session {
            match s.events.try_recv() {
                Ok(Event::Verify {
                    algorithm,
                    fingerprint,
                    answer,
                }) => {
                    self.verify = Some(Verify {
                        algorithm,
                        fingerprint,
                        answer,
                    });
                    self.status = "等待确认指纹".into();
                }
                Ok(Event::Unlock(_)) => self.end("未输入私钥口令", None),
                Ok(Event::Ready) => {
                    self.live = true;
                    self.status = "已连接".into();
                }
                Ok(Event::Data(bytes)) => {
                    self.terminal.feed(&bytes);
                    budget -= bytes.len() as i64;
                    if budget <= 0 {
                        ctx.request_repaint();
                        break;
                    }
                }
                Ok(Event::Closed(Ok(()))) => self.end("远程会话已结束", None),
                Ok(Event::Closed(Err(e))) => self.end("连接失败", Some(format!("{e:#}"))),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.end("连接中断", Some("网络线程已退出".into()))
                }
            }
        }
        let bytes = self.terminal.replies(ctx);
        self.send(bytes);
    }
    fn dialogs(&mut self, ctx: &egui::Context) {
        if self.editing {
            let mut submit = false;
            let mut cancel = false;
            let enter = ctx.input(|i| i.key_pressed(Key::Enter));
            let f = &mut self.form;
            let modal = dialog("login").show(ctx, |ui| {
                ui.set_width(380.);
                ui.label(RichText::new("新建 SSH 连接").strong().size(20.).color(INK));
                ui.add_space(14.);
                let retry = !f.host.is_empty() && !f.user.is_empty();
                for (label, field, hint, secret) in [
                    ("主机", &mut f.host, "IP 地址或主机名", false),
                    ("端口", &mut f.port, "22", false),
                    ("用户名", &mut f.user, "登录用户名", false),
                    ("密码", &mut *f.password, "登录密码", true),
                ] {
                    ui.horizontal(|ui| {
                        ui.add_sized([52., 28.], egui::Label::new(label).halign(Align::Min));
                        let response = ui.add(
                            egui::TextEdit::singleline(field)
                                .id(egui::Id::unique(("login", label)))
                                .password(secret)
                                .hint_text(hint)
                                .margin(Margin::symmetric(9, 7))
                                .desired_width(f32::INFINITY),
                        );
                        if f.focus && ((retry && secret) || (!retry && label == "主机")) {
                            response.request_focus();
                        }
                    });
                    ui.add_space(5.);
                }
                f.focus = false;
                ui.add_space(12.);
                if f.error.is_empty() {
                    ui.colored_label(QUIET, "密码仅用于本次登录，不会保存到本地。");
                } else {
                    ui.colored_label(RED, &f.error);
                }
                ui.add_space(14.);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    submit = ui.add(primary("连接")).clicked() || enter;
                    cancel = ui.button("  取消  ").clicked();
                });
            });
            if cancel || modal.should_close() {
                self.editing = false;
                f.password.zeroize();
            } else if submit {
                self.start(ctx)
            }
            if !self.editing {
                egui::TextEdit::store_state(
                    ctx,
                    egui::Id::unique(("login", "密码")),
                    Default::default(),
                );
            }
        } else if let Some(v) = &self.verify {
            let mut accept = false;
            let mut reject = false;
            let modal=dialog("verify").show(ctx,|ui|{
                ui.set_width(490.);
                ui.label(RichText::new("核对服务器指纹").strong().size(20.).color(INK));
                ui.add_space(10.);
                ui.label(&self.label);
                ui.label(&v.algorithm);
                Frame::NONE.inner_margin(10).corner_radius(4).fill(LIGHT).show(ui,|ui|{ui.monospace(&v.fingerprint);});
                ui.add_space(8.);
                ui.label("请通过可信渠道核对上面的 SHA256 指纹。确认后才会发送密码。本次确认仅对当前连接有效。");
                ui.add_space(14.);
                ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                    accept=ui.add(primary("仅本次信任")).clicked();
                    reject=ui.button("  拒绝  ").clicked();
                });
            });
            if reject || modal.should_close() {
                self.end("已取消连接", None)
            } else if accept && let Some(v) = self.verify.take() {
                let _ = v.answer.send(true);
                self.status = "正在认证".into();
            }
        } else if let Some(msg) = &self.error {
            let modal = dialog("error").show(ctx, |ui| {
                ui.set_width(400.);
                ui.label(
                    RichText::new(if self.live {
                        "输入失败"
                    } else {
                        &self.status
                    })
                    .color(RED)
                    .size(18.),
                );
                ui.add_space(10.);
                ui.label(msg);
                ui.add_space(12.);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add(primary("关闭")).clicked()
                })
                .inner
            });
            if modal.inner || modal.should_close() {
                self.error = None;
            }
        }
    }

    fn panels(&mut self, ui: &mut Ui) {
        let idle = self.session.is_none();
        egui::Panel::top("toolbar")
            .frame(
                Frame::NONE
                    .fill(Color::WHITE)
                    .inner_margin(Margin::symmetric(16, 10)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (logo, _) = ui.allocate_exact_size(vec2(30., 30.), egui::Sense::hover());
                    mark(ui.painter(), logo, BLUE, Color::WHITE);
                    ui.label(RichText::new("RustSSH").size(20.).strong().color(INK));
                    ui.add_space(8.);
                    ui.separator();
                    ui.add_space(8.);
                    if ui.add_enabled(idle, primary("＋  新建连接")).clicked() {
                        self.open(false)
                    }
                    if ui
                        .add_enabled(
                            idle && !self.label.is_empty(),
                            Button::new("  重新连接  ").frame(false),
                        )
                        .clicked()
                    {
                        self.open(true)
                    }
                    if ui
                        .add_enabled(
                            !idle,
                            Button::new(if self.live || idle {
                                "  断开连接  "
                            } else {
                                "  取消连接  "
                            })
                            .frame(false),
                        )
                        .clicked()
                    {
                        self.end("已断开", None)
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.colored_label(QUIET, concat!("v", env!("CARGO_PKG_VERSION")));
                    });
                });
            });
        let dot = if self.live {
            Color::from_rgb(31, 164, 114)
        } else if self.session.is_some() {
            Color::from_rgb(213, 145, 43)
        } else {
            Color::from_rgb(139, 155, 175)
        };
        egui::Panel::bottom("status")
            .frame(
                Frame::NONE
                    .fill(LIGHT)
                    .inner_margin(Margin::symmetric(16, 6)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(10., 12.), egui::Sense::hover());
                    ui.painter().circle_filled(r.center(), 4., dot);
                    ui.colored_label(INK, &self.status);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (w, h) = self.terminal.size;
                        ui.colored_label(QUIET, format!("{w} × {h}"));
                        ui.separator();
                        ui.colored_label(QUIET, "UTF-8");
                        ui.separator();
                        ui.colored_label(QUIET, "SSH2");
                        if self.live && ui.available_width() > 310. {
                            ui.separator();
                            ui.colored_label(QUIET, "Ctrl+C 复制或中断     Ctrl+V 粘贴");
                        }
                    });
                });
            });
        egui::Panel::top("tab")
            .show_separator_line(false)
            .frame(
                Frame::NONE
                    .fill(Color::from_rgb(225, 232, 242))
                    .inner_margin(Margin {
                        left: 10,
                        top: 5,
                        right: 10,
                        bottom: 0,
                    }),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let width = if self.label.is_empty() { 126. } else { 310. };
                    let (r, _) = ui.allocate_exact_size(vec2(width, 32.), egui::Sense::hover());
                    let p = ui.painter_at(r);
                    p.rect_filled(
                        r,
                        egui::CornerRadius {
                            nw: 6,
                            ne: 6,
                            sw: 0,
                            se: 0,
                        },
                        BG,
                    );
                    p.circle_filled(r.left_center() + vec2(17., 0.), 4., dot);
                    p.text(
                        r.left_center() + vec2(31., 0.),
                        Align2::LEFT_CENTER,
                        if self.label.is_empty() {
                            "SSH 终端"
                        } else {
                            &self.label
                        },
                        FontId::proportional(14.),
                        Color::WHITE,
                    );
                });
            });
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll(ctx);
    }
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        ui.spacing_mut().item_spacing.y = 0.;
        let ctx = ui.ctx().clone();
        if ctx.current_pass_index() == 0
            && !self.editing
            && self.verify.is_none()
            && self.error.is_none()
        {
            if self.session.is_none() && ctx.input(|i| i.modifiers.ctrl && i.key_pressed(Key::N)) {
                self.open(false)
            } else if !self.label.is_empty() {
                let bytes = self.terminal.input(&ctx, self.live);
                self.send(bytes);
                if self.live {
                    // Terminal Tab and Enter must not focus or activate toolbar buttons.
                    ctx.memory_mut(|m| {
                        if let Some(id) = m.focused() {
                            m.surrender_focus(id)
                        }
                    });
                    ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Key { .. })));
                }
            }
        }
        self.panels(ui);
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(BG).inner_margin(12))
            .show(ui, |ui| {
                let rect = ui.available_rect_before_wrap();
                let font = FontId::monospace(16.);
                let cell = ui.fonts_mut(|f| {
                    vec2(
                        f.glyph_width(&font, 'M').ceil(),
                        f.row_height(&font).ceil() + 2.,
                    )
                });
                let size = (
                    (rect.width() / cell.x).clamp(10., 800.) as u32,
                    (rect.height() / cell.y).clamp(3., 400.) as u32,
                );
                if size != self.terminal.size {
                    self.terminal.resize(size);
                    if let Some(s) = &self.session {
                        let _ = s.size.send(size);
                    }
                    ctx.request_repaint();
                }
                if self.label.is_empty() || (self.session.is_some() && !self.live) {
                    let center = rect.center() - vec2(0., 12.);
                    let p = ui.painter();
                    mark(
                        p,
                        Rect::from_center_size(center - vec2(0., 63.), vec2(60., 60.)),
                        Color::from_rgb(30, 49, 77),
                        Color::from_rgb(125, 183, 255),
                    );
                    let idle = self.session.is_none();
                    p.text(
                        center,
                        Align2::CENTER_CENTER,
                        if idle {
                            "连接到服务器"
                        } else {
                            &self.status
                        },
                        FontId::proportional(23.),
                        Color::WHITE,
                    );
                    p.text(
                        center + vec2(0., 35.),
                        Align2::CENTER_CENTER,
                        if idle {
                            "输入主机地址和登录信息，开启 SSH 会话"
                        } else {
                            &self.label
                        },
                        FontId::proportional(14.),
                        Color::from_rgb(157, 175, 202),
                    );
                    if idle
                        && ui
                            .put(
                                Rect::from_center_size(center + vec2(0., 90.), vec2(176., 38.)),
                                primary("新建连接     Ctrl+N"),
                            )
                            .clicked()
                    {
                        self.open(false)
                    }
                } else {
                    self.terminal.draw(
                        ui,
                        rect,
                        cell,
                        font,
                        self.live && self.error.is_none() && !self.editing,
                    );
                    if !self.live {
                        let r = Rect::from_center_size(
                            rect.center_bottom() - vec2(0., 25.),
                            vec2(220., 36.),
                        );
                        if ui.put(r, primary("会话已结束    ·    重新连接")).clicked() {
                            self.open(true)
                        }
                    }
                }
            });
        self.dialogs(&ctx);
    }
}

fn mark(p: &egui::Painter, r: Rect, bg: Color, fg: Color) {
    let w = r.width();
    let point = |x: f32, y: f32| r.min + vec2(w * x, w * y);
    p.rect_filled(r, w / 5., bg);
    for line in [
        [point(0.24, 0.3), point(0.44, 0.5)],
        [point(0.44, 0.5), point(0.24, 0.7)],
        [point(0.51, 0.7), point(0.78, 0.7)],
    ] {
        p.line_segment(line, (w * 0.075, fg));
    }
}

fn configure(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Light);
    let mut fonts = egui::FontDefinitions::default();
    let dir = std::path::PathBuf::from(
        std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into()),
    )
    .join("Fonts");
    for name in ["msyh.ttc", "simhei.ttf", "simsun.ttc", "Deng.ttf"] {
        if let Ok(bytes) = std::fs::read(dir.join(name)) {
            fonts
                .font_data
                .insert("zh".into(), egui::FontData::from_owned(bytes).into());
            for family in fonts.families.values_mut() {
                family.push("zh".into());
            }
            break;
        }
    }
    ctx.set_fonts(fonts);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = vec2(9., 7.);
        s.spacing.interact_size.y = 24.;
        s.visuals.override_text_color = Some(INK);
        s.visuals.selection.bg_fill = BLUE;
        s.visuals.selection.stroke.color = Color::WHITE;
        s.visuals.extreme_bg_color = LIGHT;
    });
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RustSSH")
            .with_inner_size([1080., 700.])
            .with_min_inner_size([680., 460.]),
        ..Default::default()
    };
    eframe::run_native(
        "RustSSH",
        options,
        Box::new(|cc| {
            configure(&cc.egui_ctx);
            Ok(Box::new(App::new()))
        }),
    )
}
