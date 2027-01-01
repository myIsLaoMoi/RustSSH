mod find;
use crate::preferences::{Preferences, Theme};
use crate::ssh::Size;
use alacritty_terminal::{
    Term,
    event::{Event, EventListener},
    grid::Scroll,
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionType},
    term::{Config, TermMode, cell::Flags, test::TermSize},
    vte::ansi::{Color, CursorShape, NamedColor, Processor, Rgb},
};
use alacritty_terminal::{
    grid::Dimensions,
    vte::ansi::{ClearMode, Handler},
};
use eframe::egui::{self, Align2, Color32, FontId, Key, Modifiers, Rect, Ui, vec2};
pub use find::search_id;
use std::{cell::RefCell, rc::Rc, time::Instant};
const MATCH: Color32 = crate::palette::rgb(0xFFEB97);
const CURRENT_MATCH: Color32 = crate::palette::rgb(0xFFAC59);

#[derive(Clone, Default)]
struct Replies(Rc<RefCell<Vec<u8>>>, Rc<std::cell::Cell<Theme>>);
impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        // Never grant the remote shell clipboard access.
        let reply = match event {
            Event::PtyWrite(text) => text,
            Event::ColorRequest(index, respond) => {
                let [r, g, b, _] = palette(index, self.1.get()).to_array();
                respond(Rgb { r, g, b })
            }
            _ => return,
        };
        let mut out = self.0.borrow_mut();
        if out.len() + reply.len() <= 65536 {
            out.extend(reply.as_bytes());
        }
    }
}

pub struct Preview {
    text: String,
    starts: Vec<u32>,
}

impl Preview {
    fn new(mut text: String) -> Self {
        text = text.replace("\r\n", "\n").replace('\r', "\n");
        text.retain(|c| !c.is_control() || matches!(c, '\n' | '\t'));
        let mut starts = vec![0];
        if text.len() <= 1024 * 1024 {
            starts.extend(text.match_indices('\n').map(|(i, _)| (i + 1) as u32));
        }
        Self { text, starts }
    }
    fn line(&self, n: usize) -> &str {
        let end = self
            .starts
            .get(n + 1)
            .map_or(self.text.len(), |i| *i as usize - 1);
        &self.text[self.starts[n] as usize..end]
    }
}

pub struct Terminal {
    term: Term<Replies>,
    parser: Processor,
    replies: Replies,
    pub size: Size,
    composition: String,
    find: Option<Box<find::Find>>,
    pub pending_paste: Option<Preview>,
}

