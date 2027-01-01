use crate::{
    BLUE, INK, QUIET, RED, danger, dialog, dialog_actions,
    palette::{self, AMBER, BORDER, LIGHT, SURFACE},
    primary,
    storage::{Catalog, Profile, Store, inside},
    transfer,
    widgets::{self, Icon},
};
use anyhow::{Result, ensure};
use eframe::egui::{
    self, Align, Align2, Button, FontId, Frame, Key, Layout, Margin, Rect, RichText, ScrollArea,
    Sense, TextEdit, Ui, vec2,
};
use zeroize::Zeroizing;

pub struct Request {
    pub profile: Profile,
    pub secret: Zeroizing<String>,
}

fn choose_key() -> Option<String> {
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    let mut path = vec![0u16; 32768];
    let mut cfg = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_DONTADDTORECENT,
        ..Default::default()
    };
    // SAFETY: path is a writable UTF-16 buffer valid for the whole modal call.
    if unsafe { GetOpenFileNameW(&mut cfg) } == 0 {
        return None;
    }
    String::from_utf16(&path[..path.iter().position(|c| *c == 0)?]).ok()
}
fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).strong().size(20.).color(INK));
}
pub fn clear_secret(ctx: &egui::Context) {
    TextEdit::store_state(ctx, egui::Id::unique("secret"), Default::default());
}
pub fn secret_input(ui: &mut Ui, secret: &mut String, hint: &str, focus: bool) {
    let r = ui.add(
        TextEdit::singleline(secret)
            .id(egui::Id::unique("secret"))
            .password(true)
            .hint_text(hint)
            .desired_width(f32::INFINITY)
            .margin(Margin::symmetric(8, 6)),
    );
    if focus {
        r.request_focus();
    }
}

