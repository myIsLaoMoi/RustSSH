use super::*;
use crate::{
    palette::{self, AMBER, BORDER, MUTED, SURFACE},
    widgets::{self, Icon, tool},
};
use std::ops::Range;

#[cfg(test)]
mod tests;

const ROW_HEIGHT: f32 = 25.;

pub fn list_id(tab: u64) -> egui::Id {
    egui::Id::unique(("remote-list", tab))
}

// Keep the original selection intact until release. Only visible rows need painting.
pub(super) struct Marquee {
    start: egui::Vec2,
    append: bool,
    range: Option<Range<usize>>,
}

impl Panel {
    /// Consume file shortcuts before the terminal can forward them to the shell.
    pub fn file_keys(&mut self, ctx: &egui::Context, tab: u64) {
        if !self.visible || self.pending() || !ctx.input(|i| i.focused) {
            return;
        }
        if self.marquee.is_some() && ctx.input_mut(|i| i.consume_key(i.modifiers, Key::Escape)) {
            self.marquee = None;
            ctx.memory_mut(|m| m.request_focus(list_id(tab)));
            return;
        }
        if !ctx.memory(|m| m.has_focus(list_id(tab))) {
            return;
        }
        let mut all = false;
        let mut delete = false;
        ctx.input_mut(|i| {
            i.events.retain(|event| {
                let egui::Event::Key {
                    key,
                    modifiers,
                    pressed: true,
                    repeat,
                    ..
                } = event
                else {
                    return true;
                };
                match key {
                    Key::A if modifiers.matches_exact(egui::Modifiers::CTRL) => all |= !repeat,
                    Key::Delete if modifiers.is_none() => delete |= !repeat,
                    _ => return true,
                }
                false
            });
        });
        if self.busy || self.marquee.is_some() {
            return;
        }
        if all {
            self.removal_summary.clear();
            self.selected = self
                .rows
                .iter()
                .map(|&i| self.entries[i].name.clone())
                .collect();
            self.anchor = self.rows.len().checked_sub(1);
        }
        if delete && !self.selected.is_empty() {
            self.action(ctx, Act::Remove(RemoveMode::Plain));
        }
    }

    fn selection_count(&self) -> usize {
        if let Some(Marquee {
            range: Some(range),
            append,
            ..
        }) = &self.marquee
        {
            if *append {
                return self.selected.len()
                    + self.rows[range.clone()]
                        .iter()
                        .filter(|&&i| !self.selected.contains(&self.entries[i].name))
                        .count();
            }
            return range.len();
        }
        self.selected.len()
    }

    fn drag_selection(&mut self, ui: &Ui, bounds: Rect, top: egui::Pos2, blank: bool) {
        let (pointer, pressed, released, down, ctrl, active) = ui.input(|i| {
            (
                i.pointer.interact_pos(),
                i.pointer.primary_pressed(),
                i.pointer.primary_released(),
                i.pointer.primary_down(),
                i.modifiers.ctrl,
                i.focused,
            )
        });
        if !ui.is_enabled()
            || !bounds.is_positive()
            || !active
            || self.pending()
            || egui::Popup::is_any_open(ui.ctx())
        {
            self.marquee = None;
            return;
        }
        let Some(pointer) = pointer.filter(|_| down || released) else {
            self.marquee = None;
            return;
        };
        if pressed && blank && bounds.contains(pointer) {
            self.marquee = Some(Marquee {
                start: pointer - top,
                append: ctrl,
                range: None,
            });
        }
        let Some(drag) = &mut self.marquee else {
            return;
        };
        let origin = top + drag.start;
        let end = bounds.clamp(pointer);
        if drag.range.is_some() || origin.distance(pointer) >= 4. {
            let y = (end.y - top.y).max(0.);
            let first = (drag.start.y.min(y) / ROW_HEIGHT).floor() as usize;
            let last = (drag.start.y.max(y) / ROW_HEIGHT).floor() as usize;
            let range = first.min(self.rows.len())..(last + 1).min(self.rows.len());
            if drag.range.as_ref() != Some(&range) {
                drag.range = Some(range);
                ui.ctx().request_repaint();
            }
            if !released {
                let rect = Rect::from_two_pos(origin, end);
                ui.painter_at(bounds).rect(
                    rect,
                    0.,
                    palette::ACCENT.gamma_multiply(0.14),
                    (1., palette::ACCENT),
                    egui::StrokeKind::Inside,
                );
                // Scroll by elapsed time, keeping the origin fixed in content coordinates.
                let edge = 22_f32.min(bounds.height() * 0.25);
                let speed = (pointer.y - bounds.bottom() + edge).max(0.)
                    - (bounds.top() + edge - pointer.y).max(0.);
                let delta = speed.clamp(-edge, edge) * 26. * ui.input(|i| i.stable_dt.min(0.05));
                let bottom = top.y + self.rows.len() as f32 * ROW_HEIGHT;
                if (delta > 0. && bottom > bounds.bottom()) || (delta < 0. && top.y < bounds.top())
                {
                    ui.scroll_with_delta(vec2(0., -delta));
                    ui.ctx().request_repaint();
                }
            }
        }
        if released {
            if !drag.append {
                self.selected.clear();
                self.anchor = None;
            }
            if let Some(range) = drag.range.take().filter(|r| !r.is_empty()) {
                self.anchor = Some(if end.y < origin.y {
                    range.start
                } else {
                    range.end - 1
                });
                self.selected.extend(
                    self.rows[range]
                        .iter()
                        .map(|&i| self.entries[i].name.clone()),
                );
            }
            self.marquee = None;
            ui.ctx().request_repaint();
        }
    }

