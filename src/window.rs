//! Shared chrome for the workspace and independent document windows.
use crate::palette::{self, INK, SURFACE, rgb};
use eframe::egui::{
    self, Align, Color32, CursorIcon, Layout, PointerButton, Rect, ResizeDirection, Sense, Stroke,
    StrokeKind, Ui, ViewportCommand, vec2,
};
use std::sync::{Arc, LazyLock};

#[cfg(test)]
mod tests;

static ICON: LazyLock<Arc<egui::IconData>> = LazyLock::new(|| {
    Arc::new(
        eframe::icon_data::from_png_bytes(include_bytes!("../assets/rustssh.png"))
            .expect("valid bundled RustSSH icon"),
    )
});

pub fn viewport(title: impl Into<String>) -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title(title)
        .with_icon(ICON.clone())
        .with_decorations(false)
        .with_resizable(true)
}

pub fn mark(painter: &egui::Painter, rect: Rect) {
    let ctx = painter.ctx();
    let id = egui::Id::unique("rustssh-logo");
    let cached = ctx.data(|data| data.get_temp::<egui::TextureHandle>(id));
    let texture = cached.unwrap_or_else(|| {
        let size = [ICON.width as usize, ICON.height as usize];
        let texture = ctx.load_texture(
            "RustSSH",
            egui::ColorImage::from_rgba_unmultiplied(size, &ICON.rgba),
            egui::TextureOptions {
                mipmap_mode: Some(egui::TextureFilter::Linear),
                ..egui::TextureOptions::LINEAR
            },
        );
        ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
        texture
    });
    painter.image(
        texture.id(),
        rect,
        Rect::from_x_y_ranges(0.0..=1., 0.0..=1.),
        Color32::WHITE,
    );
}

const HEIGHT: f32 = 44.;
const BUTTON: f32 = 39.;
const INSET: f32 = 8.;
const GROUP: f32 = BUTTON * 3.;

/// The caller handles close so the main window can confirm active sessions,
/// while an editor only ends its own file task.
pub fn title_bar(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) -> bool {
    let bar = egui::Panel::top("window-title")
        .frame(egui::Frame::NONE.fill(SURFACE))
        .exact_size(HEIGHT)
        .show(ui, |ui| {
            let mut rect = ui.available_rect_before_wrap();
            rect.min.x += 10.;
            rect.max.x -= GROUP + INSET + 12.;
            let mut row = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            row.shrink_clip_rect(rect);
            row.spacing_mut().item_spacing.x = 4.;
            contents(&mut row);
        });
    let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
    if !maximized {
        resize_edges(ui);
    }
    controls(ui.ctx(), bar.response.rect, maximized)
}

pub fn brand(ui: &mut Ui) {
    let (logo, _) = ui.allocate_exact_size(vec2(30., 30.), Sense::hover());
    mark(ui.painter(), logo);
    ui.add_space(2.);
    let text = ui.label(egui::RichText::new("RustSSH").size(18.).strong().color(INK));
    let mut area = ui.max_rect();
    area.max.x = text.rect.right();
    drag(ui, area);
}

