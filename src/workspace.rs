use crate::palette::{
    ACCENT, BORDER, HOVER, MUTED, NIGHT_HOVER, NIGHT_LINE, NIGHT_QUIET, NIGHT_TEXT, SKY, SURFACE,
};
use crate::widgets::{self, Icon, divider, tool};
use crate::*;
use egui::{Sense, StrokeKind};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum Tool {
    #[default]
    Files,
    Tasks,
    Commands,
    Hidden,
}

/// The home page and each tab keep their own layout even without an SSH session.
#[derive(Clone, Copy)]
pub(crate) struct Docks {
    pub monitor: bool,
    pub tool: Tool,
}

impl Default for Docks {
    fn default() -> Self {
        Self {
            monitor: true,
            tool: Tool::Files,
        }
    }
}

impl Docks {
    pub fn toggle(&mut self, tool: Tool) {
        self.tool = if self.tool == tool {
            Tool::Hidden
        } else {
            tool
        };
    }
}

pub(super) fn bottom_panel(ui: &Ui) -> egui::Panel {
    let height = ui.available_height();
    let max = (height - 188.).max(142.);
    egui::Panel::bottom("tools")
        .resizable(true)
        .default_size((height * 0.36).clamp(152., 270.))
        .size_range(142.0..=max)
        .frame(Frame::NONE.fill(Color::WHITE))
}

impl App {
    pub(super) fn docks(&self) -> Docks {
        self.current().map_or(self.home, |t| t.docks)
    }

    pub(super) fn workspace(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if let Some(a) = self.toolbar(ui) {
            self.perform(&ctx, a);
        }
        self.status(ui);
        let wide = ui.available_width() >= 940.;
        if wide {
            self.sidebar(ui);
        }
        let cmd = self.tab_strip(ui);
        self.scroll = false;
        if let Some(a) = cmd {
            self.perform(&ctx, a);
        }
        let allow = !self.blocked() && !egui::Popup::is_any_open(&ctx);
        for t in &mut self.tabs {
            let active = t.id == self.active;
            if t.live
                && let Some(s) = &mut t.session
                && s.files.prepare(&ctx, t.id, active && allow)
            {
                t.docks.tool = Tool::Files;
            }
            t.sync_panels(active);
        }
        if self.docks().tool != Tool::Hidden {
            bottom_panel(ui).show(ui, |ui| self.bottom(ui));
        }
        if !wide {
            self.sidebar(ui);
        }
        if let Some(i) = self.index(self.active) {
            self.tabs[i].terminal.search_bar(ui, self.active, allow);
        }
    }