    fn remove_menu(&self, ui: &mut Ui, act: &mut Option<Act>) {
        ui.separator();
        let has_dir = self.rows[..self.directories]
            .iter()
            .any(|&i| self.selected.contains(&self.entries[i].name));
        for (title, mode) in [
            ("删除", RemoveMode::Plain),
            ("递归删除（包含目录内容）", RemoveMode::Recursive),
        ] {
            if mode == RemoveMode::Recursive && !has_dir {
                continue;
            }
            let mut button = Button::new(RichText::new(title).color(RED));
            if mode == RemoveMode::Plain {
                button = button.shortcut_text("Delete");
            }
            if ui.add_enabled(!self.selected.is_empty(), button).clicked() {
                *act = Some(Act::Remove(mode));
                ui.close();
            }
        }
    }

    fn table(&mut self, ui: &mut Ui, id: u64, act: &mut Option<Act>) {
        if self.rows.is_empty() {
            empty(
                ui,
                Icon::Folder,
                if self.busy {
                    "正在读取目录…"
                } else if self.dir.is_empty() {
                    "未能读取远程目录，请刷新重试"
                } else if self.entries.is_empty() {
                    "此目录为空"
                } else {
                    "此目录只包含隐藏项"
                },
            );
            return;
        }
        let list = ui.interact(
            ui.available_rect_before_wrap(),
            list_id(id),
            Sense::click_and_drag(),
        );
        let mut blank = list.is_pointer_button_down_on() || list.clicked();
        let mut hit = blank;
        ScrollArea::vertical()
            .id_salt(("list", &self.dir))
            .animated(false)
            .auto_shrink([false, false])
            .min_scrolled_height(20.)
            .show_rows(ui, ROW_HEIGHT, self.rows.len(), |ui, range| {
                let top = ui.max_rect().left_top() - vec2(0., range.start as f32 * ROW_HEIGHT);
                let rows = &self.rows;
                for i in range {
                    let e = &self.entries[rows[i]];
                    let mut selected = self.selected.contains(&e.name);
                    if let Some(Marquee {
                        range: Some(range),
                        append,
                        ..
                    }) = &self.marquee
                    {
                        selected = range.contains(&i) || (*append && selected);
                    }
                    let (mut r, on_item) = columns(ui, Some(e), selected);
                    if r.is_pointer_button_down_on() || r.clicked() || r.secondary_clicked() {
                        hit = true;
                        blank = !on_item;
                    }
                    if on_item && self.marquee.is_none() {
                        r = r.on_hover_text(&e.name);
                    }
                    let primary =
                        on_item && self.marquee.is_none() && (r.clicked() || r.double_clicked());
                    if primary || (r.secondary_clicked() && !selected) {
                        let modifiers = ui.input(|input| input.modifiers);
                        if modifiers.shift
                            && let Some(a) = self.anchor.filter(|a| *a < rows.len())
                        {
                            self.selected.clear();
                            for item in &rows[a.min(i)..=a.max(i)] {
                                self.selected.insert(self.entries[*item].name.clone());
                            }
                        } else {
                            if !modifiers.ctrl || r.double_clicked() || r.secondary_clicked() {
                                self.selected.clear();
                            }
                            if !self.selected.insert(e.name.clone()) {
                                self.selected.remove(&e.name);
                            }
                            self.anchor = Some(i);
                        }
                    }
                    if primary && r.double_clicked() {
                        self.selected.clear();
                        self.selected.insert(e.name.clone());
                        *act = Some(if e.attr.is_dir() || e.attr.is_symlink() {
                            Act::Enter
                        } else if image_name(&e.name) {
                            Act::Preview
                        } else {
                            Act::Edit
                        });
                    }
                    r.context_menu(|ui| {
                        let one = self.selected.len() == 1;
                        for (title, a, enabled) in [
                            (
                                "打开目录",
                                Act::Enter,
                                one && (e.attr.is_dir() || e.attr.is_symlink()),
                            ),
                            ("下载", Act::Download, self.picker.is_none()),
                            ("编辑并自动回传", Act::Edit, one && e.attr.is_regular()),
                            (
                                "预览图片",
                                Act::Preview,
                                one && e.attr.is_regular() && image_name(&e.name),
                            ),
                            ("复制完整路径", Act::Copy, true),
                            ("重命名", Act::Rename, one),
                            ("修改权限", Act::Mode, one && !e.attr.is_symlink()),
                        ] {
                            if ui.add_enabled(enabled, Button::new(title)).clicked() {
                                *act = Some(a);
                                ui.close();
                            }
                        }
                        self.remove_menu(ui, act);
                    });
                }
                self.drag_selection(ui, list.interact_rect, top, blank);
            });
        if hit && ui.input(|i| i.pointer.any_pressed() || i.pointer.any_click()) {
            list.request_focus();
            self.removal_summary.clear();
        }
    }

