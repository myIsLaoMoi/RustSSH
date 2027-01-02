//! Small, resolution-independent controls shared by the desktop panels.
use crate::{
    Color,
    palette::{self, ACCENT, BLUE, BORDER, HOVER, INK, QUIET, TINT},
};
use eframe::egui::{
    self, Align2, FontId, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, vec2,
};

#[derive(Clone, Copy)]
pub enum Icon {
    Plus,
    Server,
    Terminal,
    Batch,
    Folder,
    Directory,
    Document,
    Transfer,
    Monitor,
    Settings,
    Search,
    Copy,
    Split,
    Power,
    Refresh,
    Home,
    Up,
    Upload,
    Download,
    NewFolder,
    More,
    Left,
    Down,
    Arrow,
    Clock,
    Star,
    Cpu,
    Memory,
    Network,
    Disk,
    List,
}

impl Icon {
    pub fn paint(self, p: &Painter, center: Pos2, size: f32, color: Color) {
        let k = size / 20.;
        let xy = |x: f32, y: f32| center + vec2(x - 10., y - 10.) * k;
        let pen = Stroke::new((1.65 * k).max(1.2), color);
        let line = |a, b, c, d| {
            p.line_segment([xy(a, b), xy(c, d)], pen);
        };
        let path = |pts: &[(f32, f32)]| {
            for pair in pts.windows(2) {
                line(pair[0].0, pair[0].1, pair[1].0, pair[1].1);
            }
        };
        let rect = |x, y, w, h| {
            p.rect_stroke(
                Rect::from_min_size(xy(x, y), vec2(w, h) * k),
                1.5 * k,
                pen,
                StrokeKind::Middle,
            );
        };
        let dot = |x, y| {
            p.circle_filled(xy(x, y), 1.2 * k, color);
        };
        match self {
            Self::Plus => {
                line(3., 10., 17., 10.);
                line(10., 3., 10., 17.);
            }
            Self::Server | Self::Disk => {
                for y in [2.5, 11.5] {
                    rect(2., y, 16., 6.);
                    dot(5., y + 3.);
                    line(12., y + 3., 15., y + 3.);
                }
            }
            Self::Terminal | Self::Batch => {
                if matches!(self, Self::Batch) {
                    path(&[(5., 3.), (18., 3.), (18., 14.)]);
                    rect(1.5, 6., 13., 11.);
                } else {
                    rect(1.5, 3., 17., 14.);
                }
                path(&[(5., 8.), (7.5, 10.5), (5., 13.)]);
                line(9., 13., 12., 13.);
            }
            Self::Directory => {
                // Solid folders distinguish navigable rows from document files.
                p.rect_filled(Rect::from_min_max(xy(1.5, 4.), xy(9., 10.)), 1.5 * k, color);
                p.rect_filled(
                    Rect::from_min_max(xy(1.5, 6.), xy(18.5, 17.)),
                    1.5 * k,
                    color,
                );
                p.rect_filled(
                    Rect::from_min_max(xy(2.3, 8.), xy(17.7, 16.2)),
                    k,
                    palette::rgb(0xFFDA82),
                );
            }
            Self::Folder | Self::NewFolder => {
                path(&[
                    (2., 16.5),
                    (2., 4.),
                    (8., 4.),
                    (10., 6.),
                    (18., 6.),
                    (18., 16.5),
                    (2., 16.5),
                ]);
                if matches!(self, Self::NewFolder) {
                    line(7., 11.5, 13., 11.5);
                    line(10., 8.5, 10., 14.5);
                } else {
                    line(2., 8.5, 18., 8.5);
                }
            }
            Self::Document => {
                path(&[
                    (4., 18.),
                    (4., 2.),
                    (12., 2.),
                    (16., 6.),
                    (16., 18.),
                    (4., 18.),
                ]);
                path(&[(11., 2.), (11., 7.), (16., 7.)]);
                line(7., 11., 13., 11.);
                line(7., 14., 12., 14.);
            }
            Self::Transfer => {
                path(&[(2., 6.), (16., 6.), (12., 2.)]);
                path(&[(18., 14.), (4., 14.), (8., 18.)]);
            }
            Self::Monitor => {
                path(&[
                    (1., 11.),
                    (5., 11.),
                    (8., 3.),
                    (12., 17.),
                    (15., 9.),
                    (19., 9.),
                ]);
            }
            Self::Settings => {
                p.circle_stroke(center, 6. * k, pen);
                p.circle_stroke(center, 2. * k, pen);
                for i in 0..8 {
                    let dir = egui::Vec2::angled(i as f32 * std::f32::consts::FRAC_PI_4);
                    p.line_segment(
                        [center + dir * 6. * k, center + dir * 8.9 * k],
                        (2.6 * k, color),
                    );
                }
            }
            Self::Search => {
                p.circle_stroke(xy(8.5, 8.5), 5.8 * k, pen);
                line(13., 13., 18., 18.);
            }
            Self::Copy => {
                rect(6.5, 6.5, 11., 11.);
                path(&[(3., 13.), (3., 3.), (13., 3.)]);
            }
            Self::Split => {
                rect(2., 3., 16., 14.);
                line(10., 3., 10., 17.);
            }
            Self::Power => {
                line(10., 1., 10., 10.);
                p.add(egui::Shape::line(
                    (0..=20)
                        .map(|i| {
                            xy(10., 10.5) + egui::Vec2::angled(-0.92 + i as f32 * 0.249) * 7.2 * k
                        })
                        .collect(),
                    pen,
                ));
            }
            Self::Refresh => {
                p.add(egui::Shape::line(
                    (0..=22)
                        .map(|i| center + egui::Vec2::angled(0.2 + i as f32 * 0.246) * 7.2 * k)
                        .collect(),
                    pen,
                ));
                path(&[(16., 1.5), (16., 6.), (11.5, 6.)]);
            }
            Self::Home => {
                path(&[(1., 10.), (10., 2.), (19., 10.)]);
                path(&[
                    (4., 8.),
                    (4., 17.),
                    (8., 17.),
                    (8., 12.),
                    (12., 12.),
                    (12., 17.),
                    (16., 17.),
                    (16., 8.),
                ]);
            }
            Self::Up | Self::Upload | Self::Download => {
                let down = matches!(self, Self::Download);
                let y = if down { 13. } else { 3. };
                let dy = if down { -5. } else { 5. };
                path(&[(5., y + dy), (10., y), (15., y + dy)]);
                line(
                    10.,
                    y,
                    10.,
                    if down {
                        2.
                    } else if matches!(self, Self::Up) {
                        17.
                    } else {
                        14.
                    },
                );
                if !matches!(self, Self::Up) {
                    line(3., 17., 17., 17.);
                }
            }
            Self::More => {
                for x in [4., 10., 16.] {
                    dot(x, 10.);
                }
            }
            Self::Left => path(&[(13., 4.), (7., 10.), (13., 16.)]),
            Self::Down => path(&[(4., 7.), (10., 13.), (16., 7.)]),
            Self::Arrow => {
                line(2., 10., 17., 10.);
                path(&[(12., 5.), (17., 10.), (12., 15.)]);
            }
            Self::Star => {
                p.text(
                    center,
                    Align2::CENTER_CENTER,
                    "★",
                    FontId::proportional(size),
                    color,
                );
            }
            Self::Clock => {
                p.circle_stroke(center, 7.5 * k, pen);
                path(&[(10., 5.), (10., 10.), (13., 12.)]);
            }
            Self::Cpu => {
                rect(4., 4., 12., 12.);
                rect(7.5, 7.5, 5., 5.);
                for a in [7., 10., 13.] {
                    for (x, y) in [(1., 4.), (16., 19.)] {
                        line(x, a, y, a);
                        line(a, x, a, y);
                    }
                }
            }
            Self::Memory => {
                rect(1.5, 5., 17., 10.);
                for x in [5., 10., 15.] {
                    line(x, 8., x, 12.);
                    line(x, 15., x, 17.);
                }
            }
            Self::Network => {
                rect(7., 2., 6., 5.);
                rect(1.5, 13., 6., 5.);
                rect(12.5, 13., 6., 5.);
                line(10., 7., 10., 10.);
                path(&[(4.5, 13.), (4.5, 10.), (15.5, 10.), (15.5, 13.)]);
            }
            Self::List => {
                for y in [5., 10., 15.] {
                    dot(3., y);
                    line(6., y, 18., y);
                }
            }
        }
    }
}

