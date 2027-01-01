use super::*;
use egui::{Sense, UiBuilder, Vec2};

pub fn dimensions(rect: Rect, cell: Vec2) -> ssh::Size {
    (
        (rect.width() / cell.x).clamp(10., 800.) as u32,
        (rect.height() / cell.y).clamp(3., 400.) as u32,
    )
}

impl App {
    pub(super) fn focus(&mut self, ctx: &egui::Context, id: u64) {
        if id == self.active || self.index(id).is_none() {
            return;
        }
        ctx.memory_mut(|m| {
            for field in Self::text_fields(self.active) {
                m.surrender_focus(field);
            }
        });
        self.active = id;
        self.splits.maximized = None;
        self.scroll = true;
        ctx.request_repaint();
    }

    // Route input and file drops using the rectangles the user actually saw.
    pub(super) fn focus_at_pointer(&mut self, ui: &Ui) {
        if self.splits.visible.len() < 2 || self.blocked() {
            return;
        }
        let ctx = ui.ctx();
        let pressed = ctx.input(|i| i.pointer.any_pressed() || !i.raw.dropped_files.is_empty());
        if pressed
            && let Some(&(id, _)) = self
                .splits
                .visible
                .iter()
                .find(|(_, rect)| ui.rect_contains_pointer(*rect))
        {
            self.focus(ctx, id);
        }
    }

    pub(super) fn split_menu(&self, ui: &mut Ui, action: &mut Option<Action>) {
        ui.set_min_width(202.);
        let id = self.active;
        let mut item = |ui: &mut Ui, text: &str, key: &str, command| {
            if ui.add(Button::new(text).shortcut_text(key)).clicked() {
                *action = Some(command);
                ui.close();
            }
        };
        item(
            ui,
            "左右分屏",
            "Ctrl+Shift+E",
            Action::Split(Axis::Columns, None),
        );
        item(
            ui,
            "上下分屏",
            "Ctrl+Shift+O",
            Action::Split(Axis::Rows, None),
        );
        if self.splits.grouped(id) {
            ui.separator();
            item(
                ui,
                if self.splits.maximized == Some(id) {
                    "还原布局"
                } else {
                    "最大化当前分屏"
                },
                "Ctrl+Shift+M",
                Action::Maximize(id),
            );
            item(ui, "下一个分屏", "Ctrl+Shift+J", Action::NextPane);
            item(ui, "移出分屏", "Ctrl+Shift+U", Action::Detach(id));
        }
        let available = |t: &&Tab| t.id != id && !self.splits.grouped(t.id);
        if self.tabs.iter().any(|t| available(&t)) {
            ui.separator();
            for (label, axis) in [
                ("添加已有标签到右侧", Axis::Columns),
                ("添加已有标签到下方", Axis::Rows),
            ] {
                ui.menu_button(label, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(260.)
                        .show(ui, |ui| {
                            for t in self.tabs.iter().filter(available) {
                                if ui
                                    .button(format!("#{}  {}", t.id, t.profile.name))
                                    .on_hover_text(t.profile.label())
                                    .clicked()
                                {
                                    *action = Some(Action::Split(axis, Some(t.id)));
                                    ui.close();
                                }
                            }
                        });
                });
            }
        }
    }

    pub(super) fn draw_panes(&mut self, ui: &mut Ui, rect: Rect, cell: Vec2, font: FontId) {
        let theme = self.store.settings.terminal.theme;
        let grouped = self.splits.layout(ui, self.active, rect, theme.light());
        let maximized = self.splits.maximized == Some(self.active);
        let compact = grouped && self.splits.visible.len() == 1 && !maximized;
        let ctx = ui.ctx().clone();
        let blocked = self.blocked() || egui::Popup::is_any_open(&ctx);
        let mut action = None;
        for &(id, bounds) in &self.splits.visible {
            let Some(i) = self.index(id) else { continue };
            let t = &mut self.tabs[i];
            let focused = id == self.active;
            let mut pane = ui.new_child(UiBuilder::new().id_salt(("pane", id)).max_rect(bounds));
            pane.set_clip_rect(bounds.intersect(ui.clip_rect()));
            let mut body = bounds;
            if grouped {
                let bar = Rect::from_min_size(bounds.min, vec2(bounds.width(), 26.));
                if let Some(a) = header(&mut pane, bar, t, focused, maximized, compact, theme) {
                    action = Some(a);
                }
                body.min.y += 30.;
                body = body.shrink2(vec2(5., 0.));
            }
            let size = dimensions(body, cell);
            if t.terminal.size != size {
                t.terminal.resize(size);
                if let Some(s) = &t.session {
                    let _ = s.size.send(size);
                }
                ctx.request_repaint();
            }
            if t.live || t.session.is_none() {
                t.terminal.draw(
                    &mut pane,
                    body,
                    cell,
                    font.clone(),
                    t.live && focused && !blocked && !Self::editing(&ctx, id),
                    t.live && focused,
                );
                if !t.live
                    && let Some(a) = reconnect_buttons(&mut pane, body, t)
                {
                    action = Some(a);
                }
            } else {
                let painter = pane.painter_at(body);
                let (surface, tint, detail) = if theme.light() {
                    (palette::TINT, BLUE, QUIET)
                } else {
                    (theme.selection().0, theme.ansi(12), theme.ansi(8))
                };
                if body.height() > 165. {
                    mark(
                        &painter,
                        Rect::from_center_size(body.center() - vec2(0., 46.), vec2(48., 48.)),
                        surface,
                        tint,
                    );
                }
                painter.text(
                    body.center(),
                    Align2::CENTER_CENTER,
                    t.status,
                    FontId::proportional(18.),
                    theme.foreground(),
                );
                painter.text(
                    body.center() + vec2(0., 25.),
                    Align2::CENTER_CENTER,
                    t.profile.label(),
                    FontId::proportional(13.),
                    detail,
                );
            }
        }
        if let Some(a) = action {
            self.perform(&ctx, a);
        }
    }
}