    pub fn status(&mut self, ui: &mut Ui, queue: bool) {
        ui.spacing_mut().item_spacing.x = 6.;
        let label = if let Some(stop) = &self.stop_removal {
            if stop.load(Ordering::Relaxed) {
                RichText::new("正在取消删除…").color(QUIET)
            } else {
                if ui
                    .small_button("取消删除")
                    .on_hover_text("停止后续操作，已删除内容无法恢复")
                    .clicked()
                {
                    stop.store(true, Ordering::Relaxed);
                }
                RichText::new(&self.message).color(QUIET)
            }
        } else if !self.issue.is_empty() {
            if ui.small_button("×").on_hover_text("清除提示").clicked() {
                self.issue.clear();
            }
            RichText::new(&self.issue).color(RED)
        } else if queue {
            RichText::new(format!("共 {} 项任务", self.tasks.len())).color(QUIET)
        } else if !self.message.is_empty() {
            RichText::new(&self.message).color(QUIET)
        } else if !self.removal_summary.is_empty() {
            RichText::new(&self.removal_summary).color(palette::SUCCESS)
        } else if self.dir.is_empty() {
            RichText::new("SFTP").color(QUIET)
        } else {
            RichText::new(format!(
                "SFTP   ·   {} 项   ·   已选 {}",
                self.rows.len(),
                self.selection_count()
            ))
            .color(QUIET)
        };
        let resp = ui.add(egui::Label::new(label.size(12.)).truncate());
        if self.stop_removal.is_some() {
            resp.on_hover_text(&self.message);
        } else if !self.issue.is_empty() {
            resp.on_hover_text(&self.issue);
        } else if !queue {
            resp.on_hover_text(
                "拖动空白处框选 · Ctrl / Shift 多选 · Ctrl+A 全选 · Delete 删除 · 支持拖入本地文件",
            );
        }
    }
}