/// Register only the brand, document caption and unused toolbar space.
/// Button presses and session tab reordering must never move the window.
pub fn drag(ui: &mut Ui, rect: Rect) {
    if !rect.is_positive() {
        return;
    }
    let id = ui.next_auto_id();
    ui.skip_ahead_auto_ids(1);
    let response = ui.interact(rect, id, Sense::click_and_drag());
    if response.double_clicked() {
        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    } else if response.drag_started_by(PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Control {
    Minimize,
    Maximize,
    Restore,
    Close,
}

impl Control {
    fn label(self) -> &'static str {
        match self {
            Self::Minimize => "最小化",
            Self::Maximize => "最大化",
            Self::Restore => "还原",
            Self::Close => "关闭",
        }
    }

    fn paint(self, ui: &Ui, rect: Rect, response: &egui::Response) {
        let pressed = response.is_pointer_button_down_on();
        let hot = response.hovered() || response.has_focus();
        let t = ui.ctx().animate_bool_with_time(response.id, hot, 0.10);
        let (fill, ink) = match (self, pressed) {
            (Self::Close, true) => (palette::RED, Color32::WHITE),
            (Self::Close, false) => (rgb(0xD93345), Color32::WHITE),
            (_, true) => (palette::PRESSED, palette::BLUE),
            (_, false) => (rgb(0xD3E6FA), palette::BLUE),
        };
        let p = ui.painter();
        p.rect_filled(rect.shrink(1.), 7., fill.gamma_multiply(t));
        let idle = if ui.input(|i| i.focused) {
            rgb(0x31445A)
        } else {
            palette::MUTED
        };
        let pen = Stroke::new(1.5, idle.lerp_to_gamma(ink, t));
        let c = rect.center();
        let square = |center, size| {
            p.rect_stroke(
                Rect::from_center_size(center, vec2(size, size)),
                2.,
                pen,
                StrokeKind::Middle,
            );
        };
        match self {
            Self::Minimize => {
                p.hline(c.x - 5.5..=c.x + 5.5, c.y, pen);
            }
            Self::Maximize => square(c, 11.),
            Self::Restore => {
                let back = Rect::from_center_size(c + vec2(1.5, -1.5), vec2(9., 9.));
                p.add(egui::Shape::line(
                    vec![
                        back.left_top() + vec2(0., 1.),
                        back.left_top(),
                        back.right_top(),
                        back.right_bottom(),
                        back.right_bottom() - vec2(1., 0.),
                    ],
                    pen,
                ));
                square(c + vec2(-1.5, 1.5), 9.);
            }
            Self::Close => {
                for off in [vec2(5., 5.), vec2(5., -5.)] {
                    p.line_segment([c - off, c + off], pen);
                }
            }
        }
    }
}

fn controls(ctx: &egui::Context, bar: Rect, maximized: bool) -> bool {
    let middle = if maximized {
        Control::Restore
    } else {
        Control::Maximize
    };
    let group = Rect::from_center_size(
        bar.right_center() - vec2(INSET + GROUP / 2., 0.),
        vec2(GROUP, 30.),
    );
    // Keep window commands usable above the application's modal backdrop.
    let bounds = if maximized {
        Rect::from_min_max(egui::pos2(group.left(), bar.top()), bar.right_bottom())
    } else {
        group
    };
    egui::Area::new(egui::Id::unique(("window-controls", ctx.viewport_id())))
        .order(egui::Order::Tooltip)
        .movable(false)
        .fade_in(false)
        .fixed_pos(bounds.min)
        .constrain(false)
        .show(ctx, |ui| {
            ui.set_min_size(bounds.size());
            ui.painter().rect_filled(group, 9., rgb(0xEAF0F6));
            for (i, button) in [Control::Minimize, middle, Control::Close]
                .into_iter()
                .enumerate()
            {
                let rect = Rect::from_min_size(
                    group.min + vec2(i as f32 * BUTTON, 0.),
                    vec2(BUTTON, group.height()),
                );
                let mut hit = Rect::from_x_y_ranges(rect.x_range(), bounds.y_range());
                if button == Control::Close {
                    hit.max.x = bounds.right();
                }
                let response = ui.interact(hit, ui.scope_id().with(i), Sense::click());
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, true, button.label())
                });
                button.paint(ui, rect, &response);
                if response.on_hover_text(button.label()).clicked() {
                    ctx.send_viewport_cmd(match button {
                        Control::Minimize => ViewportCommand::Minimized(true),
                        Control::Maximize | Control::Restore => {
                            ViewportCommand::Maximized(!maximized)
                        }
                        Control::Close => return true,
                    });
                }
            }
            false
        })
        .inner
}

fn resize_edges(ui: &Ui) {
    use ResizeDirection::*;
    let r = ui.ctx().content_rect();
    let edge = 5.;
    let left = r.left()..=r.left() + edge;
    let right = r.right() - edge..=r.right();
    let top = r.top()..=r.top() + edge;
    let bottom = r.bottom() - edge..=r.bottom();
    let x = r.x_range().shrink(edge);
    let y = r.y_range().shrink(edge);
    for (direction, cursor, rect) in [
        (
            West,
            CursorIcon::ResizeHorizontal,
            Rect::from_x_y_ranges(left, y),
        ),
        (
            East,
            CursorIcon::ResizeHorizontal,
            Rect::from_x_y_ranges(right, y),
        ),
        (
            North,
            CursorIcon::ResizeVertical,
            Rect::from_x_y_ranges(x, top),
        ),
        (
            South,
            CursorIcon::ResizeVertical,
            Rect::from_x_y_ranges(x, bottom),
        ),
        (
            NorthWest,
            CursorIcon::ResizeNwSe,
            Rect::from_center_size(r.left_top(), vec2(18., 18.)),
        ),
        (
            SouthEast,
            CursorIcon::ResizeNwSe,
            Rect::from_center_size(r.right_bottom(), vec2(18., 18.)),
        ),
        (
            NorthEast,
            CursorIcon::ResizeNeSw,
            Rect::from_center_size(r.right_top(), vec2(18., 18.)),
        ),
        (
            SouthWest,
            CursorIcon::ResizeNeSw,
            Rect::from_center_size(r.left_bottom(), vec2(18., 18.)),
        ),
    ] {
        let response = ui.interact(
            rect.intersect(r),
            ui.scope_id().with(("resize", direction as u8)),
            Sense::drag(),
        );
        if response
            .on_hover_cursor(cursor)
            .drag_started_by(PointerButton::Primary)
        {
            ui.ctx()
                .send_viewport_cmd(ViewportCommand::BeginResize(direction));
        }
    }
}