impl Terminal {
    pub fn new(size: Size) -> Self {
        let replies = Replies::default();
        let term = Term::new(Config::default(), &dimensions(size), replies.clone());
        Self {
            term,
            parser: Processor::new(),
            replies,
            size,
            composition: String::new(),
            find: None,
            pending_paste: None,
        }
    }
    pub fn configure(&mut self, prefs: &Preferences) {
        self.replies.1.set(prefs.theme);
        self.term.set_options(Config {
            scrolling_history: prefs.history,
            ..Default::default()
        });
        self.invalidate();
    }
    fn invalidate(&mut self) {
        if let Some(f) = &mut self.find {
            f.invalidate();
        }
    }
    pub fn feed(&mut self, bytes: &[u8]) {
        self.invalidate();
        self.parser.advance(&mut self.term, bytes);
    }
    // Keep the primary grid, but never carry parser state or replies into another shell.
    pub fn new_shell(&mut self) {
        if self.term.mode().contains(TermMode::ALT_SCREEN) {
            self.term.swap_alt();
        }
        self.term.scroll_display(Scroll::Bottom);
        let mut grid =
            alacritty_terminal::grid::Grid::new(self.term.screen_lines(), self.term.columns(), 0);
        std::mem::swap(self.term.grid_mut(), &mut grid);
        self.term.reset_state();
        grid.cursor = Default::default();
        grid.saved_cursor = Default::default();
        grid.clear_viewport();
        *self.term.grid_mut() = grid;
        self.parser = Processor::new();
        self.replies.0.borrow_mut().clear();
        self.composition.clear();
        self.pending_paste = None;
        self.invalidate();
    }
    #[cfg(test)]
    pub fn contents(&self) -> String {
        self.term.bounds_to_string(
            Point::new(self.term.topmost_line(), Column(0)),
            Point::new(self.term.bottommost_line(), self.term.last_column()),
        )
    }
    pub fn replies(&mut self, ctx: &egui::Context) -> Vec<u8> {
        if let Some(end) = self.parser.sync_timeout().sync_timeout() {
            if end <= Instant::now() {
                self.invalidate();
                self.parser.stop_sync(&mut self.term)
            } else {
                ctx.request_repaint_after(end.saturating_duration_since(Instant::now()))
            }
        }
        self.replies.0.take()
    }
    pub fn resize(&mut self, size: Size) {
        self.invalidate();
        self.term.resize(dimensions(size));
        self.size = size;
    }
    pub fn input(&mut self, ctx: &egui::Context, live: bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mode = *self.term.mode();
        for event in ctx.input(|i| i.events.clone()) {
            match event {
                egui::Event::Copy => {
                    if let Some(text) = self.term.selection_to_string().filter(|s| !s.is_empty()) {
                        ctx.copy_text(text);
                        self.term.selection = None;
                    } else if live {
                        bytes.push(3)
                    }
                }
                egui::Event::Key {
                    key: Key::C,
                    modifiers,
                    pressed: true,
                    ..
                } if modifiers.ctrl && modifiers.shift => {
                    if let Some(text) = self.term.selection_to_string() {
                        ctx.copy_text(text)
                    }
                }
                _ if !live => (),
                egui::Event::Cut => bytes.push(24),
                egui::Event::Ime(egui::ImeEvent::Preedit { text, .. }) => self.composition = text,
                egui::Event::Ime(egui::ImeEvent::Commit(text)) => {
                    self.composition.clear();
                    bytes.extend(text.bytes())
                }
                egui::Event::Text(text) => bytes.extend(text.bytes()),
                egui::Event::Paste(text) => {
                    if text.contains(['\r', '\n']) {
                        self.pending_paste = Some(Preview::new(text));
                        break;
                    }
                    bytes.extend(paste(&text, mode))
                }
                egui::Event::Key {
                    key,
                    modifiers,
                    pressed: true,
                    ..
                } if self.composition.is_empty() => {
                    if key == Key::V && modifiers.ctrl && modifiers.shift {
                        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                    } else {
                        bytes.extend(key_bytes(key, modifiers, mode))
                    }
                }
                _ => (),
            }
        }
        if !bytes.is_empty() {
            self.term.selection = None;
            self.term.scroll_display(Scroll::Bottom);
        }
        bytes
    }
    pub fn insert(&mut self, text: &str) -> Vec<u8> {
        self.term.selection = None;
        self.term.scroll_display(Scroll::Bottom);
        paste(text, *self.term.mode())
    }
    pub fn confirm_paste(&mut self, ctx: &egui::Context, host: &str) -> Vec<u8> {
        let Some(preview) = &self.pending_paste else {
            return vec![];
        };
        let text = &preview.text;
        let m = crate::dialog("confirm-paste").show(ctx, |ui| {
            ui.set_width(490.);
            ui.heading("确认粘贴多行内容？");
            ui.label(format!("目标   {host}"));
            ui.colored_label(
                crate::palette::WARNING,
                if text.ends_with('\n') {
                    "末尾有换行，最后一行也可能立即执行。"
                } else {
                    "部分命令可能立即执行，请先核对内容。"
                },
            );
            let too_large = text.len() > 1024 * 1024;
            if too_large {
                ui.colored_label(crate::RED, "超过 1 MiB，请分段粘贴。");
            } else {
                egui::Frame::NONE
                    .fill(crate::palette::SURFACE)
                    .stroke((1., crate::palette::BORDER))
                    .corner_radius(3)
                    .inner_margin(8)
                    .show(ui, |ui| {
                        egui::ScrollArea::both()
                            .max_height(190.)
                            .auto_shrink([false, true])
                            .show_rows(ui, 20., preview.starts.len(), |ui, rows| {
                                for n in rows {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(format!(
                                                "{:>3}  {}",
                                                n + 1,
                                                preview.line(n)
                                            ))
                                            .monospace(),
                                        )
                                        .extend(),
                                    );
                                }
                            });
                    });
            }
            crate::dialog_actions(ui, "取消", crate::primary("确认粘贴"), !too_large)
        });
        if m.should_close() || m.inner.0 {
            self.pending_paste = None;
        } else if m.inner.1
            && let Some(preview) = self.pending_paste.take()
        {
            return self.insert(&preview.text);
        }
        vec![]
    }
    fn select_all(&mut self) {
        let mut sel = Selection::new(
            SelectionType::Simple,
            Point::new(self.term.topmost_line(), Column(0)),
            Side::Left,
        );
        sel.update(
            Point::new(self.term.bottommost_line(), self.term.last_column()),
            Side::Right,
        );
        self.term.selection = Some(sel);
    }
    fn clear(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
        self.term.clear_screen(ClearMode::All);
        self.term.goto(0, 0);
        self.invalidate();
    }
    pub fn draw(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        cell: egui::Vec2,
        font: FontId,
        live: bool,
        can_paste: bool,
    ) {
        let response = ui
            .interact(
                rect,
                ui.scope_id().with("screen"),
                egui::Sense::click_and_drag(),
            )
            .on_hover_cursor(egui::CursorIcon::Text);
        response.context_menu(|ui| {
            ui.set_min_width(136.);
            if ui
                .add_enabled(self.term.selection.is_some(), egui::Button::new("复制"))
                .clicked()
            {
                if let Some(text) = self.term.selection_to_string() {
                    ui.ctx().copy_text(text);
                }
                ui.close();
            }
            if ui
                .add_enabled(can_paste, egui::Button::new("粘贴"))
                .clicked()
            {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                ui.close();
            }
            if ui.button("全选").clicked() {
                self.select_all();
                ui.close();
            }
            if ui.button("搜索   Ctrl+Shift+F").clicked() {
                self.open_search();
                ui.ctx().request_repaint();
                ui.close();
            }
            ui.separator();
            if ui
                .add_enabled(
                    !self.term.mode().contains(TermMode::ALT_SCREEN),
                    egui::Button::new("清屏"),
                )
                .clicked()
            {
                self.clear();
                ui.close();
            }
            if ui.button("回到底部").clicked() {
                self.term.scroll_display(Scroll::Bottom);
                ui.close();
            }
        });
        let offset = self.term.grid().display_offset() as i32;
        let point = |pos: egui::Pos2| {
            let v = pos - rect.min;
            let x = (v.x / cell.x).clamp(0., self.size.0 as f32 - 0.01);
            let y = (v.y / cell.y).clamp(0., self.size.1 as f32 - 1.);
            (
                Point::new(Line(y as i32 - offset), Column(x as usize)),
                if x.fract() < 0.5 {
                    Side::Left
                } else {
                    Side::Right
                },
            )
        };
        if response.clicked() {
            self.term.selection = None
        }
        if response.drag_started()
            && let Some(p) = ui.input(|i| i.pointer.press_origin())
        {
            let (pt, side) = point(p);
            self.term.selection = Some(Selection::new(SelectionType::Simple, pt, side));
        }
        if (response.dragged() || response.drag_stopped())
            && let Some(p) = response.interact_pointer_pos()
            && let Some(sel) = &mut self.term.selection
        {
            let (pt, side) = point(p);
            sel.update(pt, side);
        }
        if response.hovered() && !self.term.mode().contains(TermMode::ALT_SCREEN) {
            let delta = ui.input(|i| {
                i.events
                    .iter()
                    .map(|e| match e {
                        egui::Event::MouseWheel { delta, .. } => delta.y,
                        _ => 0.,
                    })
                    .sum::<f32>()
            });
            if delta != 0. {
                self.term.scroll_display(Scroll::Delta(
                    (delta / cell.y).round().abs().clamp(1., 12.) as i32 * delta.signum() as i32,
                ))
            }
        }
        let theme = self.replies.1.get();
        let matches = self
            .find
            .as_mut()
            .map(|f| f.visible(&self.term))
            .unwrap_or_default();
        let mut matches = matches.iter().peekable();
        let painter = ui.painter_at(rect);
        let view = self.term.renderable_content();
        let pos = |pt: Point| {
            rect.min
                + vec2(
                    pt.column.0 as f32 * cell.x,
                    (pt.line.0 + view.display_offset as i32) as f32 * cell.y,
                )
        };
        for item in view.display_iter {
            let c = item.cell;
            let flags = c.flags;
            if flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let mut fg = foreground(c.fg, c.bg, flags, theme);
            let mut bg = resolve(c.bg, false, theme);
            if flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg)
            }
            while matches.peek().is_some_and(|m| *m.end() < item.point) {
                matches.next();
            }
            if let Some(m) = matches.peek()
                && m.contains(&item.point)
            {
                bg = if self.find.as_ref().is_some_and(|f| f.active(m)) {
                    CURRENT_MATCH
                } else {
                    MATCH
                };
                fg = crate::INK;
            }
            if view.selection.is_some_and(|s| s.contains(item.point)) {
                (bg, fg) = theme.selection();
            }
            let mut size = cell;
            if flags.contains(Flags::WIDE_CHAR) {
                size.x *= 2.;
            }
            let area = Rect::from_min_size(pos(item.point), size);
            if bg != theme.background() {
                painter.rect_filled(area, 0., bg);
            }
            if flags.contains(Flags::HIDDEN) {
                continue;
            }
            if c.c != ' ' {
                let mut text = c.c.to_string();
                if let Some(extra) = c.zerowidth() {
                    text.extend(extra)
                }
                painter.text(area.center(), Align2::CENTER_CENTER, text, font.clone(), fg);
            }
            if flags.intersects(Flags::ALL_UNDERLINES) {
                painter.hline(area.x_range(), area.bottom() - 2., (1., fg));
            }
        }
        if live {
            let cursor = Rect::from_min_size(pos(view.cursor.point), cell);
            if view.cursor.shape != CursorShape::Hidden && rect.intersects(cursor) {
                painter.rect_filled(
                    Rect::from_min_size(cursor.min, vec2(2., cell.y)),
                    0.,
                    theme.foreground(),
                );
                if !self.composition.is_empty() {
                    painter.text(
                        cursor.left_center(),
                        Align2::LEFT_CENTER,
                        &self.composition,
                        font,
                        theme.foreground(),
                    );
                }
            }
            ui.ctx().output_mut(|o| {
                o.ime = Some(egui::output::IMEOutput {
                    purpose: egui::IMEPurpose::Normal,
                    rect,
                    cursor_rect: cursor,
                    should_interrupt_composition: false,
                })
            });
        }
        if view.display_offset > 0
            && ui
                .put(
                    Rect::from_min_size(rect.right_bottom() - vec2(100., 32.), vec2(100., 30.)),
                    crate::primary("↓ 回到底部"),
                )
                .clicked()
        {
            self.term.scroll_display(Scroll::Bottom);
            ui.ctx().request_repaint();
        }
    }
}