    fn toolbar(&self, ui: &mut Ui) -> Option<Action> {
        let docks = self.docks();
        let mut action = None;
        egui::Panel::top("toolbar")
            .frame(
                Frame::NONE
                    .fill(SURFACE)
                    .inner_margin(Margin::symmetric(10, 6)),
            )
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 4.;
                ui.horizontal(|ui| {
                    let width = ui.available_width();
                    let compact = width < 805.;
                    let (logo, _) = ui.allocate_exact_size(vec2(26., 26.), Sense::hover());
                    mark(ui.painter(), logo, palette::PRIMARY, Color::WHITE);
                    ui.label(RichText::new("RustSSH").size(18.).strong().color(INK));
                    ui.add_space(4.);
                    divider(ui);
                    for (icon, label, tip, cmd) in [
                        (
                            Icon::Server,
                            "连接管理器",
                            "连接管理器  Ctrl+T",
                            Action::Manager,
                        ),
                        (Icon::Plus, "新建连接", "新建 SSH 连接  Ctrl+N", Action::New),
                        (Icon::Batch, "批量命令", "批量执行命令", Action::Batch),
                    ] {
                        if tool(ui, icon, label, false, tip).clicked() {
                            action = Some(cmd);
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if tool(
                            ui,
                            Icon::Settings,
                            if compact { "" } else { "设置" },
                            false,
                            "终端设置",
                        )
                        .clicked()
                        {
                            action = Some(Action::Settings);
                        }
                        divider(ui);
                        for (icon, label, selected, cmd) in [
                            (
                                Icon::Terminal,
                                "常用命令",
                                docks.tool == Tool::Commands,
                                Action::Commands,
                            ),
                            (
                                Icon::Folder,
                                "远程文件",
                                docks.tool == Tool::Files,
                                Action::Files,
                            ),
                            (Icon::Monitor, "系统监控", docks.monitor, Action::Monitor),
                        ] {
                            if tool(ui, icon, if compact { "" } else { label }, selected, label)
                                .clicked()
                            {
                                action = Some(cmd);
                            }
                        }
                    });
                });
            });
        action
    }

    fn status(&self, ui: &mut Ui) {
        let current = self.current();
        egui::Panel::bottom("status")
            .frame(
                Frame::NONE
                    .fill(LIGHT)
                    .inner_margin(Margin::symmetric(12, 2)),
            )
            .show(ui, |ui| {
                ui.spacing_mut().interact_size.y = 20.;
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(9., 12.), Sense::hover());
                    ui.painter()
                        .circle_filled(r.center(), 3.6, current.map_or(MUTED, Tab::dot));
                    let label = |s: &str| RichText::new(s).color(QUIET).size(12.);
                    ui.label(label(current.map_or("未连接", |t| t.status)).color(INK));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(label(concat!("v", env!("CARGO_PKG_VERSION"))));
                        divider(ui);
                        if let Some(t) = current {
                            let (cols, rows) = t.terminal.size;
                            ui.label(label(&format!("{cols} × {rows}")));
                            divider(ui);
                        }
                        ui.label(label("UTF-8"));
                        ui.label(label("SSH2"));
                        divider(ui);
                        let count = self.tabs.iter().filter(|t| t.live).count();
                        ui.label(label(&format!("{count} 个会话")));
                        if let Some(t) = current {
                            let name = t.profile.label();
                            ui.add(egui::Label::new(label(&name)).truncate())
                                .on_hover_text(name);
                        }
                    });
                });
            });
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        if !self.docks().monitor {
            return;
        }
        let tab = self.index(self.active).map(|i| &mut self.tabs[i]);
        let (host, status, panel) = match tab {
            Some(t) => (
                t.profile.host.as_str(),
                t.status,
                t.session
                    .as_mut()
                    .filter(|_| t.live)
                    .map(|s| &mut s.monitor),
            ),
            None => ("", "未连接", None),
        };
        if monitor::show(ui, host, status, panel) {
            self.perform(ui.ctx(), Action::Monitor);
        }
    }

    fn bottom(&mut self, ui: &mut Ui) {
        // An empty queue must not collapse the shared resizable panel.
        ui.set_min_height(ui.available_height());
        let selected = self.docks().tool;
        let mut action = None;
        let id = self.active;
        let session = self
            .index(id)
            .filter(|&i| self.tabs[i].live)
            .and_then(|i| self.tabs[i].session.as_mut());
        let live = session.is_some();
        let mut files = session.map(|s| &mut s.files);
        ui.spacing_mut().item_spacing = vec2(0., 0.);
        ui.horizontal(|ui| {
            let count = files.as_ref().map_or(0, |f| f.running());
            let tasks = if count > 0 {
                format!("传输任务 ({count})")
            } else {
                "传输任务".to_owned()
            };
            for (icon, text, page) in [
                (Icon::Folder, "远程文件", Tool::Files),
                (Icon::Transfer, tasks.as_str(), Tool::Tasks),
                (Icon::Terminal, "常用命令", Tool::Commands),
            ] {
                if widgets::tab(ui, icon, text, selected == page).clicked() {
                    action = Some(Action::Tool(page));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(5.);
                if tool(ui, Icon::Down, "", false, "收起底部面板").clicked() {
                    action = Some(Action::Tool(Tool::Hidden));
                }
                ui.add_space(7.);
                if selected != Tool::Commands {
                    if let Some(f) = files.as_deref_mut() {
                        f.status(ui, selected == Tool::Tasks);
                    } else {
                        ui.label(RichText::new("SFTP   ·   未连接").color(QUIET).size(12.));
                    }
                }
            });
        });
        widgets::rule(ui);
        ui.spacing_mut().item_spacing = vec2(5., 3.);
        match (selected, files) {
            (Tool::Commands, _) => {
                if let Some(a) = self.commands.show(ui, &mut self.store, live) {
                    action = Some(a);
                }
            }
            (Tool::Files, files) => files::browser(ui, id, files),
            (Tool::Tasks, Some(f)) => f.queue(ui),
            (Tool::Tasks, None) => files::empty_queue(ui),
            (Tool::Hidden, _) => {}
        }
        if let Some(a) = action {
            self.perform(ui.ctx(), a);
        }
    }
}