pub fn browser(ui: &mut Ui, id: u64, mut panel: Option<&mut Panel>) {
    ui.spacing_mut().item_spacing = vec2(0., 0.);
    let mut act = None;
    let busy = panel.as_ref().is_some_and(|p| p.busy);
    let ready = panel.as_ref().is_some_and(|p| !p.dir.is_empty());
    Frame::NONE
        .fill(SURFACE)
        .inner_margin(Margin::symmetric(6, 3))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.add_enabled_ui(panel.is_some() && !busy, |ui| {
                toolbar(ui, id, panel.as_deref_mut(), &mut act)
            });
        });
    widgets::rule(ui);
    let area = ui.available_rect_before_wrap();
    let mut files = area;
    if area.width() >= 705. {
        let width = (area.width() * 0.21).clamp(146., 222.);
        let tree = Rect::from_min_size(area.min, vec2(width, area.height()));
        let mut sub = ui.new_child(egui::UiBuilder::new().max_rect(tree).id_salt(("tree", id)));
        sub.shrink_clip_rect(tree);
        let target = directory_tree(&mut sub, panel.as_deref_mut(), !busy && ready);
        if let (Some(path), Some(p)) = (target, panel.as_deref_mut()) {
            p.go(path);
        }
        ui.painter()
            .vline(tree.right(), tree.y_range(), (1., BORDER));
        files.min.x = tree.right() + 1.;
    }
    let mut body = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(files)
            .id_salt(("files", id)),
    );
    body.shrink_clip_rect(files);
    columns(&mut body, None, false);
    widgets::rule(&mut body);
    if let Some(p) = panel {
        if p.rows.is_empty() {
            p.table(&mut body, id, &mut act);
        } else {
            body.add_enabled_ui(!busy && ready, |ui| p.table(ui, id, &mut act));
        }
        if let Some(a) = act {
            p.action(ui.ctx(), a);
        }
    } else {
        empty(&mut body, Icon::Folder, "连接后可浏览和传输文件");
    }
    ui.expand_to_include_rect(area);
}

fn toolbar(ui: &mut Ui, id: u64, mut panel: Option<&mut Panel>, act: &mut Option<Act>) {
    let full = ui.available_width() >= 788.;
    let wide = ui.available_width() >= 970.;
    let ready = panel.as_ref().is_some_and(|p| !p.dir.is_empty());
    let mut empty_path = String::new();
    ui.spacing_mut().item_spacing.x = 2.;
    ui.horizontal(|ui| {
        if tool(ui, Icon::Home, "", false, "主目录").clicked()
            && let Some(p) = panel.as_deref_mut()
        {
            p.go(".".into());
        }
        if ui
            .add_enabled(ready, |ui: &mut Ui| {
                tool(ui, Icon::Up, "", false, "上一级目录")
            })
            .clicked()
            && let Some(p) = panel.as_deref_mut()
        {
            p.go(parent(&p.dir).to_owned());
        }
        if tool(ui, Icon::Refresh, "", false, "刷新目录").clicked()
            && let Some(p) = panel.as_deref_mut()
        {
            p.refresh();
        }
        ui.add_space(4.);
        let suffix = if wide {
            493.
        } else if full {
            432.
        } else {
            344.
        };
        let width = (ui.available_width() - suffix).max(110.);
        let path = panel
            .as_deref_mut()
            .map_or(&mut empty_path, |p| &mut p.path);
        let response = ui.add(
            TextEdit::singleline(path)
                .id(egui::Id::unique(("remote-path", id)))
                .hint_text("远程路径")
                .desired_width(width)
                .margin(Margin::symmetric(7, 4)),
        );
        if (tool(ui, Icon::Arrow, "", false, "转到路径  Enter").clicked()
            || (response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))))
            && ui.is_enabled()
            && let Some(p) = panel.as_deref_mut()
        {
            let path = if p.path.starts_with('/') || p.dir.is_empty() {
                p.path.clone()
            } else {
                child(&p.dir, &p.path)
            };
            p.go(path);
        }
        widgets::divider(ui);
        let n = panel.as_ref().map_or(0, |p| p.selected.len());
        let picker = panel.as_ref().is_some_and(|p| p.picker.is_none());
        for (icon, label, a, enabled) in [
            (Icon::Upload, "上传", Act::Upload, picker),
            (Icon::Download, "下载", Act::Download, n > 0 && picker),
            (Icon::NewFolder, "新建目录", Act::Folder, true),
            (Icon::Document, "新建文件", Act::Create, true),
        ] {
            let text = if (full && matches!(a, Act::Upload | Act::Download))
                || (wide && a == Act::Folder)
            {
                label
            } else {
                ""
            };
            let button = ui.add_enabled(enabled && ready, |ui: &mut Ui| {
                tool(ui, icon, text, false, label)
            });
            if button.on_disabled_hover_text(label).clicked() {
                *act = Some(a);
            }
        }
        let menu = tool(ui, Icon::More, "", false, "更多文件操作");
        if let Some(p) = panel.as_deref_mut() {
            egui::Popup::menu(&menu).show(|ui| {
                let image = p
                    .selected
                    .iter()
                    .next()
                    .is_some_and(|name| image_name(name));
                for (label, a, ok) in [
                    ("重命名", Act::Rename, n == 1),
                    ("权限", Act::Mode, n == 1),
                    ("编辑", Act::Edit, n == 1),
                    ("预览图片", Act::Preview, n == 1 && image),
                    ("复制完整路径", Act::Copy, n > 0),
                ] {
                    if ui.add_enabled(ready && ok, Button::new(label)).clicked() {
                        *act = Some(a);
                        ui.close();
                    }
                }
                p.remove_menu(ui, act);
            });
        }
        widgets::divider(ui);
        ui.menu_button("目录联动", |ui| {
            let Some(p) = panel.as_deref_mut() else {
                return;
            };
            if ui.checkbox(&mut p.follow, "跟随终端 OSC 7").changed() {
                p.tracker = Default::default();
                p.next_dir = None;
            }
            if ui.button("读取终端目录").clicked() {
                *act = Some(Act::Query);
                ui.close();
            }
            if ui
                .add_enabled(ready, Button::new("终端切到此目录"))
                .clicked()
            {
                *act = Some(Act::Cd);
                ui.close();
            }
            ui.separator();
            if ui
                .add_enabled(p.running() == 0, Button::new("重开 SFTP 通道"))
                .clicked()
            {
                *act = Some(Act::Reset);
                ui.close();
            }
        });
        ui.add_space(5.);
        let mut hidden = panel.as_ref().is_some_and(|p| p.hidden);
        if ui.checkbox(&mut hidden, "隐藏项").changed()
            && let Some(p) = panel
        {
            p.hidden = hidden;
            p.index_rows();
            if !hidden {
                p.selected.retain(|n| !n.starts_with('.'));
            }
        }
    });
}