/// Truncate single-line names at a glyph boundary and leave adjacent controls clear.
/// Returns the occupied part of the column for pointer hit testing.
pub fn text_cell(ui: &Ui, rect: Rect, text: impl Into<String>, size: f32, color: Color) -> Rect {
    if !ui.is_rect_visible(rect) || !rect.is_positive() {
        return Rect::NOTHING;
    }
    let p = ui.painter_at(rect);
    let mut job =
        egui::text::LayoutJob::simple_singleline(text.into(), FontId::proportional(size), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width());
    let galley = p.layout_job(job);
    let width = galley.size().x.min(rect.width());
    p.galley(
        rect.left_center() - vec2(0., galley.size().y / 2.),
        galley,
        color,
    );
    Rect::from_min_size(rect.min, vec2(width, rect.height()))
}

pub fn divider(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(9., 18.), Sense::hover());
    ui.painter().vline(r.center().x, r.y_range(), (1., BORDER));
}

pub fn tool(ui: &mut Ui, icon: Icon, label: &str, selected: bool, hint: &str) -> Response {
    let font = FontId::proportional(13.);
    let w = if label.is_empty() {
        28.
    } else {
        ui.painter()
            .layout_no_wrap(label.to_owned(), font.clone(), INK)
            .size()
            .x
            + 37.
    };
    let (r, response) = ui.allocate_exact_size(vec2(w, 28.), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), hint));
    let hover = response.hovered() || response.has_focus();
    let p = ui.painter();
    let danger = matches!(icon, Icon::Power) && hover;
    let active = selected || hover;
    if active {
        let fill = if danger {
            palette::DANGER_TINT
        } else if response.is_pointer_button_down_on() || (selected && hover) {
            palette::PRESSED
        } else if selected {
            TINT
        } else {
            HOVER
        };
        p.rect_filled(r, 3., fill);
    }
    let c = if !ui.is_enabled() {
        QUIET
    } else if danger {
        palette::RED
    } else if active {
        BLUE
    } else {
        match icon {
            Icon::Plus | Icon::Upload | Icon::Refresh => BLUE,
            Icon::Download => palette::TEAL,
            Icon::NewFolder => palette::WARNING,
            _ => QUIET,
        }
    };
    let center = if label.is_empty() {
        r.center()
    } else {
        r.left_center() + vec2(15., 0.)
    };
    icon.paint(p, center, 17., c);
    if !label.is_empty() {
        p.text(
            center + vec2(13., 0.),
            Align2::LEFT_CENTER,
            label,
            font,
            if active { c } else { INK },
        );
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint)
}