struct Editor {
    p: Profile,
    port: String,
    timeout: String,
    keepalive: String,
    secret: Zeroizing<String>,
    remember: bool,
    focus: bool,
    error: String,
}
impl Editor {
    fn new(p: Profile) -> Self {
        Self {
            port: p.port.to_string(),
            timeout: p.connect_timeout_secs.to_string(),
            keepalive: p.keepalive_secs.to_string(),
            remember: p.encrypted.is_some(),
            p,
            secret: Default::default(),
            focus: true,
            error: String::new(),
        }
    }
    fn prepare(&self, c: &Catalog) -> Result<Profile> {
        let mut p = self.p.clone();
        p.port = self
            .port
            .trim()
            .parse()
            .map_err(|_| anyhow::anyhow!("端口应在 1 到 65535 之间"))?;
        p.connect_timeout_secs = self
            .timeout
            .trim()
            .parse()
            .map_err(|_| anyhow::anyhow!("连接超时应为 3 到 120 秒"))?;
        p.keepalive_secs = self
            .keepalive
            .trim()
            .parse()
            .map_err(|_| anyhow::anyhow!("Keepalive 间隔应为 0 到 3600 秒"))?;
        p.validate()?;
        if p.agent || p.key.is_some() || !self.remember {
            p.encrypted = None;
        } else if !self.secret.is_empty() {
            p.protect(&self.secret)?;
        } else {
            ensure!(
                p.encrypted.is_some()
                    && c.get(p.id)
                        .is_some_and(|old| old.same_login(&p) && old.host == p.host),
                "请输入要保存的密码。修改登录地址或用户名后需要重新输入。"
            );
        }
        Ok(p)
    }
    fn row(ui: &mut Ui, name: &str, body: impl FnOnce(&mut Ui)) {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(64., 28.), Sense::hover());
            ui.painter().text(
                r.left_center(),
                Align2::LEFT_CENTER,
                name,
                FontId::proportional(13.),
                QUIET,
            );
            body(ui);
        });
    }
    fn field(ui: &mut Ui, name: &str, value: &mut String, hint: &str, focus: bool) {
        let r = ui.add(
            TextEdit::singleline(value)
                .id(egui::Id::unique(("edit", name)))
                .desired_width(f32::INFINITY)
                .hint_text(hint)
                .margin(Margin::symmetric(8, 6)),
        );
        if focus {
            r.request_focus();
        }
    }
    fn show(&mut self, ctx: &egui::Context, store: &mut Store) -> (bool, Option<Request>) {
        let mut save = false;
        let mut connect = false;
        let mut cancel = false;
        let enter = ctx.input(|i| i.key_pressed(Key::Enter)) && !egui::Popup::is_any_open(ctx);
        let modal = dialog("editor").show(ctx, |ui| {
            ui.set_width(456.);
            title(
                ui,
                if self.p.id == 0 {
                    "新建 SSH 连接"
                } else {
                    "编辑 SSH 连接"
                },
            );
            ui.separator();
            ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 200.).max(160.))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let p = &mut self.p;
                    Self::row(ui, "名称", |ui| {
                        Self::field(ui, "名称", &mut p.name, "默认使用主机地址", false)
                    });
                    Self::row(ui, "文件夹", |ui| {
                        egui::ComboBox::from_id_salt("folders")
                            .width(88.)
                            .selected_text("选择分组")
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut p.folder, String::new(), "根目录");
                                for f in &store.catalog.folders {
                                    ui.selectable_value(&mut p.folder, f.clone(), f);
                                }
                            });
                        Self::field(ui, "文件夹", &mut p.folder, "可直接输入 生产/华东", false);
                    });
                    Self::row(ui, "主机", |ui| {
                        ui.allocate_ui_with_layout(
                            vec2(ui.available_width() - 110., 28.),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                Self::field(ui, "主机", &mut p.host, "IP 地址或主机名", self.focus)
                            },
                        );
                        ui.colored_label(QUIET, "端口");
                        Self::field(ui, "端口", &mut self.port, "22", false)
                    });
                    Self::row(ui, "用户名", |ui| {
                        Self::field(ui, "用户名", &mut p.user, "登录用户名", false)
                    });
                    self.focus = false;
                    let mut mode = if p.agent {
                        2
                    } else if p.key.is_some() {
                        1
                    } else {
                        0
                    };
                    Self::row(ui, "认证", |ui| {
                        for (value, label) in [(0, "密码"), (1, "私钥"), (2, "SSH Agent")] {
                            let text =
                                RichText::new(label).color(if mode == value { BLUE } else { INK });
                            ui.radio_value(&mut mode, value, text);
                        }
                    });
                    let current_mode = if p.agent {
                        2
                    } else if p.key.is_some() {
                        1
                    } else {
                        0
                    };
                    if mode != current_mode {
                        p.key = (mode == 1).then(String::new);
                        p.agent = mode == 2;
                        self.remember = false;
                        self.secret = Default::default();
                        clear_secret(ctx);
                    }
                    if p.agent {
                        Self::row(ui, "", |ui| {
                            ui.label("使用 Windows OpenSSH Agent；也会尝试 Pageant");
                        });
                    } else if let Some(path) = &mut p.key {
                        Self::row(ui, "私钥文件", |ui| {
                            if ui.button("浏览…").clicked()
                                && let Some(f) = choose_key()
                            {
                                *path = f;
                            }
                            Self::field(ui, "文件", path, "私钥文件路径", false);
                        });
                        Self::row(ui, "私钥口令", |ui| {
                            secret_input(ui, &mut self.secret, "可选，仅本次使用", false)
                        });
                    } else {
                        let retained = self.remember && p.encrypted.is_some();
                        Self::row(ui, "密码", |ui| {
                            secret_input(
                                ui,
                                &mut self.secret,
                                if retained {
                                    "留空保留已加密的密码"
                                } else {
                                    "可在连接时输入"
                                },
                                false,
                            )
                        });
                        Self::row(ui, "", |ui| {
                            ui.checkbox(&mut self.remember, "使用 Windows DPAPI 加密保存密码");
                        });
                    }
                    Self::row(ui, "备注", |ui| {
                        Self::field(ui, "备注", &mut p.note, "可选", false)
                    });
                    Self::row(ui, "", |ui| {
                        ui.checkbox(&mut p.favorite, "加入收藏夹");
                    });
                    ui.separator();
                    Self::row(ui, "连接超时", |ui| {
                        ui.add(TextEdit::singleline(&mut self.timeout).desired_width(48.));
                        ui.label("秒（3–120）");
                        ui.label("保活");
                        ui.add(TextEdit::singleline(&mut self.keepalive).desired_width(48.));
                        ui.label("秒，0 关闭");
                    });
                    Self::row(ui, "", |ui| {
                        ui.checkbox(&mut p.auto_reconnect, "断线后自动重连（最多 3 次）");
                    });
                });
            if !self.error.is_empty() {
                ui.colored_label(RED, &self.error);
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.set_height(32.);
                cancel = ui
                    .add(Button::new("取消").min_size(vec2(76., 32.)))
                    .clicked();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    connect = ui.add(primary("保存并连接")).clicked() || enter;
                    save = connect
                        || ui
                            .add(Button::new("保存").min_size(vec2(76., 32.)))
                            .clicked();
                    if self.p.id == 0
                        && !self.remember
                        && ui
                            .add(Button::new("仅本次连接").min_size(vec2(88., 32.)))
                            .clicked()
                    {
                        connect = true;
                    }
                });
            });
        });
        if cancel || modal.should_close() {
            return (true, None);
        }
        if save || connect {
            let result = self.prepare(&store.catalog).and_then(|p| {
                if save {
                    store.update(|c| c.save(p))
                } else {
                    Ok(p)
                }
            });
            match result {
                Ok(profile) => {
                    return (
                        true,
                        connect.then(|| Request {
                            profile,
                            secret: std::mem::take(&mut self.secret),
                        }),
                    );
                }
                Err(e) => self.error = e.to_string(),
            }
        }
        (false, None)
    }
}

