#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod files;
mod manager;
mod monitor;
mod palette;
mod panes;
mod preferences;
mod splits;
mod ssh;
mod storage;
mod tab;
mod terminal;
#[cfg(test)]
mod tests;
mod transfer;
mod widgets;
mod workspace;
use workspace::{Docks, Tool};

use eframe::egui::{
    self, Align, Align2, Button, Color32 as Color, FontId, Frame, Key, Layout, Margin, Rect,
    RichText, Ui, vec2,
};
use splits::{Axis, Splits};
use ssh::{Event, Login, Session};
use std::collections::BTreeSet;
use terminal::Terminal;
use tokio::sync::{mpsc::error::TryRecvError, oneshot};
use zeroize::Zeroizing;

use palette::{BLUE, INK, LIGHT, QUIET, RED};

fn primary(text: &str) -> ActionButton<'_> {
    ActionButton {
        text,
        fill: palette::PRIMARY,
        height: 32.,
    }
}

fn danger(text: &str) -> ActionButton<'_> {
    ActionButton {
        text,
        fill: RED,
        height: 32.,
    }
}

struct ActionButton<'a> {
    text: &'a str,
    fill: Color,
    height: f32,
}

impl egui::Widget for ActionButton<'_> {
    fn ui(self, ui: &mut Ui) -> egui::Response {
        ui.scope(|ui| {
            let widgets = &mut ui.visuals_mut().widgets;
            for (state, shade) in [
                (&mut widgets.inactive, 0.),
                (&mut widgets.hovered, 0.12),
                (&mut widgets.active, 0.24),
            ] {
                let color = self.fill.lerp_to_gamma(Color::BLACK, shade);
                state.weak_bg_fill = color;
                state.bg_stroke = (1., color).into();
            }
            ui.add(
                Button::new(RichText::new(self.text).size(14.).color(Color::WHITE))
                    .corner_radius(4)
                    .min_size(vec2(92., self.height)),
            )
        })
        .inner
        .on_hover_cursor(egui::CursorIcon::PointingHand)
    }
}

fn dialog_actions(
    ui: &mut Ui,
    cancel: &str,
    submit: ActionButton<'_>,
    enabled: bool,
) -> (bool, bool) {
    ui.add_space(4.);
    ui.separator();
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.set_height(32.);
        let ok = ui.add_enabled(enabled, submit).clicked();
        let cancel = ui
            .add(Button::new(cancel).min_size(vec2(76., 32.)))
            .clicked();
        (cancel, ok)
    })
    .inner
}

fn dialog_frame() -> Frame {
    Frame::NONE
        .fill(Color::WHITE)
        .inner_margin(20)
        .stroke((1., palette::BORDER))
        .shadow(palette::shadow())
        .corner_radius(6)
}

fn dialog(id: &str) -> egui::Modal {
    egui::Modal::new(egui::Id::unique(id))
        .backdrop_color(Color::from_rgba_unmultiplied(11, 26, 40, 87))
        .frame(dialog_frame())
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
    Commands,
    Tool(Tool),
    Fill(usize),
    Find,
    Zoom(i16),
    Settings,
    Monitor,
    Select(u64),
    Duplicate(u64),
    Split(Axis, Option<u64>),
    Maximize(u64),
    Detach(u64),
    NextPane,
    Retry(u64),
    Close(Close),
    Move(u64, u64),
    Batch,
}

#[derive(Default)]
struct Batch {
    open: bool,
    command: String,
    selected: BTreeSet<u64>,
    issue: String,
}

