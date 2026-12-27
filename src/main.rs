#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod files;
mod manager;
mod monitor;
mod ssh;
mod storage;
mod tab;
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
use zeroize::Zeroizing;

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

use manager::{Manager, Request};
use storage::Store;
use tab::Tab;

#[derive(Clone, Copy)]
enum Close {
    One(u64),
    Others(u64),
    Disconnect(u64),
    Exit,
}
impl Close {
    fn includes(self, id: u64) -> bool {
        match self {
            Self::One(x) | Self::Disconnect(x) => x == id,
            Self::Others(x) => x != id,
            Self::Exit => true,
        }
    }
}
enum Action {
    New,
    Manager,
    Files,
    Monitor,
    Select(u64),
    Duplicate(u64),
    Retry(u64),
    Close(Close),
    Move(u64, u64),
}

struct App {
    tabs: Vec<Tab>,
    active: u64,
    serial: u64,
    scroll: bool,
    manager: Manager,
    store: Store,
    closing: Option<Close>,
    exiting: bool,
    size: ssh::Size,
    rt: tokio::runtime::Runtime,
}
impl App {
    fn new(store: Store) -> anyhow::Result<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("rustssh")
            .enable_all()
            .build()?;
        let mut manager = Manager::default();
        manager.visible = store.settings.show_manager;
        Ok(Self {
            tabs: vec![],
            active: 0,
            serial: 0,
            scroll: false,
            manager,
            store,
            closing: None,
            exiting: false,
            size: (100, 30),
            rt,
        })
    }
    fn index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }
    fn current(&self) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == self.active)
    }
    fn start(&mut self, ctx: &egui::Context, req: Request, replace: Option<usize>) {
        self.serial += 1;
        self.active = self.serial;
        let t = Tab::start(self.active, req, self.size, self.rt.handle(), ctx);
        if let Some(i) = replace {
            self.tabs[i] = t;
        } else {
            self.tabs.push(t);
        }
        self.scroll = true;
        ctx.request_repaint();
    }
    fn close(&mut self, ctx: &egui::Context, what: Close) {
        match what {
            Close::Exit => {
                self.exiting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Close::Disconnect(id) => {
                if let Some(i) = self.index(id) {
                    self.tabs[i].end("已断开", None);
                }
            }
            _ => {
                let old = self.index(self.active).unwrap_or(0);
                self.tabs.retain(|t| !what.includes(t.id));
                if self.current().is_none() {
                    self.active = self.tabs.get(old).or(self.tabs.last()).map_or(0, |t| t.id);
                    self.scroll = true;
                }
            }
        }
    }
    fn perform(&mut self, ctx: &egui::Context, a: Action) {
        match a {
            Action::New => self.manager.new_profile(),
            Action::Files | Action::Monitor => {
                if let Some(i) = self.index(self.active)
                    && let Some(s) = &mut self.tabs[i].session
                {
                    if matches!(a, Action::Monitor) {
                        s.monitor.toggle();
                    } else {
                        s.files.toggle();
                    }
                }
            }
            Action::Manager => self.manager.visible = true,
            Action::Select(id) => {
                self.active = id;
                self.scroll = true;
            }
            Action::Move(id, target) => {
                if let (Some(from), Some(to)) = (self.index(id), self.index(target)) {
                    let tab = self.tabs.remove(from);
                    self.tabs.insert(to, tab);
                    self.active = id;
                    self.scroll = true;
                }
            }
            Action::Duplicate(id) | Action::Retry(id) => {
                let Some(i) = self.index(id) else { return };
                let t = &self.tabs[i];
                let replace = matches!(a, Action::Retry(_)) && t.session.is_none();
                let p = &t.profile;
                let profile = self
                    .store
                    .catalog
                    .get(p.id)
                    .filter(|x| x.same_login(p))
                    .unwrap_or(p)
                    .clone();
                self.start(
                    ctx,
                    Request {
                        profile,
                        secret: Default::default(),
                    },
                    replace.then_some(i),
                );
            }
            Action::Close(c) => {
                if self
                    .tabs
                    .iter()
                    .any(|t| c.includes(t.id) && t.session.is_some())
                {
                    self.closing = Some(c);
                } else {
                    self.close(ctx, c);
                }
            }
        }
        ctx.request_repaint();
    }
    fn shortcut(&self, ctx: &egui::Context) -> Option<Action> {
        ctx.input(|i| {
            for e in &i.events {
                let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers: m,
                    ..
                } = e
                else {
                    continue;
                };
                if m.ctrl && !m.alt {
                    match (key, m.shift) {
                        (Key::N, false) => return Some(Action::New),
                        (Key::T, false) => return Some(Action::Manager),
                        (Key::W, true) => return Some(Action::Close(Close::One(self.active))),
                        (Key::D, true) => return Some(Action::Duplicate(self.active)),
                        (Key::Tab, back) => {
                            let len = self.tabs.len();
                            let next =
                                (self.index(self.active)? + if back { len - 1 } else { 1 }) % len;
                            return Some(Action::Select(self.tabs[next].id));
                        }
                        _ => (),
                    }
                }
                if m.alt && !m.ctrl && !m.shift {
                    let keys = [
                        Key::Num1,
                        Key::Num2,
                        Key::Num3,
                        Key::Num4,
                        Key::Num5,
                        Key::Num6,
                        Key::Num7,
                        Key::Num8,
                        Key::Num9,
                    ];
                    if let Some(n) = keys.iter().position(|k| k == key) {
                        return self.tabs.get(n).map(|t| Action::Select(t.id));
                    }
                }
            }
            None
        })
    }
    fn blocked(&self) -> bool {
        self.manager.active() || self.closing.is_some() || self.current().is_some_and(Tab::pending)
    }
    fn dialogs(&mut self, ctx: &egui::Context) {
        if let Some(c) = self.closing {
            let m = dialog("close").show(ctx, |ui| {
                ui.set_width(360.);
                let n = self
                    .tabs
                    .iter()
                    .filter(|t| c.includes(t.id) && t.session.is_some())
                    .count();
                ui.heading(match c {
                    Close::Exit => "退出 RustSSH？",
                    Close::Disconnect(_) => "断开连接？",
                    Close::Others(_) => "关闭其他标签？",
                    Close::One(_) => "关闭标签？",
                });
                if let Close::One(id) | Close::Disconnect(id) = c
                    && let Some(i) = self.index(id)
                {
                    ui.label(self.tabs[i].profile.label());
                }
                let jobs: usize = self
                    .tabs
                    .iter()
                    .filter(|t| c.includes(t.id))
                    .filter_map(|t| t.session.as_ref())
                    .map(|s| s.files.running())
                    .sum();
                if jobs > 0 {
                    ui.colored_label(
                        RED,
                        format!("还有 {jobs} 项传输或编辑任务。断开后将停止传输和自动回传。编辑副本保留在 %TEMP% 下的 RustSSH- 文件夹。"),
                    );
                }
                ui.label(format!("将中断 {n} 个会话，正在运行的命令可能停止。"));
                ui.horizontal(|ui| {
                    (
                        ui.button("  取消  ").clicked(),
                        ui.add(primary("确认断开")).clicked(),
                    )
                })
                .inner
            });
            if m.inner.0 || m.should_close() {
                self.closing = None;
            } else if m.inner.1 {
                self.closing = None;
                self.close(ctx, c);
            }
        } else if self.manager.active() {
            if let Some(req) = self.manager.show(ctx, &mut self.store) {
                self.start(ctx, req, None);
            }
        } else if let Some(i) = self.index(self.active) {
            self.tabs[i].dialogs(ctx, &self.store);
        }
    }
    fn panels(&mut self, ui: &mut Ui) {
        let mut action = None;
        let id = self.active;
        let current = self.current();
        let idle = current.is_none_or(|t| t.session.is_none());
        egui::Panel::top("toolbar")
            .frame(
                Frame::NONE
                    .fill(Color::WHITE)
                    .inner_margin(Margin::symmetric(16, 9)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui.available_width() < 760. {
                        ui.spacing_mut().item_spacing.x = 4.;
                    }
                    let (logo, _) = ui.allocate_exact_size(vec2(30., 30.), egui::Sense::hover());
                    mark(ui.painter(), logo, BLUE, Color::WHITE);
                    ui.label(RichText::new("RustSSH").size(20.).strong().color(INK));
                    ui.separator();
                    if ui
                        .add(primary("连接管理器"))
                        .on_hover_text("Ctrl+T")
                        .clicked()
                    {
                        action = Some(Action::Manager);
                    }
                    if ui.button("＋ 新建连接").on_hover_text("Ctrl+N").clicked() {
                        action = Some(Action::New);
                    }
                    if let Some(t) = current
                        && t.live
                        && let Some(s) = &t.session
                    {
                        if ui
                            .selectable_label(s.files.visible, "远程文件")
                            .on_hover_text("展开或收起 SFTP 面板")
                            .clicked()
                        {
                            action = Some(Action::Files);
                        }
                        if ui
                            .selectable_label(s.monitor.visible, "系统监控")
                            .on_hover_text("使用独立 SSH 通道读取 Linux 资源用量")
                            .clicked()
                        {
                            action = Some(Action::Monitor);
                        }
                    }
                    if current.is_some() {
                        if ui
                            .button("复制会话")
                            .on_hover_text("Ctrl+Shift+D")
                            .clicked()
                        {
                            action = Some(Action::Duplicate(id));
                        }
                        if ui
                            .button(if idle { "重新连接" } else { "断开连接" })
                            .clicked()
                        {
                            action = Some(if idle {
                                Action::Retry(id)
                            } else {
                                Action::Close(Close::Disconnect(id))
                            });
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.colored_label(QUIET, concat!("v", env!("CARGO_PKG_VERSION")));
                    });
                });
            });
        egui::Panel::bottom("status")
            .frame(
                Frame::NONE
                    .fill(LIGHT)
                    .inner_margin(Margin::symmetric(16, 6)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(10., 12.), egui::Sense::hover());
                    ui.painter()
                        .circle_filled(r.center(), 4., current.map_or(QUIET, Tab::dot));
                    ui.colored_label(INK, current.map_or("未连接", |t| t.status));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (w, h) = self.size;
                        ui.colored_label(QUIET, format!("{w} × {h}"));
                        ui.separator();
                        ui.colored_label(QUIET, "UTF-8   ·   SSH2");
                        ui.separator();
                        ui.colored_label(
                            QUIET,
                            format!("{} 个会话", self.tabs.iter().filter(|t| t.live).count()),
                        );
                        if let Some(t) = current {
                            ui.add(egui::Label::new(t.profile.label()).truncate());
                        }
                    });
                });
            });
        if !self.tabs.is_empty() {
            egui::Panel::top("tabs")
                .show_separator_line(false)
                .frame(
                    Frame::NONE
                        .fill(Color::from_rgb(225, 232, 242))
                        .inner_margin(Margin::symmetric(8, 4)),
                )
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if ui.button(" ＋ ").on_hover_text("打开连接管理器").clicked() {
                            action = Some(Action::Manager);
                        }
                        let tab_width =
                            (ui.available_width() / self.tabs.len() as f32 - 3.).clamp(96., 157.);
                        egui::ScrollArea::horizontal()
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.x = 3.;
                                for t in &self.tabs {
                                    let tid = t.id;
                                    let active = tid == id;
                                    let (rect, _) = ui.allocate_exact_size(
                                        vec2(tab_width, 32.),
                                        egui::Sense::hover(),
                                    );
                                    let mut body = rect;
                                    body.max.x -= 26.;
                                    let resp = ui
                                        .interact(
                                            body,
                                            egui::Id::unique(("tab", tid)),
                                            egui::Sense::click_and_drag(),
                                        )
                                        .on_hover_text(format!(
                                            "{}\n{}   {}",
                                            t.profile.name,
                                            t.profile.label(),
                                            t.status
                                        ));
                                    if active && self.scroll {
                                        ui.scroll_to_rect(rect, None);
                                    }
                                    if resp.clicked() {
                                        action = Some(Action::Select(tid));
                                    }
                                    if resp.middle_clicked() {
                                        action = Some(Action::Close(Close::One(tid)));
                                    }
                                    resp.dnd_set_drag_payload(tid);
                                    let over = resp.dnd_hover_payload::<u64>().is_some();
                                    if let Some(source) = resp.dnd_release_payload::<u64>() {
                                        action = Some(Action::Move(*source, tid));
                                    }
                                    let fg = if active { Color::WHITE } else { INK };
                                    let p = ui.painter_at(rect);
                                    p.rect_filled(
                                        rect,
                                        5.,
                                        if active {
                                            BG
                                        } else if resp.hovered() {
                                            Color::WHITE
                                        } else {
                                            LIGHT
                                        },
                                    );
                                    if over {
                                        p.line_segment(
                                            [rect.left_top(), rect.left_bottom()],
                                            (3., BLUE),
                                        );
                                    }
                                    p.circle_filled(
                                        rect.left_center() + vec2(12., 0.),
                                        4.,
                                        t.dot(),
                                    );
                                    p.with_clip_rect(body.intersect(ui.clip_rect())).text(
                                        rect.left_center() + vec2(23., 0.),
                                        Align2::LEFT_CENTER,
                                        if t.session.as_ref().is_some_and(|s| s.files.pending()) {
                                            format!("待确认 · {}", t.profile.name)
                                        } else {
                                            t.profile.name.clone()
                                        },
                                        FontId::proportional(14.),
                                        fg,
                                    );
                                    let close = ui.interact(
                                        Rect::from_min_max(body.right_top(), rect.right_bottom()),
                                        egui::Id::unique(("close", tid)),
                                        egui::Sense::click(),
                                    );
                                    p.text(
                                        close.rect.center(),
                                        Align2::CENTER_CENTER,
                                        "×",
                                        FontId::proportional(18.),
                                        if close.hovered() { RED } else { fg },
                                    );
                                    if close.clicked() {
                                        action = Some(Action::Close(Close::One(tid)));
                                    }
                                    resp.context_menu(|ui| {
                                        for (label, cmd) in [
                                            ("复制会话", Action::Duplicate(tid)),
                                            (
                                                if t.session.is_some() {
                                                    "断开连接"
                                                } else {
                                                    "重新连接"
                                                },
                                                if t.session.is_some() {
                                                    Action::Close(Close::Disconnect(tid))
                                                } else {
                                                    Action::Retry(tid)
                                                },
                                            ),
                                            ("关闭标签", Action::Close(Close::One(tid))),
                                            ("关闭其他标签", Action::Close(Close::Others(tid))),
                                        ] {
                                            if ui.button(label).clicked() {
                                                action = Some(cmd);
                                                ui.close();
                                            }
                                        }
                                    });
                                }
                            });
                    });
                });
        }
        self.scroll = false;
        if let Some(a) = action {
            self.perform(ui.ctx(), a);
        }
    }
    fn screen(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let rect = ui.available_rect_before_wrap();
        let font = FontId::monospace(16.);
        let cell = ui.fonts_mut(|f| {
            vec2(
                f.glyph_width(&font, 'M').ceil(),
                f.row_height(&font).ceil() + 2.,
            )
        });
        self.size = (
            (rect.width() / cell.x).clamp(10., 800.) as u32,
            (rect.height() / cell.y).clamp(3., 400.) as u32,
        );
        let blocked = self.blocked() || egui::Popup::is_any_open(&ctx);
        if let Some(i) = self.index(self.active) {
            let t = &mut self.tabs[i];
            if t.terminal.size != self.size {
                t.terminal.resize(self.size);
                if let Some(s) = &t.session {
                    let _ = s.size.send(self.size);
                }
                ctx.request_repaint();
            }
            if t.live || t.session.is_none() {
                t.terminal.draw(ui, rect, cell, font, t.live && !blocked);
                if !t.live
                    && ui
                        .put(
                            Rect::from_center_size(
                                rect.center_bottom() - vec2(0., 25.),
                                vec2(220., 36.),
                            ),
                            primary("会话已结束    ·    重新连接"),
                        )
                        .clicked()
                {
                    self.perform(&ctx, Action::Retry(self.active));
                }
                return;
            }
        }
        let center = rect.center() - vec2(0., 12.);
        let p = ui.painter();
        mark(
            p,
            Rect::from_center_size(center - vec2(0., 63.), vec2(60., 60.)),
            Color::from_rgb(30, 49, 77),
            Color::from_rgb(125, 183, 255),
        );
        let t = self.current();
        p.text(
            center,
            Align2::CENTER_CENTER,
            t.map_or("连接到服务器", |t| t.status),
            FontId::proportional(23.),
            Color::WHITE,
        );
        p.text(
            center + vec2(0., 35.),
            Align2::CENTER_CENTER,
            t.map_or_else(
                || "Ctrl+N  新建连接      Ctrl+T  连接管理器".into(),
                |t| t.profile.label(),
            ),
            FontId::proportional(14.),
            Color::from_rgb(157, 175, 202),
        );
        if t.is_none()
            && ui
                .put(
                    Rect::from_center_size(center + vec2(0., 90.), vec2(176., 38.)),
                    primary("打开连接管理器"),
                )
                .clicked()
        {
            self.manager.visible = true;
        }
    }
    fn frame(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        ui.spacing_mut().item_spacing.y = 0.;
        if ctx.current_pass_index() == 0 && !egui::Popup::is_any_open(&ctx) {
            let path_focus =
                ctx.memory(|m| m.has_focus(egui::Id::unique(("remote-path", self.active))));
            if !self.blocked() && !path_focus {
                if let Some(a) = self.shortcut(&ctx) {
                    self.perform(&ctx, a);
                } else if let Some(i) = self.index(self.active) {
                    let t = &mut self.tabs[i];
                    let bytes = t.terminal.input(&ctx, t.live);
                    t.send(bytes);
                    if t.live {
                        ctx.memory_mut(|m| {
                            if let Some(id) = m.focused() {
                                m.surrender_focus(id)
                            }
                        });
                        ctx.input_mut(|i| {
                            i.events.retain(|e| !matches!(e, egui::Event::Key { .. }))
                        });
                    }
                }
            } else if self.manager.visible && matches!(self.shortcut(&ctx), Some(Action::New)) {
                self.manager.begin_new();
            }
        }
        self.panels(ui);
        for tab in &mut self.tabs {
            if let Some(s) = &mut tab.session {
                s.monitor.set_active(tab.id == self.active);
            }
        }
        let allow = !self.blocked() && !egui::Popup::is_any_open(&ctx);
        if let Some(i) = self.index(self.active)
            && self.tabs[i].live
            && let Some(s) = &mut self.tabs[i].session
        {
            // Keep the file toolbar full width on smaller displays.
            if ui.available_width() < 960. {
                s.files.show(ui, self.active, allow);
                s.monitor.show(ui, self.active);
            } else {
                s.monitor.show(ui, self.active);
                s.files.show(ui, self.active, allow);
            }
        }
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(BG).inner_margin(12))
            .show(ui, |ui| self.screen(ui));
        self.dialogs(&ctx);
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if !self.exiting
            && ctx.input(|i| i.viewport().close_requested())
            && self.tabs.iter().any(|t| t.session.is_some())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.closing = Some(Close::Exit);
        }
        for t in &mut self.tabs {
            t.poll(ctx, &mut self.store, t.id == self.active);
        }
    }
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.frame(ui);
    }
}

