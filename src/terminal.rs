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
use eframe::egui::{self, Align2, Color32, FontId, Key, Modifiers, Rect, Ui, vec2};
use std::{cell::RefCell, rc::Rc, time::Instant};
pub const BG: Color32 = Color32::from_rgb(18, 25, 37);
const FG: Color32 = Color32::from_rgb(220, 229, 240);

#[derive(Clone, Default)]
struct Replies(Rc<RefCell<Vec<u8>>>);
impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        // Never grant the remote shell clipboard access.
        let reply = match event {
            Event::PtyWrite(text) => text,
            Event::ColorRequest(index, respond) => {
                let [r, g, b, _] = palette(index).to_array();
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

pub struct Terminal {
    term: Term<Replies>,
    parser: Processor,
    replies: Replies,
    pub size: Size,
    composition: String,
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
        }
    }
    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }
    pub fn replies(&mut self, ctx: &egui::Context) -> Vec<u8> {
        if let Some(end) = self.parser.sync_timeout().sync_timeout() {
            if end <= Instant::now() {
                self.parser.stop_sync(&mut self.term)
            } else {
                ctx.request_repaint_after(end.saturating_duration_since(Instant::now()))
            }
        }
        self.replies.0.take()
    }
    pub fn resize(&mut self, size: Size) {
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
                egui::Event::Paste(text) => bytes.extend(paste(&text, mode)),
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
    pub fn draw(&mut self, ui: &mut Ui, rect: Rect, cell: egui::Vec2, font: FontId, live: bool) {
        let response = ui
            .interact(
                rect,
                ui.scope_id().with("screen"),
                egui::Sense::click_and_drag(),
            )
            .on_hover_cursor(egui::CursorIcon::Text);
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
            let mut fg = resolve(c.fg, flags.contains(Flags::BOLD));
            let mut bg = resolve(c.bg, false);
            if flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg)
            }
            if view.selection.is_some_and(|s| s.contains(item.point)) {
                bg = Color32::from_rgb(48, 88, 140);
                fg = Color32::WHITE
            }
            let mut size = cell;
            if flags.contains(Flags::WIDE_CHAR) {
                size.x *= 2.;
            }
            let area = Rect::from_min_size(pos(item.point), size);
            if bg != BG {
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
                painter.rect_filled(Rect::from_min_size(cursor.min, vec2(2., cell.y)), 0., FG);
                if !self.composition.is_empty() {
                    painter.text(
                        cursor.left_center(),
                        Align2::LEFT_CENTER,
                        &self.composition,
                        font,
                        Color32::LIGHT_BLUE,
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
    }
}

fn dimensions((cols, rows): Size) -> TermSize {
    TermSize::new(cols as usize, rows as usize)
}

fn paste(s: &str, mode: TermMode) -> Vec<u8> {
    let text = s.replace("\r\n", "\n").replace(['\x1b', '\0'], "");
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

fn resolve(c: Color, bold: bool) -> Color32 {
    match c {
        Color::Spec(rgb) => Color32::from_rgb(rgb.r, rgb.g, rgb.b),
        Color::Indexed(n) => palette(n as usize),
        Color::Named(n) if bold && (n as usize) < 8 => palette(n.to_bright() as usize),
        Color::Named(n) => palette(n as usize),
    }
}
fn palette(i: usize) -> Color32 {
    const BASIC: [u32; 16] = [
        0x161d29, 0xf47883, 0x88d79c, 0xeac474, 0x73adff, 0xc79bef, 0x65cfd3, 0xd4ddea, 0x748195,
        0xff9299, 0xa2efae, 0xffdc87, 0x91c5ff, 0xe1b7ff, 0x88edef, 0xffffff,
    ];
    match i {
        0..=15 => {
            let [_, r, g, b] = BASIC[i].to_be_bytes();
            Color32::from_rgb(r, g, b)
        }
        16..=231 => {
            let v = i - 16;
            let part = |n: usize| [0, 95, 135, 175, 215, 255][n % 6];
            Color32::from_rgb(part(v / 36), part(v / 6), part(v))
        }
        232..=255 => Color32::from_gray(8 + 10 * (i - 232) as u8),
        n if n == NamedColor::Background as usize => BG,
        259..=266 => palette(i - 259).gamma_multiply(0.7),
        _ => FG,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