fn connection_row(ui: &mut Ui, profile: Option<&Profile>, selected: bool) -> egui::Response {
    let header = profile.is_none();
    let (r, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), if header { 30. } else { 32. }),
        if header {
            Sense::hover()
        } else {
            Sense::click()
        },
    );
    let p = ui.painter_at(r);
    if header {
        p.rect_filled(r, 0., LIGHT);
    } else {
        widgets::row_background(&p, r, selected, response.hovered() || response.has_focus());
    }
    let width = r.width();
    let name_end = (width * 0.32).max(143.);
    let address_end = if width >= 525. { width * 0.75 } else { width };
    let (name, address, note) = if let Some(profile) = profile {
        let center = r.left_center() + vec2(16., 0.);
        if profile.favorite {
            p.text(
                center,
                Align2::CENTER_CENTER,
                "★",
                FontId::proportional(15.),
                AMBER,
            );
        } else {
            Icon::Server.paint(&p, center, 15., if selected { BLUE } else { QUIET });
        }
        (
            profile.name.as_str(),
            profile.label(),
            profile.note.as_str(),
        )
    } else {
        ("名称", "登录地址".to_owned(), "备注")
    };
    for (start, end, value, c) in [
        (
            if header { 10. } else { 31. },
            name_end,
            name,
            if selected { BLUE } else { INK },
        ),
        (name_end, address_end, address.as_str(), QUIET),
        (address_end, width, note, QUIET),
    ] {
        if start >= end {
            continue;
        }
        if header && start > 10. {
            p.vline(r.left() + start - 8., r.y_range().shrink(7.), (1., BORDER));
        }
        let clip = Rect::from_min_max(
            r.left_top() + vec2(start, 0.),
            r.left_bottom() + vec2(end - 12., 0.),
        );
        widgets::text_cell(
            ui,
            clip,
            value,
            if header { 12. } else { 13. },
            if header { QUIET } else { c },
        );
    }
    response
}