impl App {
    fn tab_strip(&self, ui: &mut Ui) -> Option<Action> {
        let mut action = None;
        egui::Panel::top("tabs")
            .frame(Frame::NONE.fill(palette::STRIP))
            .show_separator_line(false)
            .exact_size(34.)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(0., 0.);
                let w = ui.available_width();
                let wide = w >= 735.;
                let controls = if wide { 208. } else { 130. };
                ui.horizontal(|ui| {
                    ui.set_height(34.);
                    let tab_area = (w - controls).max(124.);
                    let count = self.tabs.len().max(1) as f32;
                    let overflow = count * 100. > tab_area - 34.;
                    let strip = tab_area - if overflow { 64. } else { 34. };
                    // Fit whole tabs between the fixed controls at either scroll limit.
                    let slots = count.min((strip / 100.).floor().max(1.));
                    let tab_width = (strip / slots).min(166.);
                    ui.allocate_ui_with_layout(
                        vec2(tab_area, 34.),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            egui::ScrollArea::horizontal()
                                .id_salt("session-scroll")
                                .scroll_bar_visibility(
                                    egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                                )
                                .max_width(strip)
                                .auto_shrink([true, true])
                                .show(ui, |ui| {
                                    if self.tabs.is_empty() {
                                        let (r, _) =
                                            ui.allocate_exact_size(vec2(119., 34.), Sense::hover());
                                        let p = ui.painter();
                                        active_tab(p, r);
                                        Icon::Terminal.paint(
                                            p,
                                            r.left_center() + vec2(27., 0.),
                                            17.,
                                            BLUE,
                                        );
                                        p.text(
                                            r.left_center() + vec2(45., 0.),
                                            Align2::LEFT_CENTER,
                                            "起始页",
                                            FontId::proportional(14.),
                                            INK,
                                        );
                                    }
                                    for t in &self.tabs {
                                        if let Some(a) = self.session_tab(ui, t, tab_width) {
                                            action = Some(a);
                                        }
                                    }
                                });
                            ui.add_space(3.);
                            if overflow {
                                self.all_sessions_menu(ui, &mut action);
                            }
                            if tool(ui, Icon::Plus, "", false, "打开连接管理器  Ctrl+T").clicked()
                            {
                                action = Some(Action::Manager);
                            }
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(6.);
                        let t = self.current();
                        ui.add_enabled_ui(t.is_some(), |ui| {
                            let (icon, label, cmd) = if let Some(t) = t {
                                let (label, cmd) = connection_action(t);
                                (
                                    if t.session.is_none() && !t.waiting() {
                                        Icon::Refresh
                                    } else {
                                        Icon::Power
                                    },
                                    label,
                                    cmd,
                                )
                            } else {
                                (
                                    Icon::Power,
                                    "断开连接",
                                    Action::Close(Close::Disconnect(self.active)),
                                )
                            };
                            if tool(ui, icon, "", false, label).clicked() {
                                action = Some(cmd);
                            }
                            if tool(ui, Icon::Copy, "", false, "复制会话  Ctrl+Shift+D").clicked()
                            {
                                action = Some(Action::Duplicate(self.active));
                            }
                            let split = tool(
                                ui,
                                Icon::Split,
                                if wide { "分屏" } else { "" },
                                false,
                                "分屏",
                            );
                            egui::Popup::menu(&split).show(|ui| self.split_menu(ui, &mut action));
                            divider(ui);
                            if tool(
                                ui,
                                Icon::Search,
                                if wide { "查找" } else { "" },
                                false,
                                "查找终端输出  Ctrl+Shift+F",
                            )
                            .clicked()
                            {
                                action = Some(Action::Find);
                            }
                        });
                    });
                });
            });
        action
    }

    fn all_sessions_menu(&self, ui: &mut Ui, action: &mut Option<Action>) {
        let button = tool(ui, Icon::Down, "", false, "查看全部会话");
        egui::Popup::menu(&button).show(|ui| {
            ui.set_width(280.);
            egui::ScrollArea::vertical()
                .max_height(300.)
                .show(ui, |ui| {
                    for tab in &self.tabs {
                        let title =
                            format!("#{}   {}   ·   {}", tab.id, tab.profile.name, tab.status);
                        if ui
                            .add(Button::selectable(tab.id == self.active, title).truncate())
                            .on_hover_text(tab.profile.label())
                            .clicked()
                        {
                            *action = Some(Action::Select(tab.id));
                            ui.close();
                        }
                    }
                });
        });
    }

    fn session_tab(&self, ui: &mut Ui, t: &Tab, width: f32) -> Option<Action> {
        let tid = t.id;
        let active = tid == self.active;
        let mut action = None;
        let (rect, _) = ui.allocate_exact_size(vec2(width, 34.), Sense::hover());
        let mut body = rect;
        body.max.x -= 26.;
        let resp = ui
            .interact(
                body,
                egui::Id::unique(("tab", tid)),
                Sense::click_and_drag(),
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
        let p = ui.painter_at(rect);
        if active {
            active_tab(&p, rect);
        } else if resp.hovered() {
            p.rect_filled(rect, 0., HOVER);
        }
        p.vline(rect.right() - 0.5, rect.y_range(), (1., BORDER));
        if over {
            p.vline(rect.left() + 1., rect.y_range(), (3., BLUE));
        }
        p.circle_filled(rect.left_center() + vec2(13., 0.), 4., t.dot());
        let mut text_rect = body;
        text_rect.min.x += 24.;
        text_rect.max.x -= 2.;
        widgets::text_cell(
            ui,
            text_rect,
            if t.pending() {
                format!("待确认 · {}", t.profile.name)
            } else if self.splits.grouped(tid) {
                format!("分屏 · {}", t.profile.name)
            } else {
                t.profile.name.clone()
            },
            14.,
            if active { INK } else { QUIET },
        );
        let close = ui.interact(
            Rect::from_min_max(body.right_top(), rect.right_bottom()),
            egui::Id::unique(("close", tid)),
            Sense::click(),
        );
        if close.hovered() {
            p.rect_filled(close.rect.shrink2(vec2(3., 7.)), 3., palette::DANGER_TINT);
        }
        p.text(
            close.rect.center(),
            Align2::CENTER_CENTER,
            "×",
            FontId::proportional(18.),
            if close.hovered() { RED } else { QUIET },
        );
        if close.clicked() || close.middle_clicked() {
            action = Some(Action::Close(Close::One(tid)));
        }
        resp.context_menu(|ui| {
            if active {
                ui.menu_button("分屏", |ui| self.split_menu(ui, &mut action));
            } else if !self.splits.grouped(tid) {
                for (label, axis) in [
                    ("加入当前会话右侧", Axis::Columns),
                    ("加入当前会话下方", Axis::Rows),
                ] {
                    if ui.button(label).clicked() {
                        action = Some(Action::Split(axis, Some(tid)));
                        ui.close();
                    }
                }
            }
            for (label, cmd) in [
                ("复制会话", Action::Duplicate(tid)),
                connection_action(t),
                ("关闭标签", Action::Close(Close::One(tid))),
                ("关闭其他标签", Action::Close(Close::Others(tid))),
            ] {
                if ui.button(label).clicked() {
                    action = Some(cmd);
                    ui.close();
                }
            }
        });
        action
    }
}