impl Batch {
    fn show(
        &mut self,
        ctx: &egui::Context,
        store: &Store,
    ) -> Option<(Vec<storage::Profile>, String)> {
        let mut result = None;
        let modal = dialog("batch-command").show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 76.).clamp(360., 620.));
            ui.heading("批量执行命令");
            ui.label("选择已保存的连接，命令会在每台服务器的独立标签中执行。");
            ui.colored_label(
                QUIET,
                "当前版本按 POSIX Shell 发送命令，并在输出末尾追加退出码标记。",
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.command)
                    .font(egui::TextStyle::Monospace)
                    .background_color(palette::SURFACE)
                    .hint_text("例如：uname -a")
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(8.);
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 255.).clamp(72., 260.))
                .show(ui, |ui| {
                    for profile in &store.catalog.profiles {
                        let mut checked = self.selected.contains(&profile.id);
                        if ui
                            .checkbox(
                                &mut checked,
                                format!("{}    {}", profile.name, profile.label()),
                            )
                            .changed()
                        {
                            if checked {
                                self.selected.insert(profile.id);
                            } else {
                                self.selected.remove(&profile.id);
                            }
                        }
                    }
                    if store.catalog.profiles.is_empty() {
                        ui.colored_label(QUIET, "暂无已保存连接");
                    }
                });
            if !self.issue.is_empty() {
                ui.colored_label(RED, &self.issue);
            }
            dialog_actions(
                ui,
                "取消",
                primary("开始执行"),
                !self.command.trim().is_empty(),
            )
        });
        if modal.should_close() || modal.inner.0 {
            self.open = false;
            self.issue.clear();
        } else if modal.inner.1 {
            let command = self.command.trim().to_owned();
            let valid = command.len() <= 65_536
                && !command
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'));
            if !valid {
                self.issue = "命令只能是一行普通文本，长度不能超过 64 KiB".into();
            } else {
                let profiles = store
                    .catalog
                    .profiles
                    .iter()
                    .filter(|p| self.selected.contains(&p.id))
                    .cloned()
                    .collect::<Vec<_>>();
                if profiles.is_empty() {
                    self.issue = "至少选择一个连接".into();
                } else {
                    result = Some((profiles, command));
                    self.open = false;
                    self.issue.clear();
                }
            }
        }
        result
    }
}