struct StartupError(String);
impl eframe::App for StartupError {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("无法打开本地数据");
            ui.label(&self.0);
            ui.label("请检查 EXE 所在文件夹是否可写，并确认没有其他实例在使用同一个 data 目录。");
        });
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
        // System fonts are large. Deny writers while the mapped view is in use.
        use std::os::windows::fs::OpenOptionsExt;
        if let Ok(file) = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(dir.join(name))
        {
            // SAFETY: the read-only view retains the non-writable file handle, and
            // Windows disallows conflicting writable opens while it is held.
            struct FontFile {
                map: memmap2::Mmap,
                _file: std::fs::File,
            }
            impl AsRef<[u8]> for FontFile {
                fn as_ref(&self) -> &[u8] {
                    &self.map
                }
            }
            let data = match unsafe { memmap2::Mmap::map(&file) } {
                Ok(map) => {
                    egui::FontData::from_blob(std::sync::Arc::new(FontFile { map, _file: file }), 0)
                }
                Err(_) => match std::fs::read(dir.join(name)) {
                    Ok(bytes) => egui::FontData::from_owned(bytes),
                    Err(_) => continue,
                },
            };
            fonts.font_data.insert("zh".into(), data.into());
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
        s.visuals.selection.bg_fill = Color::from_rgb(190, 219, 255);
        s.visuals.selection.stroke.color = Color::WHITE;
        s.visuals.extreme_bg_color = LIGHT;
    });
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RustSSH")
            .with_drag_and_drop(true)
            .with_inner_size([1080., 700.])
            .with_min_inner_size([680., 460.]),
        ..Default::default()
    };
    eframe::run_native(
        "RustSSH",
        options,
        Box::new(|cc| {
            configure(&cc.egui_ctx);
            let app = (|| -> anyhow::Result<App> {
                let path = std::env::current_exe()?.with_file_name("data");
                App::new(Store::open(path)?)
            })();
            match app {
                Ok(app) => Ok(Box::new(app)),
                Err(e) => Ok(Box::new(StartupError(format!("{e:#}")))),
            }
        }),
    )
}
