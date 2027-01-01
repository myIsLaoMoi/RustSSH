use super::*;
use alacritty_terminal::{
    index::{Boundary, Direction},
    term::search::{Match, RegexIter, RegexSearch},
};

#[derive(Default)]
pub(super) struct Find {
    query: String,
    regex: Option<RegexSearch>,
    current: Option<Match>,
    focus: bool,
    missed: bool,
}

impl Find {
    fn update(&mut self, term: &mut Term<Replies>) {
        self.current = None;
        self.missed = false;
        self.regex = if self.query.is_empty() {
            None
        } else {
            RegexSearch::new(&regex_syntax::escape(&self.query)).ok()
        };
        self.jump(term, Direction::Left);
    }
    fn jump(&mut self, term: &mut Term<Replies>, dir: Direction) {
        let Some(regex) = &mut self.regex else { return };
        let bottom = term.bottommost_line() - term.grid().display_offset();
        let origin = match (&self.current, dir) {
            (Some(m), Direction::Left) => m.start().sub(term, Boundary::None, 1),
            (Some(m), Direction::Right) => m.end().add(term, Boundary::None, 1),
            (None, Direction::Left) => Point::new(bottom, term.last_column()),
            (None, Direction::Right) => {
                Point::new(Line(-(term.grid().display_offset() as i32)), Column(0))
            }
        };
        self.current = term.search_next(regex, origin, dir, dir.opposite(), None);
        self.missed = self.current.is_none();
        if let Some(m) = &self.current {
            term.scroll_to_point(*m.end());
            term.scroll_to_point(*m.start());
        }
    }
    pub(super) fn invalidate(&mut self) {
        self.current = None;
        self.missed = false;
    }
    pub(super) fn visible(&mut self, term: &Term<Replies>) -> Vec<Match> {
        let Some(regex) = &mut self.regex else {
            return vec![];
        };
        let offset = term.grid().display_offset();
        let top = Point::new(Line(-(offset as i32)), Column(0));
        let bottom = Point::new(term.bottommost_line() - offset, term.last_column());
        // Include wrapped text on either side of the viewport, never scan the entire history to paint.
        let padding = self.query.chars().count() * 2;
        RegexIter::new(
            top.sub(term, Boundary::Grid, padding),
            bottom.add(term, Boundary::Grid, padding),
            Direction::Right,
            term,
            regex,
        )
        .collect()
    }
    pub(super) fn active(&self, range: &Match) -> bool {
        self.current.as_ref() == Some(range)
    }
}

pub fn search_id(id: u64) -> egui::Id {
    egui::Id::unique(("terminal-find", id))
}

impl Terminal {
    pub fn open_search(&mut self) {
        self.find.get_or_insert_with(Default::default).focus = true;
    }
    pub fn search_bar(&mut self, ui: &mut Ui, id: u64, allow: bool) {
        let Some(find) = &mut self.find else { return };
        let mut close = false;
        egui::Panel::top(("find", id))
            .frame(
                egui::Frame::NONE
                    .fill(crate::palette::SURFACE)
                    .inner_margin(5),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.;
                    if ui.available_width() > 475. {
                        let (r, _) = ui.allocate_exact_size(vec2(22., 22.), egui::Sense::hover());
                        crate::widgets::Icon::Search.paint(
                            ui.painter(),
                            r.center(),
                            16.,
                            crate::BLUE,
                        );
                    }
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut find.query)
                            .id(search_id(id))
                            .hint_text("搜索终端输出")
                            .char_limit(256)
                            .desired_width((ui.available_width() - 224.).clamp(65., 330.)),
                    );
                    let editing = r.has_focus() || r.lost_focus();
                    let (enter, shift, esc) = ui.input(|i| {
                        (
                            i.key_pressed(Key::Enter),
                            i.modifiers.shift,
                            i.key_pressed(Key::Escape),
                        )
                    });
                    let prev = ui.button("上一处").on_hover_text("Shift+Enter").clicked();
                    let next = ui.button("下一处").on_hover_text("Enter").clicked();
                    close = ui.button("×").on_hover_text("关闭搜索").clicked()
                        || (allow && esc && editing);
                    let navigate = prev || next || (allow && editing && enter);
                    if r.changed() {
                        find.update(&mut self.term);
                    } else if navigate {
                        find.jump(
                            &mut self.term,
                            if prev || (!next && shift) {
                                Direction::Left
                            } else {
                                Direction::Right
                            },
                        );
                    }
                    if find.focus || navigate {
                        r.request_focus();
                        find.focus = false;
                    }
                    if close {
                        r.surrender_focus();
                    }
                    if find.missed {
                        ui.colored_label(crate::RED, "无匹配");
                    } else if find.regex.is_none() && !find.query.is_empty() {
                        ui.colored_label(crate::RED, "请缩短关键词");
                    }
                });
            });
        if close {
            self.find = None;
            ui.ctx().request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn literal_history_wrap_and_cycle() {
        let mut t = Terminal::new((10, 3));
        t.feed("xx[a].\r\nline 2\r\nline 3\r\n12345678[a].".as_bytes());
        let mut find = Find {
            query: "[a].".into(),
            ..Default::default()
        };
        find.update(&mut t.term);
        let last = find.current.clone().unwrap();
        assert!(last.start().line < last.end().line);
        find.jump(&mut t.term, Direction::Left);
        assert!(t.term.grid().display_offset() > 0);
        assert_eq!(find.current.as_ref().unwrap().start().column, Column(2));
        find.jump(&mut t.term, Direction::Right);
        assert_eq!(find.current, Some(last));
        find.jump(&mut t.term, Direction::Right);
        assert_eq!(find.current.as_ref().unwrap().start().column, Column(2));
    }
    #[test]
    fn chinese_search_and_reset() {
        let mut t = Terminal::new((18, 4));
        t.feed("中文 你好 中文".as_bytes());
        let mut find = Find {
            query: "中文".into(),
            ..Default::default()
        };
        find.update(&mut t.term);
        let visible = find.visible(&t.term);
        assert_eq!(visible.len(), 2);
        assert!(find.active(&visible[1]));
        find.query = "找不到".into();
        find.update(&mut t.term);
        assert!(find.missed);
        find.query.clear();
        find.update(&mut t.term);
        assert!(find.regex.is_none() && !find.missed);
    }
}