fn directory_tree(ui: &mut Ui, mut panel: Option<&mut Panel>, ready: bool) -> Option<String> {
    let area = ui.max_rect();
    ui.painter().rect_filled(area, 0., SURFACE);
    let (title, _) = ui.allocate_exact_size(vec2(ui.available_width(), 25.), Sense::hover());
    ui.painter().rect_filled(title, 0., LIGHT);
    ui.painter().text(
        title.left_center() + vec2(12., 0.),
        Align2::LEFT_CENTER,
        "目录",
        FontId::proportional(12.),
        QUIET,
    );
    widgets::rule(ui);
    ui.add_space(3.);
    let mut target = None;
    let row = |ui: &mut Ui, icon: Icon, name: &str, depth: usize, current: bool| {
        let (r, resp) = ui.allocate_exact_size(
            vec2(ui.available_width(), 25.),
            if ready {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let p = ui.painter_at(r);
        widgets::row_background(
            &p,
            r,
            current,
            ready && (resp.hovered() || resp.has_focus()),
        );
        let x = 12. + depth.min(5) as f32 * 12.;
        if depth > 0 {
            p.vline(r.left() + x - 7., r.y_range().shrink(2.), (1., BORDER));
        }
        let icon = if ready && matches!(icon, Icon::Folder) {
            Icon::Directory
        } else {
            icon
        };
        icon.paint(
            &p,
            r.left_center() + vec2(x + 8., 0.),
            16.,
            if !ready {
                MUTED
            } else if matches!(icon, Icon::Home) {
                BLUE
            } else {
                AMBER
            },
        );
        widgets::text_cell(
            ui,
            Rect::from_min_max(
                r.left_top() + vec2(x + 23., 0.),
                r.right_bottom() - vec2(6., 0.),
            ),
            name,
            13.,
            if !ready {
                MUTED
            } else if current {
                BLUE
            } else {
                INK
            },
        );
        resp.on_hover_text(name).clicked()
    };
    let reveal = panel
        .as_deref_mut()
        .is_some_and(|p| std::mem::take(&mut p.reveal_directory));
    let panel = panel.as_deref();
    let dir = panel.map_or("", |p| p.dir.as_str());
    let mut ancestors = Vec::new();
    let mut start = 0;
    for part in dir.split_inclusive('/') {
        start += part.len();
        let name = part.trim_end_matches('/');
        if !name.is_empty() {
            ancestors.push((name, dir[..start].trim_end_matches('/')));
        }
    }
    let children = panel.map_or(0, |p| p.directories);
    let count = 2 + ancestors.len() + children;
    let mut tree = ScrollArea::vertical().id_salt("tree");
    if reveal {
        // On navigation, bring the active folder and its first child into view.
        let rows = (ui.available_height() / 25.).floor().max(1.) as usize;
        let visible = 2 + ancestors.len() + usize::from(children > 0 && rows > 1);
        tree = tree.vertical_scroll_offset(visible.saturating_sub(rows) as f32 * 25.);
    }
    tree.min_scrolled_height(18.)
        .auto_shrink([false, false])
        .show_rows(ui, 25., count, |ui, rows| {
            for i in rows {
                if i == 0 {
                    if row(ui, Icon::Home, "主目录", 0, false) {
                        target = Some(".".to_owned());
                    }
                } else if i == 1 {
                    if row(ui, Icon::Folder, "根目录  /", 0, dir == "/") {
                        target = Some("/".to_owned());
                    }
                } else if let Some(&(name, path)) = ancestors.get(i - 2) {
                    if row(ui, Icon::Folder, name, i - 1, i == ancestors.len() + 1) {
                        target = Some(path.to_owned());
                    }
                } else if let Some(p) = panel {
                    // Children come from this listing only, with no recursive SFTP reads.
                    let e = &p.entries[p.rows[i - 2 - ancestors.len()]];
                    if row(ui, Icon::Folder, &e.name, ancestors.len() + 1, false) {
                        target = Some(child(dir, &e.name));
                    }
                }
            }
        });
    target
}

fn columns(ui: &mut Ui, row: Option<&Entry>, selected: bool) -> (egui::Response, bool) {
    let (r, resp) = ui.allocate_exact_size(
        vec2(ui.available_width(), ROW_HEIGHT),
        if row.is_some() {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        },
    );
    let p = ui.painter_at(r);
    let header = row.is_none();
    if header {
        p.rect_filled(r, 0., LIGHT);
    } else {
        widgets::row_background(&p, r, selected, resp.hovered() || resp.has_focus());
    }
    let (name, kind, size, mode, time) = match row {
        None => (
            "名称",
            "类型",
            "大小".into(),
            "权限".into(),
            "修改时间 (UTC)".into(),
        ),
        Some(e) => {
            let dir = e.attr.is_dir();
            let (icon, color) = if dir {
                (Icon::Directory, AMBER)
            } else {
                (Icon::Document, if selected { BLUE } else { MUTED })
            };
            icon.paint(&p, r.left_center() + vec2(18., 0.), 16., color);
            (
                e.name.as_str(),
                e.kind(),
                if dir {
                    "—".into()
                } else {
                    e.attr.size.map(bytes).unwrap_or_else(|| "—".into())
                },
                e.attr
                    .permissions
                    .map_or_else(|| "—".into(), |v| format!("{:03o}", v & 0o7777)),
                timestamp(e.attr.mtime),
            )
        }
    };
    let w = r.width();
    let pointer = ui
        .input(|i| i.pointer.interact_pos())
        .filter(|p| r.contains(*p));
    let mut on_item = pointer.is_some_and(|p| (8.0..32.).contains(&(p.x - r.left())));
    let name_color = if selected { BLUE } else { INK };
    for (x, end, text, color) in [
        (if header { 12. } else { 32. }, w - 372., name, name_color),
        (w - 365., w - 278., size.as_str(), QUIET),
        (w - 271., w - 212., kind, QUIET),
        (w - 205., w - 145., mode.as_str(), QUIET),
        (w - 138., w, time.as_str(), QUIET),
    ] {
        if header && x > 12. {
            p.vline(r.left() + x - 8., r.y_range().shrink(6.), (1., BORDER));
        }
        let clip = Rect::from_min_max(r.left_top() + vec2(x, 0.), r.left_bottom() + vec2(end, 0.));
        let occupied = widgets::text_cell(
            ui,
            clip,
            text,
            if header { 12. } else { 13. },
            if header { QUIET } else { color },
        );
        on_item |= pointer.is_some_and(|p| occupied.contains(p));
    }
    (resp, on_item)
}

fn empty(ui: &mut Ui, icon: Icon, label: &str) {
    let r = ui.available_rect_before_wrap();
    let p = ui.painter_at(r);
    let center = r.center();
    let tall = r.height() > 76.;
    if tall {
        let icon_pos = center - vec2(0., 11.);
        p.circle_filled(icon_pos, 20., palette::HOVER);
        icon.paint(&p, icon_pos, 24., BLUE);
    }
    p.text(
        center + vec2(0., if tall { 18. } else { 0. }),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(13.),
        QUIET,
    );
}

pub fn empty_queue(ui: &mut Ui) {
    empty(ui, Icon::Transfer, "暂无传输任务");
}