#[derive(Default, PartialEq)]
enum View {
    #[default]
    All,
    Favorites,
    Recent,
    Folder(String),
}
enum Action {
    New,
    Edit,
    Delete,
    Copy,
    Star,
    Open,
    NewFolder,
    RenameFolder,
    RemoveFolder,
}
#[derive(Default)]
pub struct Manager {
    pub visible: bool,
    view: View,
    search: String,
    selected: u64,
    editor: Option<Editor>,
    folder: Option<(String, String)>,
    deleting: Option<u64>,
    error: String,
    notice: String,
}
impl Manager {
    pub fn active(&self) -> bool {
        self.visible || self.editor.is_some()
    }
    fn parent(&self) -> String {
        match &self.view {
            View::Folder(s) => s.clone(),
            _ => String::new(),
        }
    }
    pub fn begin_new(&mut self) {
        if self.editor.is_none() && self.folder.is_none() && self.deleting.is_none() {
            self.new_profile();
        }
    }
    pub fn new_profile(&mut self) {
        self.editor = Some(Editor::new(Profile {
            port: 22,
            folder: self.parent(),
            favorite: self.view == View::Favorites,
            ..Default::default()
        }));
    }
    fn list<'a>(&self, c: &'a Catalog) -> Vec<&'a Profile> {
        let query = self.search.trim().to_lowercase();
        let matches = |p: &&Profile| {
            query.is_empty()
                || p.name.to_lowercase().contains(&query)
                || p.host.to_lowercase().contains(&query)
        };
        if self.view == View::Recent {
            return c
                .recent
                .iter()
                .filter_map(|id| c.get(*id))
                .filter(matches)
                .collect();
        }
        c.profiles
            .iter()
            .filter(matches)
            .filter(|p| match &self.view {
                View::Favorites => p.favorite,
                View::Folder(f) => inside(&p.folder, f),
                _ => true,
            })
            .collect()
    }
    fn action(&mut self, a: Action, store: &mut Store) -> Result<Option<Request>> {
        let folder = self.parent();
        match a {
            Action::New => self.new_profile(),
            Action::NewFolder => {
                self.folder = Some((
                    String::new(),
                    if folder.is_empty() {
                        folder
                    } else {
                        format!("{folder}/")
                    },
                ))
            }
            Action::RenameFolder => self.folder = Some((folder.clone(), folder)),
            Action::RemoveFolder => {
                store.update(|c| c.remove_folder(&folder))?;
                self.view = View::All;
            }
            _ => {
                let Some(mut p) = store.catalog.get(self.selected).cloned() else {
                    return Ok(None);
                };
                match a {
                    Action::Open => {
                        return Ok(Some(Request {
                            profile: p,
                            secret: Default::default(),
                        }));
                    }
                    Action::Edit => self.editor = Some(Editor::new(p)),
                    Action::Copy => {
                        p.id = 0;
                        p.encrypted = None;
                        p.name.push_str(" - 副本");
                        self.editor = Some(Editor::new(p));
                    }
                    Action::Delete => self.deleting = Some(p.id),
                    Action::Star => {
                        p.favorite = !p.favorite;
                        store.update(|c| c.save(p))?;
                    }
                    _ => unreachable!(),
                }
            }
        }
        Ok(None)
    }
    pub fn quick_list(
        &mut self,
        ui: &mut Ui,
        area: egui::Rect,
        catalog: &Catalog,
    ) -> Option<Request> {
        use palette::{NIGHT_HOVER, NIGHT_LINE, NIGHT_QUIET, NIGHT_SELECTED, NIGHT_TEXT, SKY};
        let mut request = None;
        let mut ui = ui.new_child(egui::UiBuilder::new().id_salt("saved").max_rect(area));
        ui.shrink_clip_rect(area);
        ui.spacing_mut().item_spacing.y = 2.;
        let recent = !catalog.recent.is_empty();
        let muted = NIGHT_QUIET;
        let bright = NIGHT_TEXT;
        if area.height() > 93. {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(if recent {
                        "最近连接"
                    } else {
                        "已保存的连接"
                    })
                    .color(muted),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new("双击连接").size(12.).color(muted));
                });
            });
        }
        let len = if recent {
            catalog.recent.len()
        } else {
            catalog.profiles.len()
        };
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show_rows(&mut ui, 38., len, |ui, rows| {
                for index in rows {
                    let profile = if recent {
                        catalog.get(catalog.recent[index])
                    } else {
                        catalog.profiles.get(index)
                    };
                    let Some(p) = profile else { continue };
                    let (r, resp) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::click());
                    let selected = self.selected == p.id;
                    let painter = ui.painter_at(r);
                    let name = p.label();
                    let width = r.width();
                    if selected {
                        painter.rect_filled(r, 3., NIGHT_SELECTED);
                        painter.vline(r.left() + 1., r.y_range().shrink(3.), (2., SKY));
                    } else if resp.hovered() || resp.has_focus() {
                        painter.rect_filled(r, 3., NIGHT_HOVER);
                    } else {
                        painter.hline(r.x_range(), r.bottom() - 0.5, (1., NIGHT_LINE));
                    }
                    let icon = if recent { Icon::Clock } else { Icon::Server };
                    icon.paint(&painter, r.left_center() + vec2(16., 0.), 16., SKY);
                    for (start, end, value, color) in [
                        (33., width * 0.43 - 5., p.name.as_str(), bright),
                        (width * 0.43, width - 36., name.as_str(), muted),
                    ] {
                        let clip = egui::Rect::from_min_max(
                            r.left_top() + vec2(start, 0.),
                            r.left_bottom() + vec2(end, 0.),
                        );
                        widgets::text_cell(ui, clip, value, 14., color);
                    }
                    let go = ui
                        .interact(
                            egui::Rect::from_center_size(
                                r.right_center() - vec2(17., 0.),
                                vec2(32., 32.),
                            ),
                            ui.scope_id().with(p.id),
                            Sense::click(),
                        )
                        .on_hover_text("连接");
                    Icon::Arrow.paint(
                        &painter,
                        go.rect.center(),
                        17.,
                        if go.hovered() { bright } else { SKY },
                    );
                    if resp.clicked() {
                        self.selected = p.id;
                    }
                    if resp.double_clicked() || go.clicked() {
                        request = Some(Request {
                            profile: p.clone(),
                            secret: Default::default(),
                        });
                    }
                    resp.on_hover_text(format!("{}\n{}", p.name, name));
                }
            });
        request
    }
    pub fn show(&mut self, ctx: &egui::Context, store: &mut Store) -> Option<Request> {
        if let Some(editor) = &mut self.editor {
            let (done, request) = editor.show(ctx, store);
            if done {
                clear_secret(ctx);
                self.editor = None;
                if request.is_some() {
                    self.visible = false;
                }
            }
            return request;
        }
        if let Some(id) = self.deleting {
            let modal = dialog("remove").show(ctx, |ui| {
                ui.set_width(340.);
                title(ui, "删除连接？");
                if let Some(p) = store.catalog.get(id) {
                    ui.label(format!("{}\n{}\n已打开的会话将保留。", p.name, p.label()));
                }
                dialog_actions(ui, "取消", danger("确认删除"), true)
            });
            if modal.inner.1 {
                if let Err(e) = store.update(|c| {
                    c.remove(id);
                    Ok(())
                }) {
                    self.error = e.to_string();
                }
                self.deleting = None;
            } else if modal.inner.0 || modal.should_close() {
                self.deleting = None;
            }
            return None;
        }
        if let Some((old, new)) = &mut self.folder {
            let modal = dialog("folder").show(ctx, |ui| {
                ui.set_width(360.);
                title(
                    ui,
                    if old.is_empty() {
                        "新建文件夹"
                    } else {
                        "修改文件夹路径"
                    },
                );
                ui.label("用 / 分隔层级，例如 生产/华东/数据库");
                let r = ui.add(TextEdit::singleline(new).desired_width(f32::INFINITY));
                r.request_focus();
                if !self.error.is_empty() {
                    ui.colored_label(RED, &self.error);
                }
                let (cancel, ok) = dialog_actions(ui, "取消", primary("确定"), true);
                (cancel, ok || ctx.input(|i| i.key_pressed(Key::Enter)))
            });
            if modal.inner.0 || modal.should_close() {
                self.folder = None;
                self.error.clear();
            } else if modal.inner.1 {
                match store.update(|c| c.folder(old, new)) {
                    Ok(f) => {
                        self.view = View::Folder(f);
                        self.folder = None;
                        self.error.clear();
                    }
                    Err(e) => self.error = e.to_string(),
                }
            }
            return None;
        }
        let mut action = None;
        let mut close = false;
        let mut import_connections = false;
        let mut export_connections = false;
        let mut startup = store.settings.show_manager;
        let modal = dialog("manager").show(ctx, |ui| {
            let w = (ctx.content_rect().width() - 76.).clamp(550., 820.);
            let h = (ctx.content_rect().height() - 245.).clamp(150., 351.);
            ui.set_width(w);
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(22., 22.), Sense::hover());
                Icon::Server.paint(ui.painter(), r.center(), 22., BLUE);
                title(ui, "连接管理器");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = ui.button("  ×  ").clicked();
                    ui.add(
                        TextEdit::singleline(&mut self.search)
                            .desired_width(225.)
                            .hint_text("搜索名称、IP 或主机名")
                            .margin(Margin::symmetric(8, 6)),
                    );
                });
            });
            ui.add_space(4.);
            ui.horizontal(|ui| {
                ui.set_height(32.);
                ui.spacing_mut().item_spacing.x = 4.;
                if ui.add(primary("＋ 新建连接")).clicked() {
                    action = Some(Action::New);
                }
                if widgets::tool(ui, Icon::NewFolder, "新建文件夹", false, "新建文件夹").clicked()
                {
                    action = Some(Action::NewFolder);
                }
                if widgets::tool(
                    ui,
                    Icon::Download,
                    "导入连接",
                    false,
                    "从 JSON 文件导入连接",
                )
                .clicked()
                {
                    import_connections = true;
                }
                if widgets::tool(ui, Icon::Upload, "导出连接", false, "导出连接到 JSON 文件")
                    .clicked()
                {
                    export_connections = true;
                }
                if matches!(self.view, View::Folder(_)) {
                    if ui.button("重命名").clicked() {
                        action = Some(Action::RenameFolder);
                    }
                    if ui.button("删除空目录").clicked() {
                        action = Some(Action::RemoveFolder);
                    }
                }
            });
            ui.separator();
            ui.horizontal_top(|ui| {
                Frame::NONE
                    .fill(SURFACE)
                    .inner_margin(8)
                    .corner_radius(5)
                    .show(ui, |ui| {
                        ui.set_width(144.);
                        ui.spacing_mut().item_spacing.y = 3.;
                        ScrollArea::vertical()
                            .id_salt("tree")
                            .max_height(h - 16.)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.vertical(|ui| {
                                    for (value, icon, text) in [
                                        (View::All, Icon::Server, "全部连接"),
                                        (View::Favorites, Icon::Star, "收藏夹"),
                                        (View::Recent, Icon::Clock, "最近连接"),
                                    ] {
                                        widgets::navigation(
                                            ui,
                                            &mut self.view,
                                            value,
                                            icon,
                                            text,
                                            0,
                                        );
                                    }
                                    ui.separator();
                                    ui.colored_label(QUIET, "文件夹");
                                    for f in &store.catalog.folders {
                                        let depth = f.matches('/').count();
                                        let name = f.rsplit('/').next().unwrap();
                                        widgets::navigation(
                                            ui,
                                            &mut self.view,
                                            View::Folder(f.clone()),
                                            Icon::Directory,
                                            name,
                                            depth,
                                        )
                                        .on_hover_text(f);
                                    }
                                })
                            });
                    });
                ui.vertical(|ui| {
                    ui.set_width(w - 168.);
                    ui.spacing_mut().item_spacing.y = 0.;
                    let list = self.list(&store.catalog);
                    if !list.iter().any(|p| p.id == self.selected) {
                        self.selected = list.first().map_or(0, |p| p.id);
                    }
                    connection_row(ui, None, false);
                    widgets::rule(ui);
                    ScrollArea::vertical()
                        .id_salt("profiles")
                        .auto_shrink([false, false])
                        .max_height(h - 31.)
                        .show_rows(ui, 32., list.len(), |ui, rows| {
                            if list.is_empty() {
                                ui.add_space(h * 0.24);
                                ui.vertical_centered(|ui| {
                                    ui.colored_label(
                                        QUIET,
                                        if store.catalog.profiles.is_empty() {
                                            "还没有保存的连接"
                                        } else {
                                            "这里没有匹配的连接"
                                        },
                                    );
                                    ui.add_space(8.);
                                    if ui.button("新建 SSH 连接").clicked() {
                                        action = Some(Action::New);
                                    }
                                });
                            }
                            for &p in &list[rows] {
                                let r = connection_row(ui, Some(p), self.selected == p.id)
                                    .on_hover_text(format!(
                                        "{}\n{}\n{}  {}\n双击连接，右键管理",
                                        p.name,
                                        p.label(),
                                        p.folder,
                                        p.note
                                    ));
                                if r.clicked() || r.secondary_clicked() || r.double_clicked() {
                                    self.selected = p.id;
                                }
                                if r.double_clicked() {
                                    action = Some(Action::Open);
                                }
                                r.context_menu(|ui| {
                                    for (name, a) in [
                                        ("连接", Action::Open),
                                        ("编辑", Action::Edit),
                                        ("复制连接", Action::Copy),
                                        (
                                            if p.favorite {
                                                "移出收藏"
                                            } else {
                                                "加入收藏"
                                            },
                                            Action::Star,
                                        ),
                                        ("删除", Action::Delete),
                                    ] {
                                        let mut label = RichText::new(name);
                                        if matches!(a, Action::Delete) {
                                            ui.separator();
                                            label = label.color(RED);
                                        }
                                        if ui.button(label).clicked() {
                                            self.selected = p.id;
                                            action = Some(a);
                                            ui.close();
                                        }
                                    }
                                });
                            }
                        });
                });
            });
            ui.separator();
            if !self.error.is_empty() {
                ui.colored_label(RED, &self.error);
            }
            if !self.notice.is_empty() {
                ui.colored_label(palette::SUCCESS, &self.notice);
            }
            ui.horizontal(|ui| {
                ui.set_height(32.);
                ui.checkbox(&mut startup, "起始页显示连接列表");
                let selected = store.catalog.get(self.selected);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(selected.is_some(), primary("连接"))
                        .clicked()
                    {
                        action = Some(Action::Open);
                    }
                    for (name, a) in [
                        ("编辑", Action::Edit),
                        ("复制", Action::Copy),
                        (
                            if selected.is_some_and(|p| p.favorite) {
                                "取消收藏"
                            } else {
                                "收藏"
                            },
                            Action::Star,
                        ),
                        ("删除", Action::Delete),
                    ] {
                        if ui
                            .add_enabled(selected.is_some(), Button::new(name))
                            .clicked()
                        {
                            action = Some(a);
                        }
                    }
                });
            });
        });
        if import_connections {
            self.error.clear();
            self.notice.clear();
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("RustSSH 连接文件", &["json"])
                .pick_file()
            {
                match std::fs::read(&path)
                    .map_err(anyhow::Error::from)
                    .and_then(|bytes| transfer::import(store, &bytes))
                {
                    Ok(result) => {
                        self.notice = format!(
                            "导入完成，新增 {} 条，跳过重复 {} 条",
                            result.added, result.skipped_duplicates
                        );
                    }
                    Err(error) => self.error = format!("导入失败 · {error:#}"),
                }
            }
        }
        if export_connections {
            self.error.clear();
            self.notice.clear();
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("RustSSH 连接文件", &["json"])
                .set_file_name("rustssh-connections.json")
                .save_file()
            {
                let result = transfer::export(&store.catalog)
                    .and_then(|bytes| std::fs::write(path, bytes).map_err(anyhow::Error::from));
                match result {
                    Ok(()) => self.notice = "连接和文件夹已导出，密码和主机指纹未包含".into(),
                    Err(error) => self.error = format!("导出失败 · {error:#}"),
                }
            }
        }
        if startup != store.settings.show_manager
            && let Err(e) = store.startup(startup)
        {
            self.error = e.to_string();
        }
        if let Some(a) = action {
            self.error.clear();
            match self.action(a, store) {
                Ok(Some(req)) => {
                    self.visible = false;
                    return Some(req);
                }
                Ok(None) => (),
                Err(e) => self.error = e.to_string(),
            }
        } else if close || modal.should_close() {
            self.visible = false;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editor_validation_and_filters() {
        let mut c = Catalog::default();
        let mut e = Editor::new(Profile {
            host: " example.org ".into(),
            user: " user ".into(),
            folder: "a/b".into(),
            name: "测试".into(),
            ..Default::default()
        });
        for port in ["0", "65536", "x"] {
            e.port = port.into();
            assert!(e.prepare(&c).is_err());
        }
        e.port = "22".into();
        e.timeout = "invalid".into();
        assert!(e.prepare(&c).is_err());
        e.timeout = "120".into();
        e.keepalive = "-1".into();
        assert!(e.prepare(&c).is_err());
        e.keepalive = "0".into();
        e.p.auto_reconnect = true;
        *e.secret = "fixture".into();
        let p = c.save(e.prepare(&c).unwrap()).unwrap();
        assert_eq!((p.connect_timeout_secs, p.keepalive_secs), (120, 0));
        assert!(p.auto_reconnect);
        assert!(p.encrypted.is_none());
        assert_eq!((p.host.as_str(), p.user.as_str()), ("example.org", "user"));
        let mut m = Manager {
            view: View::Folder("a".into()),
            search: "EXAMPLE".into(),
            ..Default::default()
        };
        assert_eq!(m.list(&c).len(), 1);
        m.view = View::Favorites;
        assert!(m.list(&c).is_empty());
        m.view = View::Recent;
        c.record(&p);
        assert_eq!(m.list(&c).len(), 1);
    }
}