pub fn tab(ui: &mut Ui, icon: Icon, label: &str, selected: bool) -> Response {
    let font = FontId::proportional(13.);
    let width = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), INK)
        .size()
        .x
        + 45.;
    let (r, response) = ui.allocate_exact_size(vec2(width, 32.), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    let p = ui.painter();
    let hover = response.hovered() || response.has_focus();
    if hover {
        p.rect_filled(r, 0., HOVER);
    }
    if selected {
        p.hline(r.x_range().shrink(6.), r.bottom() - 1., (2., ACCENT));
    }
    let c = if selected || hover { BLUE } else { QUIET };
    icon.paint(p, r.left_center() + vec2(18., 0.), 16., c);
    p.text(
        r.left_center() + vec2(31., 0.),
        Align2::LEFT_CENTER,
        label,
        font,
        c,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Use the same selection cue for connections, directories and remote files.
pub fn row_background(p: &Painter, r: Rect, selected: bool, hovered: bool) {
    if selected {
        p.rect_filled(r, 0., TINT);
        p.vline(r.left() + 1., r.y_range(), (2., ACCENT));
    } else if hovered {
        p.rect_filled(r, 0., HOVER);
    }
}

pub fn navigation<T: PartialEq>(
    ui: &mut Ui,
    current: &mut T,
    value: T,
    icon: Icon,
    name: &str,
    depth: usize,
) -> Response {
    let selected = *current == value;
    let (r, mut response) = ui.allocate_exact_size(vec2(ui.available_width(), 26.), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, name)
    });
    if response.clicked() && !selected {
        *current = value;
        response.mark_changed();
    }
    let p = ui.painter_at(r);
    row_background(&p, r, selected, response.hovered() || response.has_focus());
    let x = 16. + depth.min(5) as f32 * 10.;
    let tint = match icon {
        Icon::Star | Icon::Directory => palette::AMBER,
        _ if selected => BLUE,
        _ => QUIET,
    };
    icon.paint(&p, r.left_center() + vec2(x, 0.), 16., tint);
    let label = Rect::from_min_max(
        r.left_top() + vec2(x + 13., 0.),
        r.right_bottom() - vec2(5., 0.),
    );
    text_cell(ui, label, name, 13., if selected { BLUE } else { INK });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn rule(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.), Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, (1., BORDER));
}
