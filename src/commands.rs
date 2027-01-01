use crate::{
    Action, BLUE, INK, QUIET, RED, Store, danger, dialog, dialog_actions, palette, primary,
    widgets::{self, Icon},
};
use anyhow::{Result, ensure};
use eframe::egui::{
    self, Align, Align2, Button, FontId, Layout, RichText, ScrollArea, Sense, TextEdit, Ui, vec2,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Command {
    pub name: String,
    pub text: String,
    pub group: String,
    pub note: String,
    pub favorite: bool,
}

impl Command {
    pub fn validate(&self) -> Result<()> {
        ensure!(!self.name.trim().is_empty(), "请填写名称");
        ensure!(!self.text.trim().is_empty(), "请填写命令");
        ensure!(self.text.len() <= 65536, "命令不能超过 64 KiB");
        ensure!(
            !self
                .text
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')),
            "仅支持单行命令，请移除换行、制表符和控制字符"
        );
        Ok(())
    }
}

#[derive(Default, PartialEq)]
enum Filter {
    #[default]
    All,
    Favorites,
    Group(String),
}
impl Filter {
    fn accepts(&self, c: &Command, query: &str) -> bool {
        let includes = match self {
            Self::All => true,
            Self::Favorites => c.favorite,
            Self::Group(g) => g == &c.group,
        };
        includes
            && (query.is_empty()
                || [&c.name, &c.text, &c.note, &c.group]
                    .iter()
                    .any(|s| s.to_lowercase().contains(query)))
    }
}

enum Edit {
    Form(Option<usize>, Command),
    Delete(usize),
}

#[derive(Default)]
pub struct Library {
    query: String,
    filter: Filter,
    edit: Option<Edit>,
    issue: String,
}

pub fn search_id() -> egui::Id {
    egui::Id::unique("command-search")
}

impl Library {
    pub fn pending(&self) -> bool {
        self.edit.is_some()
    }

    fn save(&mut self, store: &mut Store, list: Vec<Command>) {
        match store.save_commands(list) {
            Ok(()) => {
                self.issue.clear();
                self.edit = None;
                if let Filter::Group(g) = &self.filter
                    && !store.commands.iter().any(|c| &c.group == g)
                {
                    self.filter = Filter::All;
                }
            }
            Err(e) => self.issue = format!("无法保存常用命令 · {e}"),
        }
    }

    pub fn show(&mut self, ui: &mut Ui, store: &mut Store, live: bool) -> Option<Action> {
        let mut action = None;
        let items = &store.commands;
        let mut changes = None;
        egui::Frame::NONE.inner_margin(8).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(6., 4.);
            ui.horizontal(|ui| {
                ui.add(
                    TextEdit::singleline(&mut self.query)
                        .hint_text("搜索名称、命令、备注或分组")
                        .id(search_id())
                        .desired_width((ui.available_width() - 135.).min(300.)),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(crate::ActionButton {
                            height: 26.,
                            ..primary("＋ 新增命令")
                        })
                        .clicked()
                    {
                        self.issue.clear();
                        self.edit = Some(Edit::Form(
                            None,
                            Command {
                                group: match &self.filter {
                                    Filter::Group(g) => g.clone(),
                                    _ => String::new(),
                                },
                                favorite: self.filter == Filter::Favorites,
                                ..Default::default()
                            },
                        ));
                    }
                });
            });
            ui.separator();
            if !self.issue.is_empty() {
                ui.colored_label(RED, &self.issue);
            }
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    vec2(136., ui.available_height()),
                    Layout::top_down_justified(Align::Min),
                    |ui| {
                        ScrollArea::vertical()
                            .id_salt("groups")
                            .min_scrolled_height(22.)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 2.;
                                widgets::navigation(
                                    ui,
                                    &mut self.filter,
                                    Filter::All,
                                    Icon::Terminal,
                                    &format!("全部命令   {}", items.len()),
                                    0,
                                );
                                widgets::navigation(
                                    ui,
                                    &mut self.filter,
                                    Filter::Favorites,
                                    Icon::Star,
                                    "收藏",
                                    0,
                                );
                                ui.separator();
                                for group in items
                                    .iter()
                                    .map(|c| c.group.as_str())
                                    .collect::<BTreeSet<_>>()
                                {
                                    let f = Filter::Group(group.to_owned());
                                    let label = if group.is_empty() { "未分组" } else { group };
                                    widgets::navigation(
                                        ui,
                                        &mut self.filter,
                                        f,
                                        Icon::Directory,
                                        label,
                                        0,
                                    )
                                    .on_hover_text(label);
                                }
                            });
                    },
                );
                ui.separator();
                ui.vertical(|ui| {
                    let q = self.query.trim().to_lowercase();
                    let rows: Vec<_> = items
                        .iter()
                        .enumerate()
                        .filter_map(|(i, c)| self.filter.accepts(c, &q).then_some(i))
                        .collect();
                    if ui.available_height() >= 78. {
                        ui.horizontal(|ui| {
                            ui.colored_label(BLUE, format!("{} 条", rows.len()));
                            ui.colored_label(
                                QUIET,
                                if live {
                                    "双击填入当前终端，按回车执行"
                                } else {
                                    "连接后可双击填入终端"
                                },
                            );
                        });
                    }
                    if rows.is_empty() {
                        ui.centered_and_justified(|ui| {
                            ui.colored_label(
                                QUIET,
                                if items.is_empty() {
                                    "点击「新增命令」保存第一条常用命令"
                                } else {
                                    "没有匹配的命令"
                                },
                            )
                        });
                        return;
                    }
                    ScrollArea::vertical()
                        .id_salt("command-list")
                        .min_scrolled_height(22.)
                        .auto_shrink([false, false])
                        .show_rows(ui, 42., rows.len(), |ui, range| {
                            for n in range {
                                let i = rows[n];
                                let c = &items[i];
                                ui.horizontal(|ui| {
                                    if ui
                                        .add(
                                            Button::new(if c.favorite {
                                                RichText::new("★").color(palette::AMBER)
                                            } else {
                                                RichText::new("☆").color(QUIET)
                                            })
                                            .frame_when_inactive(false),
                                        )
                                        .on_hover_text("切换收藏")
                                        .clicked()
                                    {
                                        let mut list = items.clone();
                                        list[i].favorite = !c.favorite;
                                        changes = Some(list);
                                    }
                                    let width = (ui.available_width() - 158.).max(80.);
                                    let (r, response) =
                                        ui.allocate_exact_size(vec2(width, 42.), Sense::click());
                                    let p = ui.painter_at(r);
                                    p.rect_filled(
                                        r,
                                        4.,
                                        if response.hovered() {
                                            palette::HOVER
                                        } else {
                                            palette::SURFACE
                                        },
                                    );
                                    let title = if c.note.is_empty() {
                                        c.name.clone()
                                    } else {
                                        format!("{}   ·   {}", c.name, c.note)
                                    };
                                    p.text(
                                        r.min + vec2(8., 11.),
                                        Align2::LEFT_CENTER,
                                        title,
                                        FontId::proportional(14.),
                                        INK,
                                    );
                                    p.text(
                                        r.min + vec2(8., 30.),
                                        Align2::LEFT_CENTER,
                                        &c.text,
                                        FontId::monospace(13.),
                                        BLUE,
                                    );
                                    if live && response.double_clicked() {
                                        action = Some(Action::Fill(i));
                                    }
                                    response.on_hover_ui(|ui| {
                                        ui.set_max_width(440.);
                                        ui.strong(&c.name);
                                        ui.monospace(&c.text);
                                        if !c.note.is_empty() {
                                            ui.label(&c.note);
                                        }
                                    });
                                    for (label, other) in [
                                        ("↑", n.checked_sub(1)),
                                        ("↓", (n + 1 < rows.len()).then_some(n + 1)),
                                    ] {
                                        if ui
                                            .add_enabled(other.is_some(), Button::new(label))
                                            .clicked()
                                            && let Some(other) = other
                                        {
                                            let mut list = items.clone();
                                            list.swap(i, rows[other]);
                                            changes = Some(list);
                                        }
                                    }
                                    if ui.button("编辑").clicked() {
                                        self.issue.clear();
                                        self.edit = Some(Edit::Form(Some(i), c.clone()));
                                    }
                                    if ui.button("删除").clicked() {
                                        self.issue.clear();
                                        self.edit = Some(Edit::Delete(i));
                                    }
                                });
                            }
                        });
                });
            });
        });
        if let Some(list) = changes {
            self.save(store, list);
        }
        action
    }

    pub fn dialog(&mut self, ctx: &egui::Context, store: &mut Store) {
        let Some(edit) = &mut self.edit else { return };
        let m = dialog("edit-command").show(ctx, |ui| {
            ui.set_width(455.);
            let submit = match edit {
                Edit::Delete(i) => {
                    ui.heading("删除常用命令？");
                    ui.label(&store.commands[*i].name);
                    "确认删除"
                }
                Edit::Form(index, c) => {
                    ui.heading(if index.is_some() {
                        "编辑常用命令"
                    } else {
                        "新增常用命令"
                    });
                    ui.label("名称");
                    ui.add(
                        TextEdit::singleline(&mut c.name)
                            .desired_width(f32::INFINITY)
                            .hint_text("例如，查看磁盘空间"),
                    );
                    ui.label("命令");
                    ui.add(
                        TextEdit::multiline(&mut c.text)
                            .code_editor()
                            .background_color(palette::SURFACE)
                            .text_color(BLUE)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY)
                            .hint_text("单行命令，如 df -h"),
                    );
                    ui.horizontal(|ui| {
                        ui.label("分组");
                        ui.add(
                            TextEdit::singleline(&mut c.group)
                                .hint_text("输入新分组或留空")
                                .desired_width(170.),
                        );
                        ui.menu_button("已有分组", |ui| {
                            let groups = store
                                .commands
                                .iter()
                                .map(|c| &c.group)
                                .filter(|g| !g.is_empty())
                                .collect::<BTreeSet<_>>();
                            if groups.is_empty() {
                                ui.label("暂无分组");
                            }
                            ScrollArea::vertical().max_height(135.).show(ui, |ui| {
                                for g in groups {
                                    if ui.button(g).clicked() {
                                        c.group = g.clone();
                                        ui.close();
                                    }
                                }
                            });
                        });
                        ui.checkbox(&mut c.favorite, "收藏");
                    });
                    ui.add(
                        TextEdit::singleline(&mut c.note)
                            .desired_width(f32::INFINITY)
                            .hint_text("备注（可选）"),
                    );
                    ui.colored_label(QUIET, "命令以明文保存在本机，请勿填写密码或令牌。");
                    "保存"
                }
            };
            if !self.issue.is_empty() {
                ui.colored_label(RED, &self.issue);
            }
            let button = if matches!(edit, Edit::Delete(_)) {
                danger(submit)
            } else {
                primary(submit)
            };
            dialog_actions(ui, "取消", button, true)
        });
        if m.should_close() || m.inner.0 {
            self.edit = None;
            self.issue.clear();
        } else if m.inner.1 {
            let mut list = store.commands.clone();
            match edit {
                Edit::Delete(i) => {
                    list.remove(*i);
                }
                Edit::Form(index, c) => {
                    if let Err(e) = c.validate() {
                        self.issue = e.to_string();
                        return;
                    }
                    c.name = c.name.trim().into();
                    c.group = c.group.trim().into();
                    if let Some(i) = index {
                        list[*i] = c.clone();
                    } else {
                        list.push(c.clone());
                    }
                    self.query.clear();
                    if !self.filter.accepts(c, "") {
                        self.filter = Filter::All;
                    }
                }
            }
            self.save(store, list);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::tests::Temp;
    #[test]
    fn no_implicit_enter_or_control_in_snippets() {
        let mut command = Command {
            name: "磁盘".into(),
            ..Default::default()
        };
        for bad in [
            "",
            "   ",
            "one\ntwo",
            "exit\r",
            "a\r\n",
            "a\tb",
            "a\x1b",
            "a\0",
            "a\u{2028}b",
        ] {
            command.text = bad.into();
            assert!(command.validate().is_err());
        }
        command.text = "df -h".into();
        assert!(command.validate().is_ok());
    }
    #[test]
    fn edit_filter_reorder_and_delete_survive_restart() {
        let dir = Temp::new();
        let mut store = dir.open();
        let mut lib = Library::default();
        let c = Command {
            name: "磁盘".into(),
            text: "df -h".into(),
            group: "Linux".into(),
            note: "可用空间".into(),
            favorite: true,
        };
        assert!(Filter::Favorites.accepts(&c, "空间"));
        assert!(Filter::Group("Linux".into()).accepts(&c, "df"));
        assert!(!Filter::Group("Docker".into()).accepts(&c, ""));
        lib.save(
            &mut store,
            vec![
                c,
                Command {
                    name: "时间".into(),
                    text: "date".into(),
                    ..Default::default()
                },
            ],
        );
        let mut items = store.commands.clone();
        items[1].note = "UTC".into();
        items.swap(0, 1);
        lib.save(&mut store, items);
        drop(store);
        let mut store = dir.open();
        assert_eq!(store.commands[0].note, "UTC");
        assert!(Filter::All.accepts(&store.commands[0], "utc"));
        assert!(store.commands[1].favorite);
        let items = store.commands[..1].to_vec();
        lib.save(&mut store, items);
        drop(store);
        assert_eq!(dir.open().commands.len(), 1);
    }
}