struct App {
    tabs: Vec<Tab>,
    splits: Splits,
    active: u64,
    serial: u64,
    scroll: bool,
    manager: Manager,
    home: Docks,
    store: Store,
    commands: commands::Library,
    prefs: Option<preferences::Preferences>,
    issue: String,
    closing: Option<Close>,
    exiting: bool,
    size: ssh::Size,
    rt: tokio::runtime::Runtime,
    batch: Batch,
}
impl App {
    fn new(store: Store) -> anyhow::Result<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("rustssh")
            .enable_all()
            .build()?;
        Ok(Self {
            tabs: vec![],
            splits: Splits::default(),
            active: 0,
            serial: 0,
            scroll: false,
            manager: Manager::default(),
            home: Docks::default(),
            store,
            commands: Default::default(),
            prefs: None,
            issue: String::new(),
            closing: None,
            exiting: false,
            size: (100, 30),
            rt,
            batch: Batch::default(),
        })
    }
    fn index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }
    fn current(&self) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == self.active)
    }
    fn start(&mut self, ctx: &egui::Context, req: Request) {
        self.serial += 1;
        self.active = self.serial;
        self.splits.maximized = None;
        let mut t = Tab::start(self.active, req, self.size, self.rt.handle(), ctx);
        t.docks = self.home;
        t.terminal.configure(&self.store.settings.terminal);
        self.tabs.push(t);
        self.scroll = true;
        ctx.request_repaint();
    }
    fn start_batch(
        &mut self,
        ctx: &egui::Context,
        profiles: Vec<storage::Profile>,
        command: String,
    ) {
        let command = format!("{}; printf '\\n[RustSSH exit=%s]\\n' \"$?\"\\r", command);
        for profile in profiles {
            self.start(
                ctx,
                Request {
                    profile,
                    secret: Default::default(),
                },
            );
            if let Some(tab) = self.tabs.last_mut() {
                tab.startup_command = Some(command.clone());
            }
        }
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
                let neighbor = self.splits.next(self.active);
                self.splits.retain(|id| !what.includes(id));
                self.tabs.retain(|t| !what.includes(t.id));
                if self.current().is_none() {
                    self.active = neighbor
                        .filter(|id| self.index(*id).is_some())
                        .unwrap_or_else(|| {
                            self.tabs.get(old).or(self.tabs.last()).map_or(0, |t| t.id)
                        });
                    self.scroll = true;
                }
            }
        }
    }
    fn save_preferences(&mut self, prefs: preferences::Preferences) {
        let mut settings = self.store.settings.clone();
        let reconfigure =
            settings.terminal.theme != prefs.theme || settings.terminal.history != prefs.history;
        settings.terminal = prefs;
        match self.store.save_settings(settings) {
            Ok(()) => {
                if reconfigure {
                    for t in &mut self.tabs {
                        t.terminal.configure(&self.store.settings.terminal);
                    }
                }
                self.prefs = None;
                self.issue.clear();
            }
            Err(e) => {
                self.issue = format!("无法保存终端设置 · {e}");
                self.prefs = Some(self.store.settings.terminal.clone());
            }
        }
    }
    fn perform(&mut self, ctx: &egui::Context, a: Action) {
        match a {
            Action::New => self.manager.new_profile(),
            Action::Commands | Action::Files | Action::Monitor | Action::Tool(_) => {
                let mut docks = self.docks();
                match a {
                    Action::Monitor => docks.monitor = !docks.monitor,
                    Action::Files => docks.toggle(Tool::Files),
                    Action::Commands => docks.toggle(Tool::Commands),
                    Action::Tool(tool) => docks.tool = tool,
                    _ => unreachable!(),
                }
                if let Some(i) = self.index(self.active) {
                    self.tabs[i].docks = docks;
                    self.tabs[i].sync_panels(true);
                } else {
                    self.home = docks;
                }
            }
            Action::Fill(index) => {
                if !self.blocked()
                    && let Some(i) = self.index(self.active)
                    && self.tabs[i].live
                    && let Some(c) = self.store.commands.get(index)
                    && c.validate().is_ok()
                {
                    let t = &mut self.tabs[i];
                    let bytes = t.terminal.insert(&c.text);
                    t.send(bytes);
                    ctx.memory_mut(|m| {
                        if let Some(id) = m.focused() {
                            m.surrender_focus(id)
                        }
                    });
                }
            }
            Action::Settings => {
                self.prefs = Some(self.store.settings.terminal.clone());
            }
            Action::Find => {
                if let Some(i) = self.index(self.active) {
                    self.tabs[i].terminal.open_search();
                }
            }
            Action::Zoom(delta) => {
                let mut prefs = self.store.settings.terminal.clone();
                prefs.size = if delta == 0 {
                    16
                } else {
                    prefs.size.saturating_add_signed(delta)
                };
                prefs.normalize();
                if prefs != self.store.settings.terminal {
                    self.save_preferences(prefs);
                }
            }
            Action::Manager => self.manager.visible = true,
            Action::Batch => {
                self.batch.open = true;
                self.manager.visible = false;
            }
            Action::Select(id) => self.focus(ctx, id),
            Action::Split(axis, existing) => {
                let source = self.active;
                if self.current().is_none() {
                    return;
                }
                if let Some(id) = existing {
                    if id == source || self.index(id).is_none() || self.splits.grouped(id) {
                        return;
                    }
                    self.focus(ctx, id);
                } else {
                    self.perform(ctx, Action::Duplicate(source));
                }
                self.splits.join(source, self.active, axis);
            }
            Action::Maximize(id) => {
                if self.splits.grouped(id) {
                    let restore = self.splits.maximized == Some(id);
                    self.focus(ctx, id);
                    self.splits.maximized = (!restore).then_some(id);
                }
            }
            Action::NextPane => {
                if let Some(next) = self.splits.next(self.active) {
                    self.focus(ctx, next);
                }
            }
            Action::Detach(id) => {
                self.splits.retain(|p| p != id);
                self.focus(ctx, id);
            }
            Action::Move(id, target) => {
                if let (Some(from), Some(to)) = (self.index(id), self.index(target)) {
                    let tab = self.tabs.remove(from);
                    self.tabs.insert(to, tab);
                    self.focus(ctx, id);
                }
            }
            Action::Retry(id) => {
                if let Some(i) = self.index(id) {
                    self.tabs[i].reconnect(ctx, self.rt.handle(), &self.store, false);
                    self.focus(ctx, id);
                }
            }
            Action::Duplicate(id) => {
                let Some(i) = self.index(id) else { return };
                let t = &self.tabs[i];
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
                        (Key::E, true) => return Some(Action::Split(Axis::Columns, None)),
                        (Key::O, true) => return Some(Action::Split(Axis::Rows, None)),
                        (Key::M, true) => return Some(Action::Maximize(self.active)),
                        (Key::J, true) => return Some(Action::NextPane),
                        (Key::U, true) => return Some(Action::Detach(self.active)),
                        (Key::F, true) => return Some(Action::Find),
                        (Key::Plus | Key::Equals, _) => return Some(Action::Zoom(1)),
                        (Key::Minus, _) => return Some(Action::Zoom(-1)),
                        (Key::Num0, false) => return Some(Action::Zoom(0)),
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
        self.manager.active()
            || self.commands.pending()
            || self.prefs.is_some()
            || self.closing.is_some()
            || self.batch.open
            || self.current().is_some_and(Tab::pending)
    }
    fn dialogs(&mut self, ctx: &egui::Context) {
        if self.batch.open {
            if let Some((profiles, command)) = self.batch.show(ctx, &self.store) {
                self.start_batch(ctx, profiles, command);
            }
        } else if let Some(c) = self.closing {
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
                dialog_actions(ui, "取消", danger("确认断开"), true)
            });
            if m.inner.0 || m.should_close() {
                self.closing = None;
            } else if m.inner.1 {
                self.closing = None;
                self.close(ctx, c);
            }
        } else if self.commands.pending() {
            self.commands.dialog(ctx, &mut self.store);
        } else if let Some(settings) = &mut self.prefs {
            if let Some(save) =
                settings.show(ctx, self.store.settings.terminal.history, &self.issue)
            {
                let prefs = self.prefs.take().unwrap();
                self.issue.clear();
                if save {
                    self.save_preferences(prefs);
                }
            }
        } else if self.manager.active() {
            if let Some(req) = self.manager.show(ctx, &mut self.store) {
                self.start(ctx, req);
            }
        } else if let Some(i) = self.index(self.active) {
            self.tabs[i].dialogs(ctx, &self.store);
        }
    }
    fn screen(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let rect = ui.available_rect_before_wrap();
        let font = self.store.settings.terminal.font_id(&ctx);
        let cell = ui.fonts_mut(|f| {
            vec2(
                f.glyph_width(&font, 'M').ceil(),
                f.row_height(&font).ceil() + 2.,
            )
        });
        self.size = panes::dimensions(rect, cell);
        if self.current().is_some() {
            self.draw_panes(ui, rect, cell, font);
            return;
        }
        self.splits.visible.clear();
        self.welcome(ui, rect);
    }
    fn editing(ctx: &egui::Context, id: u64) -> bool {
        Self::text_fields(id)
            .iter()
            .any(|id| ctx.memory(|m| m.has_focus(*id)))
    }
    fn text_fields(id: u64) -> [egui::Id; 3] {
        [
            egui::Id::unique(("remote-path", id)),
            commands::search_id(),
            terminal::search_id(id),
        ]
    }
    fn poll_sessions(&mut self, ctx: &egui::Context) {
        for t in &mut self.tabs {
            let active = t.id == self.active;
            let visible = active || self.splits.visible.iter().any(|(id, _)| *id == t.id);
            t.poll(ctx, &mut self.store, active, visible);
            if t.waiting() {
                t.reconnect_if_due(
                    ctx,
                    self.rt.handle(),
                    &self.store,
                    std::time::Instant::now(),
                    visible,
                );
            }
        }
    }
    fn frame(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        ui.spacing_mut().item_spacing.y = 0.;
        if ctx.current_pass_index() == 0 && !egui::Popup::is_any_open(&ctx) {
            self.focus_at_pointer(ui);
            // egui dismisses focused text fields on Escape before frame dispatch.
            // Keep that key (and focus navigation) out of the PTY.
            let editing = ctx.memory(|m| {
                Self::text_fields(self.active)
                    .iter()
                    .any(|id| m.has_focus(*id) || m.had_focus_last_frame(*id))
            });
            if !self.blocked() && !editing {
                // Consume held session shortcuts before either the UI or the PTY sees them.
                ctx.input_mut(|i| {
                    i.events.retain(|event| {
                        !matches!(event,
                            egui::Event::Key {
                                key: Key::E | Key::O | Key::M | Key::J | Key::U | Key::D | Key::W,
                                repeat: true, pressed: true, modifiers: m, ..
                            } if m.ctrl && m.shift && !m.alt
                        )
                    })
                });
                if let Some(a) = self.shortcut(&ctx) {
                    self.perform(&ctx, a);
                } else if let Some(i) = self.index(self.active) {
                    let t = &mut self.tabs[i];
                    if t.live
                        && t.docks.tool == Tool::Files
                        && let Some(s) = &mut t.session
                    {
                        s.files.file_keys(&ctx, t.id);
                    }
                    let bytes = t.terminal.input(&ctx, t.live);
                    let typed = !bytes.is_empty();
                    t.send(bytes);
                    if t.live {
                        ctx.memory_mut(|m| {
                            if let Some(id) = m.focused()
                                && (typed || id != files::list_id(t.id))
                            {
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
        self.workspace(ui);
        let bg = if self.tabs.is_empty() {
            palette::NIGHT
        } else {
            self.store.settings.terminal.theme.background()
        };
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(bg).inner_margin(10))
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
        self.poll_sessions(ctx);
    }
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.frame(ui);
    }
}

struct StartupError(String);
impl StartupError {
    fn show(&self, ui: &mut Ui) {
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(LIGHT))
            .show(ui, |ui| {
                egui::Area::new(egui::Id::unique("startup-error"))
                    .anchor(Align2::CENTER_CENTER, vec2(0., 0.))
                    .movable(false)
                    .show(ui.ctx(), |ui| {
                        dialog_frame().show(ui, |ui| {
                            ui.set_width(460.);
                            ui.horizontal(|ui| {
                                let (r, _) =
                                    ui.allocate_exact_size(vec2(24., 24.), egui::Sense::hover());
                                mark(ui.painter(), r, palette::PRIMARY, Color::WHITE);
                                ui.label(
                                    RichText::new("无法打开本地数据")
                                        .size(20.)
                                        .strong()
                                        .color(INK),
                                );
                            });
                            ui.add_space(6.);
                            egui::ScrollArea::vertical()
                                .max_height(170.)
                                .show(ui, |ui| {
                                    ui.colored_label(RED, &self.0);
                                });
                            ui.colored_label(
                                QUIET,
                                "请确认程序目录可写，并关闭正在使用同一 data 目录的其他实例。",
                            );
                            ui.separator();
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(primary("关闭")).clicked() {
                                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                                }
                            });
                        });
                    });
            });
    }
}
impl eframe::App for StartupError {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.show(ui);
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
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
    preferences::install(&mut fonts);
    ctx.set_fonts(fonts);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = vec2(8., 6.);
        s.spacing.button_padding = vec2(7., 4.);
        s.spacing.interact_size.y = 24.;
        palette::apply(s);
    });
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RustSSH")
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../assets/rustssh.png"))
                    .expect("valid bundled RustSSH icon"),
            )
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
