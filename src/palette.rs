//! UI colors are independent of the remote terminal's ANSI palette.
use eframe::egui::{Color32 as Color, Shadow, Style};

pub const fn rgb(hex: u32) -> Color {
    let [_, r, g, b] = hex.to_be_bytes();
    Color::from_rgb(r, g, b)
}

// Neutral chrome, white documents and a single blue focus color.
pub const INK: Color = rgb(0x242B33);
pub const QUIET: Color = rgb(0x515D69);
pub const MUTED: Color = rgb(0x5E6A76);
pub const SURFACE: Color = rgb(0xF8F9FA);
pub const LIGHT: Color = rgb(0xF1F3F5);
pub const STRIP: Color = rgb(0xE9ECEF);
pub const BORDER: Color = rgb(0xD7DBE0);
pub const CONTROL_BORDER: Color = rgb(0xBCC5CE);
pub const BLUE: Color = rgb(0x1163AA);
pub const ACCENT: Color = rgb(0x2186CE);
pub const PRIMARY: Color = rgb(0x146AB6);
pub const HOVER: Color = rgb(0xEBF4FD);
pub const TINT: Color = rgb(0xD9ECFC);
pub const PRESSED: Color = rgb(0xC4E2FB);
pub const SUCCESS: Color = rgb(0x14734B);
pub const ONLINE: Color = rgb(0x21A66A);
pub const TEAL: Color = rgb(0x067567);
pub const AMBER: Color = rgb(0xC08723);
pub const WARNING: Color = rgb(0x905408);
pub const RED: Color = rgb(0xB8343C);
pub const DANGER_TINT: Color = rgb(0xFCE9E9);

// Text and interactive surfaces on the blue start page.
pub const NIGHT: Color = rgb(0x152D40);
pub const NIGHT_TEXT: Color = rgb(0xEBF4FC);
pub const NIGHT_QUIET: Color = rgb(0xBBD2E4);
pub const NIGHT_LINE: Color = rgb(0x36566E);
pub const NIGHT_HOVER: Color = rgb(0x2B506C);
pub const NIGHT_SELECTED: Color = rgb(0x255A82);
pub const SKY: Color = rgb(0x90D5FF);
pub const MINT: Color = rgb(0x6AE1C2);

pub fn shadow() -> Shadow {
    Shadow {
        offset: [0, 5],
        blur: 20,
        spread: 0,
        color: Color::from_rgba_unmultiplied(12, 28, 44, 50),
    }
}

pub fn apply(style: &mut Style) {
    let v = &mut style.visuals;
    v.override_text_color = Some(INK);
    v.weak_text_color = Some(MUTED);
    v.hyperlink_color = BLUE;
    v.error_fg_color = RED;
    v.warn_fg_color = WARNING;
    v.panel_fill = Color::WHITE;
    v.window_fill = Color::WHITE;
    v.window_stroke = (1., BORDER).into();
    v.popup_shadow = shadow();
    v.faint_bg_color = SURFACE;
    v.extreme_bg_color = STRIP;
    v.text_edit_bg_color = Some(Color::WHITE);
    v.text_cursor.stroke.color = BLUE;
    v.selection.bg_fill = TINT;
    v.selection.stroke = (1.5, BLUE).into();
    v.disabled_alpha = 0.59;

    let w = &mut v.widgets;
    w.noninteractive.bg_stroke = (1., BORDER).into();
    w.noninteractive.fg_stroke.color = INK;
    for (widget, fill, border, text) in [
        (&mut w.inactive, SURFACE, CONTROL_BORDER, INK),
        (&mut w.hovered, HOVER, rgb(0x70A9D9), BLUE),
        (&mut w.active, PRESSED, BLUE, BLUE),
        (&mut w.open, TINT, ACCENT, BLUE),
    ] {
        widget.weak_bg_fill = fill;
        widget.bg_fill = fill;
        widget.bg_stroke = (1., border).into();
        widget.fg_stroke = (1.4, text).into();
        widget.corner_radius = 3.into();
        widget.expansion = 0.;
    }
}

#[cfg(test)]
pub(crate) fn assert_readable(text: Color, background: Color) {
    let luminance = |color: Color| {
        assert!(color.is_opaque());
        let [r, g, b, _] = eframe::egui::Rgba::from(color).to_array();
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let a = luminance(text);
    let b = luminance(background);
    let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
    assert!(
        ratio >= 4.5,
        "{text:?} on {background:?} has contrast {ratio:.2}:1"
    );
}

#[cfg(test)]
#[test]
fn text_contrast_covers_panels_actions_and_start_page() {
    for bg in [Color::WHITE, SURFACE, LIGHT, STRIP, HOVER, TINT] {
        for fg in [INK, QUIET, MUTED, BLUE, SUCCESS, TEAL, RED, WARNING] {
            assert_readable(fg, bg);
        }
    }
    for bg in [PRIMARY, BLUE, RED] {
        assert_readable(Color::WHITE, bg);
    }
    for fg in [INK, BLUE, QUIET] {
        assert_readable(fg, PRESSED);
    }
    assert_readable(RED, DANGER_TINT);
    for bg in [NIGHT, NIGHT_HOVER, NIGHT_SELECTED] {
        for fg in [NIGHT_TEXT, NIGHT_QUIET, SKY, MINT] {
            assert_readable(fg, bg);
        }
    }
}