fn dimensions((cols, rows): Size) -> TermSize {
    TermSize::new(cols as usize, rows as usize)
}

fn paste(s: &str, mode: TermMode) -> Vec<u8> {
    let mut text = s.replace("\r\n", "\n");
    text.retain(|c| !c.is_control() || matches!(c, '\r' | '\n' | '\t'));
    if mode.contains(TermMode::BRACKETED_PASTE) {
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.replace('\n', "\r").into_bytes()
    }
}

fn key_bytes(k: Key, m: Modifiers, mode: TermMode) -> Vec<u8> {
    if m.ctrl && !m.alt && (Key::A as u8..=Key::Z as u8).contains(&(k as u8)) {
        return vec![k as u8 - Key::A as u8 + 1];
    }
    let app = mode.contains(TermMode::APP_CURSOR);
    match k {
        Key::Enter => "\r",
        Key::Backspace => "\x7f",
        Key::Tab if m.shift => "\x1b[Z",
        Key::Tab => "\t",
        Key::Escape => "\x1b",
        Key::ArrowUp if app => "\x1bOA",
        Key::ArrowDown if app => "\x1bOB",
        Key::ArrowRight if app => "\x1bOC",
        Key::ArrowLeft if app => "\x1bOD",
        Key::ArrowUp => "\x1b[A",
        Key::ArrowDown => "\x1b[B",
        Key::ArrowRight => "\x1b[C",
        Key::ArrowLeft => "\x1b[D",
        Key::Home if app => "\x1bOH",
        Key::End if app => "\x1bOF",
        Key::Home => "\x1b[H",
        Key::End => "\x1b[F",
        Key::Insert => "\x1b[2~",
        Key::Delete => "\x1b[3~",
        Key::PageUp => "\x1b[5~",
        Key::PageDown => "\x1b[6~",
        Key::F1 => "\x1bOP",
        Key::F2 => "\x1bOQ",
        Key::F3 => "\x1bOR",
        Key::F4 => "\x1bOS",
        Key::F5 => "\x1b[15~",
        Key::F6 => "\x1b[17~",
        Key::F7 => "\x1b[18~",
        Key::F8 => "\x1b[19~",
        Key::F9 => "\x1b[20~",
        Key::F10 => "\x1b[21~",
        Key::F11 => "\x1b[23~",
        Key::F12 => "\x1b[24~",
        _ => "",
    }
    .as_bytes()
    .to_vec()
}