#[cfg(test)]
#[test]
fn editor_keyboard_navigation_and_cancel() {
    let dir = crate::storage::tests::Temp::new();
    let mut store = dir.open();
    let mut manager = Manager::default();
    manager.new_profile();
    let ctx = egui::Context::default();
    let mut frame = |m: &mut Manager, events| {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900., 620.),
            )),
            events,
            ..Default::default()
        };
        ctx.run_ui(raw, |ui| {
            m.show(ui.ctx(), &mut store);
        })
        .textures_delta
        .clear();
    };
    let key = |key| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&mut manager, vec![]);
    frame(&mut manager, vec![]);
    frame(&mut manager, vec![egui::Event::Text("localhost".into())]);
    assert_eq!(manager.editor.as_ref().unwrap().p.host, "localhost");
    frame(&mut manager, vec![key(Key::Tab)]);
    frame(&mut manager, vec![]);
    assert_eq!(
        ctx.memory(|m| m.focused()),
        Some(egui::Id::unique(("edit", "端口")))
    );
    *manager.editor.as_mut().unwrap().secret = "fixture".into();
    frame(&mut manager, vec![key(Key::Escape)]);
    assert!(!manager.active());
    assert!(store.catalog.profiles.is_empty());
}

#[cfg(test)]
#[test]
fn saved_secret_is_not_copied_or_retargeted() -> Result<()> {
    let dir = crate::storage::tests::Temp::new();
    let mut store = dir.open();
    let mut p = Profile {
        user: "guest".into(),
        host: "127.0.0.1".into(),
        port: 22,
        ..Default::default()
    };
    p.protect("test-only")?;
    let p = store.update(|c| c.save(p))?;
    let mut m = Manager {
        selected: p.id,
        ..Default::default()
    };
    m.action(Action::Copy, &mut store)?;
    let copy = m.editor.take().unwrap();
    assert!(!copy.remember && copy.p.encrypted.is_none() && copy.p.id == 0);
    let mut e = Editor::new(p);
    e.p.host = "another.example".into();
    assert!(e.prepare(&store.catalog).is_err());
    e.remember = false;
    assert!(e.prepare(&store.catalog)?.encrypted.is_none());
    Ok(())
}