fn active_tab(p: &egui::Painter, r: Rect) {
    p.rect_filled(r, 0., Color::WHITE);
    p.hline(r.x_range(), r.top() + 1.5, (3., ACCENT));
}

fn connection_action(t: &Tab) -> (&'static str, Action) {
    if t.waiting() {
        ("取消重连", Action::Close(Close::Disconnect(t.id)))
    } else if t.session.is_some() {
        ("断开连接", Action::Close(Close::Disconnect(t.id)))
    } else {
        ("重新连接", Action::Retry(t.id))
    }
}

impl App {
    pub(super) fn welcome(&mut self, ui: &mut Ui, rect: Rect) {
        let show_saved =
            self.store.settings.show_manager && !self.store.catalog.profiles.is_empty();
        let p = ui.painter_at(rect);
        welcome_background(ui.painter(), rect.expand(10.));
        let compact = rect.height() < 208.;
        let mut center = rect.center();
        if show_saved {
            let w = rect.width().min(578.);
            let catalog = &self.store.catalog;
            let rows = if catalog.recent.is_empty() {
                catalog.profiles.len()
            } else {
                catalog.recent.len()
            };
            let h = rect.height().min(90. + rows.min(6) as f32 * 40.);
            let area = Rect::from_center_size(center, vec2(w, h));
            center = area.center_top() + vec2(0., 22.);
            let r = Rect::from_min_max(area.min + vec2(0., 51.), area.max);
            if r.height() > 32.
                && let Some(request) = self.manager.quick_list(ui, r, &self.store.catalog)
            {
                self.start(ui.ctx(), request);
                return;
            }
        } else {
            if !compact {
                illustration(&p, center - vec2(0., 48.));
            }
            p.text(
                center + vec2(0., if compact { -29. } else { 23. }),
                Align2::CENTER_CENTER,
                "连接到服务器",
                FontId::proportional(22.),
                NIGHT_TEXT,
            );
            center.y += if compact { 23. } else { 83. };
        }

        let width = 158.;
        for (side, icon, label, shortcut, action) in [
            (-1., Icon::Plus, "新建连接", "Ctrl+N", Action::New),
            (1., Icon::Server, "连接管理器", "Ctrl+T", Action::Manager),
        ] {
            let r = Rect::from_center_size(
                center + vec2(side * (width / 2. + 6.), 0.),
                vec2(width, 37.),
            );
            let resp = ui
                .interact(r, ui.scope_id().with(label), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            resp.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label)
            });
            let hover = resp.hovered() || resp.has_focus();
            let accent = side < 0.;
            let fill = match (accent, hover) {
                (true, true) => BLUE,
                (true, false) => palette::PRIMARY,
                (false, true) => NIGHT_HOVER,
                (false, false) => palette::NIGHT,
            };
            p.rect_filled(r, 5., fill);
            let edge = if hover {
                SKY
            } else if accent {
                ACCENT
            } else {
                palette::rgb(0x587992)
            };
            p.rect_stroke(r, 5., (1., edge), StrokeKind::Inside);
            icon.paint(&p, r.left_center() + vec2(20., 0.), 16., Color::WHITE);
            p.text(
                r.left_center() + vec2(34., 0.),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(14.),
                Color::WHITE,
            );
            p.text(
                r.right_center() - vec2(12., 0.),
                Align2::RIGHT_CENTER,
                shortcut,
                FontId::proportional(11.),
                if accent { Color::WHITE } else { NIGHT_QUIET },
            );
            if resp.clicked() {
                self.perform(ui.ctx(), action);
            }
        }
    }
}