fn foreground(fg: Color, bg: Color, flags: Flags, theme: Theme) -> Color32 {
    // Only remap the black/white slots that would disappear on the default
    // background. Preserve explicit color pairs, inverse video and RGB values.
    if bg == Color::Named(NamedColor::Background) && !flags.contains(Flags::INVERSE) {
        let low_contrast = if theme.light() {
            matches!(
                fg,
                Color::Indexed(7 | 15) | Color::Named(NamedColor::White | NamedColor::BrightWhite)
            )
        } else {
            matches!(fg, Color::Indexed(0) | Color::Named(NamedColor::Black))
        };
        if low_contrast {
            return theme.ansi(8);
        }
    }
    resolve(fg, flags.contains(Flags::BOLD), theme)
}

fn resolve(c: Color, bold: bool, theme: Theme) -> Color32 {
    match c {
        Color::Spec(rgb) => Color32::from_rgb(rgb.r, rgb.g, rgb.b),
        Color::Indexed(n) => palette(n as usize, theme),
        Color::Named(n) if bold && (n as usize) < 8 => palette(n.to_bright() as usize, theme),
        Color::Named(n) => palette(n as usize, theme),
    }
}
fn palette(i: usize, theme: Theme) -> Color32 {
    match i {
        0..=15 => theme.ansi(i),
        16..=231 => {
            let v = i - 16;
            let part = |n: usize| [0, 95, 135, 175, 215, 255][n % 6];
            Color32::from_rgb(part(v / 36), part(v / 6), part(v))
        }
        232..=255 => Color32::from_gray(8 + 10 * (i - 232) as u8),
        n if n == NamedColor::Background as usize => theme.background(),
        259..=266 => palette(i - 259, theme).gamma_multiply(0.7),
        _ => theme.foreground(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn theme_text_ansi_selection_and_search_have_readable_contrast() {
        use crate::palette::assert_readable;
        let default_bg = Color::Named(NamedColor::Background);
        for (theme, _) in Theme::ALL {
            assert_readable(theme.foreground(), theme.background());
            let (bg, fg) = theme.selection();
            assert_readable(fg, bg);
            for slot in 0..=15 {
                let color = foreground(Color::Indexed(slot), default_bg, Flags::empty(), theme);
                assert_readable(color, theme.background());
            }
            for named in [
                NamedColor::Black,
                NamedColor::White,
                NamedColor::BrightWhite,
                NamedColor::Blue,
                NamedColor::Yellow,
                NamedColor::Foreground,
            ] {
                for flags in [Flags::empty(), Flags::BOLD] {
                    assert_readable(
                        foreground(Color::Named(named), default_bg, flags, theme),
                        theme.background(),
                    );
                }
            }
        }
        assert_ne!(MATCH, CURRENT_MATCH);
        for bg in [MATCH, CURRENT_MATCH] {
            assert_readable(crate::INK, bg);
        }
    }

    #[test]
    fn theme_preserves_explicit_color_pairs_inverse_and_true_color() {
        let default_bg = Color::Named(NamedColor::Background);
        for (theme, _) in Theme::ALL {
            for (slot, name) in [
                (0, NamedColor::Black),
                (7, NamedColor::White),
                (15, NamedColor::BrightWhite),
            ] {
                for fg in [Color::Indexed(slot), Color::Named(name)] {
                    let original = theme.ansi(slot as usize);
                    assert_eq!(
                        foreground(fg, Color::Indexed(4), Flags::empty(), theme),
                        original
                    );
                    assert_eq!(foreground(fg, default_bg, Flags::INVERSE, theme), original);
                }
            }
            let rgb = Color::Spec(Rgb {
                r: 4,
                g: 18,
                b: 255,
            });
            assert_eq!(
                foreground(rgb, default_bg, Flags::BOLD, theme),
                Color32::from_rgb(4, 18, 255)
            );
            assert_eq!(resolve(Color::Indexed(16), false, theme), Color32::BLACK);
            assert_eq!(resolve(Color::Indexed(231), false, theme), Color32::WHITE);
            assert_eq!(
                resolve(Color::Indexed(255), false, theme),
                Color32::from_gray(238)
            );
        }
    }

    #[test]
    fn split_input_and_ansi() {
        let mut t = Terminal::new((80, 24));
        for byte in "\x1b[31m中文\x1b[0m!".bytes() {
            t.feed(&[byte])
        }
        let row = &t.term.grid()[Line(0)];
        assert_eq!(row[Column(0)].c, '中');
        assert_eq!(row[Column(2)].c, '文');
        assert_eq!(row[Column(4)].c, '!');
        assert_eq!(row[Column(0)].fg, Color::Named(NamedColor::Red));
        assert_eq!(row[Column(4)].fg, Color::Named(NamedColor::Foreground));
    }
    #[test]
    fn alternate_screen_clear_cursor_and_resize() {
        let mut t = Terminal::new((100, 30));
        t.feed(b"prompt\x1b[?1049h\x1b[2J\x1b[Heditor\x1b[3;4H*\x1b[6n");
        assert_eq!(t.term.grid()[Line(2)][Column(3)].c, '*');
        assert_eq!(t.replies(&egui::Context::default()), b"\x1b[3;5R");
        t.feed(b"\x1b[?1049l");
        assert_eq!(t.term.grid()[Line(0)][Column(0)].c, 'p');
        t.feed(b"\rX");
        assert_eq!(t.term.grid()[Line(0)][Column(0)].c, 'X');
        t.resize((120, 34));
        t.feed(b"\x1b[2J\x1b[H\x1b[34;120H#");
        assert_eq!(t.term.grid()[Line(0)][Column(0)].c, ' ');
        assert_eq!(t.term.grid()[Line(33)][Column(119)].c, '#');
    }
    #[test]
    fn recovery_preserves_primary_history_but_resets_terminal_modes() {
        let mut t = Terminal::new((80, 4));
        t.feed(b"old\r\n1\r\n2\r\n3\r\nprompt\x1b[?1049heditor\x1b[?2004h\x1b[6n\x1b[");
        t.new_shell();
        t.feed(b"new");
        let text = t.contents();
        assert!(text.contains("old") && text.contains("prompt") && text.contains("new"));
        assert!(!text.contains("editor"));
        assert!(t.replies(&egui::Context::default()).is_empty());
        assert_eq!(t.insert("text"), b"text");
    }
    #[test]
    fn application_keys_and_paste() {
        assert_eq!(key_bytes(Key::C, Modifiers::CTRL, TermMode::empty()), [3]);
        assert_eq!(
            key_bytes(Key::Tab, Modifiers::NONE, TermMode::empty()),
            b"\t"
        );
        assert_eq!(
            key_bytes(Key::ArrowUp, Modifiers::NONE, TermMode::empty()),
            b"\x1b[A"
        );
        assert_eq!(
            key_bytes(Key::ArrowUp, Modifiers::NONE, TermMode::APP_CURSOR),
            b"\x1bOA"
        );
        assert_eq!(paste("a\r\nb", TermMode::empty()), b"a\rb");
        assert_eq!(
            paste("a\x1b[201~b", TermMode::BRACKETED_PASTE),
            b"\x1b[200~a[201~b\x1b[201~"
        );
    }
    #[test]
    fn clipboard_events_and_interrupt() {
        let ctx = egui::Context::default();
        let mut t = Terminal::new((80, 24));
        t.feed("中文 abc".as_bytes());
        let mut sel = Selection::new(
            SelectionType::Simple,
            Point::new(Line(0), Column(0)),
            Side::Left,
        );
        sel.update(Point::new(Line(0), Column(4)), Side::Left);
        t.term.selection = Some(sel);
        let input = egui::RawInput {
            events: vec![
                egui::Event::Copy,
                egui::Event::Copy,
                egui::Event::Paste("abc".into()),
                egui::Event::Ime(egui::ImeEvent::Commit("好".into())),
            ],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            if ui.ctx().current_pass_index() == 0 {
                assert_eq!(t.input(ui.ctx(), true), "\x03abc好".as_bytes());
            }
        });
        output.textures_delta.clear();
        assert!(
            output
                .platform_output
                .commands
                .iter()
                .any(|c| matches!(c,egui::OutputCommand::CopyText(s) if s=="中文"))
        );
    }

    #[test]
    fn selection_clear_palette_and_history_limit() {
        let mut t = Terminal::new((14, 3));
        t.feed(b"one\r\ntwo\r\nthree\r\nfour\r\nfive");
        t.select_all();
        let output = t.term.selection_to_string().unwrap();
        assert!(output.starts_with("one\n") && output.contains("five"));
        t.configure(&Preferences {
            history: 1,
            theme: Theme::Paper,
            ..Default::default()
        });
        assert_eq!(t.term.history_size(), 1);
        t.feed(b"\x1b]11;?\x07");
        let response = t.replies(&egui::Context::default());
        assert!(
            String::from_utf8(response)
                .unwrap()
                .contains("fbfb/fcfc/fcfc")
        );
        t.clear();
        assert_eq!(t.term.grid()[Line(0)][Column(0)].c, ' ');
        assert_eq!(t.term.history_size(), 1);
        assert!(t.term.selection.is_none());
        t.term.scroll_display(Scroll::Top);
        assert_eq!(t.insert("df -h"), b"df -h");
        assert_eq!(t.term.grid().display_offset(), 0);
        t.feed(b"\x1b[?2004h");
        assert_eq!(t.insert("df -h"), b"\x1b[200~df -h\x1b[201~");
    }

    #[test]
    fn multiline_confirmation_sends_preview_once() {
        let mut terminal = Terminal::new((80, 24));
        terminal.pending_paste = Some(Preview::new("一\r\n二\r".into()));
        let preview = terminal.pending_paste.as_ref().unwrap();
        assert_eq!(
            [preview.line(0), preview.line(1), preview.line(2)],
            ["一", "二", ""]
        );
        let ctx = egui::Context::default();
        let mut sent = Vec::new();
        let mut frame = |events| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1080., 700.))),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                sent.extend(terminal.confirm_paste(ui.ctx(), "test"));
            });
            output.textures_delta.clear();
            output
        };
        frame(vec![]);
        let out = frame(vec![]);
        let pos = out
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(t) if t.galley.text() == "确认粘贴" => {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            })
            .unwrap();
        for pressed in [true, false] {
            frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    pressed,
                    button: egui::PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        assert_eq!(sent, "一\r二\r".as_bytes());
        assert!(terminal.pending_paste.is_none());
    }
}