fn header(
    ui: &mut Ui,
    rect: Rect,
    t: &Tab,
    focused: bool,
    maximized: bool,
    compact: bool,
    theme: preferences::Theme,
) -> Option<Action> {
    let p = ui.painter_at(rect);
    let (bg, fg) = match (theme.light(), focused) {
        (true, true) => (palette::TINT, BLUE),
        (true, false) => (palette::STRIP, QUIET),
        (false, true) => (theme.selection().0, Color::WHITE),
        (false, false) => (
            theme.background().lerp_to_gamma(Color::WHITE, 0.10),
            theme.foreground(),
        ),
    };
    p.rect_filled(rect, 3., bg);
    if focused {
        let line = if theme.light() {
            palette::ACCENT
        } else {
            theme.ansi(12)
        };
        p.hline(rect.x_range().shrink(2.), rect.bottom() - 1., (2., line));
    }
    p.circle_filled(rect.left_center() + vec2(12., 0.), 4., t.dot());
    let mut title = rect;
    title.max.x -= 64.;
    let label = if compact {
        "空间不足，暂时单屏"
    } else if t.pending() {
        "待确认"
    } else {
        t.profile.name.as_str()
    };
    p.with_clip_rect(title).text(
        rect.left_center() + vec2(23., 0.),
        Align2::LEFT_CENTER,
        format!("#{}   {}    {}", t.id, label, t.profile.label()),
        FontId::proportional(13.),
        fg,
    );
    let response = ui
        .interact(title, ui.scope_id().with("title"), Sense::click())
        .on_hover_text(format!(
            "{}   {}\n双击最大化或还原",
            t.profile.label(),
            t.status
        ));
    if response.double_clicked() {
        return Some(Action::Maximize(t.id));
    }
    let button = |offset: f32, name: &str, hint: &str| {
        let area = Rect::from_center_size(rect.right_center() - vec2(offset, 0.), vec2(28., 24.));
        let r = ui
            .interact(area, ui.scope_id().with(name), Sense::click())
            .on_hover_text(hint);
        if r.hovered() {
            let tint = if name == "close" {
                RED
            } else if theme.light() {
                palette::PRESSED
            } else {
                Color::from_white_alpha(36)
            };
            p.rect_filled(area, 3., tint);
        }
        if name == "close" {
            p.text(
                area.center(),
                Align2::CENTER_CENTER,
                "×",
                FontId::proportional(18.),
                if r.hovered() { Color::WHITE } else { fg },
            );
        } else {
            let icon = Rect::from_center_size(area.center(), vec2(11., 9.));
            let stroke = (1., fg);
            if maximized {
                p.rect_stroke(
                    icon.translate(vec2(2., -2.)),
                    1.,
                    stroke,
                    egui::StrokeKind::Inside,
                );
                p.rect_filled(icon, 1., bg);
            }
            p.rect_stroke(icon, 1., stroke, egui::StrokeKind::Inside);
        }
        r.clicked()
    };
    if button(
        46.,
        "maximize",
        if maximized {
            "还原布局"
        } else {
            "最大化当前分屏"
        },
    ) {
        Some(Action::Maximize(t.id))
    } else if button(16., "close", "关闭此标签和会话") {
        Some(Action::Close(Close::One(t.id)))
    } else {
        None
    }
}

fn reconnect_buttons(ui: &mut Ui, body: Rect, t: &Tab) -> Option<Action> {
    let center = body.center_bottom() - vec2(0., 23.);
    if let Some(countdown) = t.countdown() {
        let narrow = body.width() < 320.;
        let (label, cancel, w, c) = if narrow {
            (countdown, "取消", 112., 48.)
        } else {
            (format!("{countdown} · 立即重连"), "取消重连", 218., 82.)
        };
        if ui
            .put(
                Rect::from_center_size(center - vec2(c / 2. + 2., 0.), vec2(w, 32.)),
                primary(&label),
            )
            .on_hover_text("立即重连")
            .clicked()
        {
            return Some(Action::Retry(t.id));
        }
        if ui
            .put(
                Rect::from_center_size(center + vec2(w / 2. + 2., 0.), vec2(c, 32.)),
                Button::new(cancel),
            )
            .clicked()
        {
            return Some(Action::Close(Close::Disconnect(t.id)));
        }
    } else if ui
        .put(
            Rect::from_center_size(center, vec2(body.width().min(220.), 34.)),
            primary(if body.width() < 220. {
                "重新连接"
            } else {
                "会话已结束    ·    重新连接"
            }),
        )
        .clicked()
    {
        return Some(Action::Retry(t.id));
    }
    None
}