// Four triangles give the start page a soft blue highlight, without a background
// image, animation or an extra texture. The terminal itself keeps a solid color.
fn welcome_background(p: &egui::Painter, r: Rect) {
    let mut mesh = egui::Mesh::default();
    for (pos, color) in [
        (r.left_top(), palette::rgb(0x1C3A51)),
        (r.right_top(), palette::rgb(0x173248)),
        (r.right_bottom(), palette::rgb(0x102334)),
        (r.left_bottom(), palette::rgb(0x12293C)),
        (r.center(), palette::rgb(0x21465F)),
    ] {
        mesh.colored_vertex(pos, color);
    }
    for i in 0..4 {
        mesh.add_triangle(i, (i + 1) % 4, 4);
    }
    p.add(mesh);
}

fn illustration(p: &egui::Painter, c: egui::Pos2) {
    let cyan = palette::MINT;
    let blue = SKY;
    let muted = palette::rgb(0x5080A3);
    let ink = palette::NIGHT;
    let at = |x, y| c + vec2(x, y);
    for x in -9_i32..=9 {
        for y in -3_i32..=3 {
            if x.abs() + y.abs() < 11 && x.abs() > 3 {
                p.circle_filled(at(x as f32 * 12., y as f32 * 12.), 1., NIGHT_LINE);
            }
        }
    }
    for (x, y) in [(-83., -13.), (84., 14.), (13., -37.)] {
        p.line_segment([at(x - 3., y), at(x + 3., y)], (1.2, muted));
        p.line_segment([at(x, y - 3.), at(x, y + 3.)], (1.2, muted));
    }
    // A pair of server bays behind a small terminal window.
    for y in [-28., -5.] {
        let rack = Rect::from_min_size(at(3., y), vec2(53., 18.));
        p.rect_filled(rack, 3., ink);
        p.rect_stroke(rack, 3., (1.6, palette::rgb(0x6B9DBE)), StrokeKind::Inside);
        p.circle_filled(at(46., y + 9.), 2., cyan);
        p.line_segment([at(26., y + 9.), at(34., y + 9.)], (1.5, muted));
    }
    let window = Rect::from_min_size(at(-53., -17.), vec2(70., 52.));
    p.rect_filled(window.expand(3.), 6., palette::NIGHT);
    p.rect_filled(window, 5., NIGHT_HOVER);
    p.rect_stroke(window, 5., (2., blue), StrokeKind::Inside);
    p.hline(window.x_range().shrink(1.), window.top() + 12., (1., muted));
    for x in [-45., -39., -33.] {
        p.circle_filled(at(x, -10.5), 1.3, blue);
    }
    p.line_segment([at(-34., 6.), at(-25., 14.)], (2.5, Color::WHITE));
    p.line_segment([at(-25., 14.), at(-34., 22.)], (2.5, Color::WHITE));
    p.line_segment([at(-20., 22.), at(-6., 22.)], (2.5, cyan));
    p.line_segment([at(22., 26.), at(46., 26.)], (1.5, muted));
    p.line_segment([at(46., 26.), at(46., 16.)], (1.5, muted));
    p.circle_filled(at(46., 26.), 3., cyan);
}
