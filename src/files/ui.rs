mod browser;
mod windows;
use super::*;
use crate::{BLUE, INK, LIGHT, QUIET, RED, danger, dialog, dialog_actions, palette, primary};
pub use browser::{browser, empty_queue, list_id};
use egui::{
    Align, Align2, Button, Color32, FontId, Frame, Key, Layout, Margin, Rect, RichText, ScrollArea,
    Sense, TextEdit, Ui, vec2,
};
use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};

struct Editor {
    id: u64,
    state: Arc<Mutex<EditorState>>,
}
struct EditorState {
    remote: String,
    path: PathBuf,
    text: String,
    language: &'static str,
    error: Option<String>,
    closed: bool,
}
struct Preview {
    id: u64,
    remote: String,
    state: Arc<Mutex<PreviewState>>,
}
#[derive(Default)]
struct PreviewState {
    size: [usize; 2],
    pending: Option<image::DynamicImage>,
    texture: Option<egui::TextureHandle>,
    checker: Option<egui::TextureHandle>,
    error: Option<String>,
    closed: bool,
}

// A large selection should cost only as much layout work as the visible rows.
fn removal_list<T>(ui: &mut Ui, items: &[T], text: impl Fn(&T) -> &str) {
    let height = ui.text_style_height(&egui::TextStyle::Body);
    ScrollArea::vertical()
        .max_height(148.)
        .show_rows(ui, height, items.len(), |ui, range| {
            for item in &items[range] {
                let line = text(item);
                ui.add(egui::Label::new(line).truncate())
                    .on_hover_text(line);
            }
        });
}

pub(super) fn bytes(n: u64) -> String {
    let mut value = n as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
        if value < 1024. || unit == "TiB" {
            return if unit == "B" {
                format!("{n} B")
            } else {
                format!("{value:.1} {unit}")
            };
        }
        value /= 1024.;
    }
    unreachable!()
}
fn timestamp(epoch: Option<u32>) -> String {
    let fmt = time::macros::format_description!("[year]-[month]-[day] [hour]:[minute]");
    epoch
        .and_then(|v| time::OffsetDateTime::from_unix_timestamp(v.into()).ok())
        .and_then(|t| t.format(fmt).ok())
        .unwrap_or_else(|| "—".into())
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Act {
    Enter,
    Upload,
    Download,
    Create,
    Folder,
    Rename,
    Remove(RemoveMode),
    Mode,
    Edit,
    Preview,
    Copy,
    Query,
    Cd,
    Reset,
}
enum Sheet {
    Input(Act, String, String),
    Confirm(Act, Vec<String>),
    Remove(RemoveMode, Vec<Target>),
    Report(remove::Report),
    Upload(String, Vec<PathBuf>),
    Overwrite(u64, String, oneshot::Sender<bool>),
}
struct Row {
    task: Task,
    message: String,
    percent: f32,
    done: bool,
    failed: bool,
    copy: Option<PathBuf>,
}
enum Pick {
    Upload(String, Vec<PathBuf>),
    Download(PathBuf, Vec<String>),
}
pub struct Panel {
    tx: mpsc::UnboundedSender<Cmd>,
    rx: mpsc::UnboundedReceiver<Update>,
    endpoint: String,
    visible: bool,
    busy: bool,
    stop_removal: Option<Arc<AtomicBool>>,
    removal_summary: String,
    reload: bool,
    path: String,
    dir: String,
    entries: Vec<Entry>,
    rows: Vec<usize>,
    directories: usize,
    reveal_directory: bool,
    selected: HashSet<String>,
    marquee: Option<browser::Marquee>,
    anchor: Option<usize>,
    hidden: bool,
    open_queue: bool,
    transfer_rate: u64,
    tasks: Vec<Row>,
    serial: u64,
    sheets: VecDeque<Sheet>,
    issue: String,
    message: String,
    picker: Option<oneshot::Receiver<Option<Pick>>>,
    tracker: cwd::Tracker,
    follow: bool,
    query: Option<std::time::Instant>,
    next_dir: Option<String>,
    dropped: Vec<PathBuf>,
    editors: Vec<Editor>,
    previews: Vec<Preview>,
}
impl Panel {
    pub(super) fn new(
        tx: mpsc::UnboundedSender<Cmd>,
        rx: mpsc::UnboundedReceiver<Update>,
        endpoint: String,
    ) -> Self {
        Self {
            tx,
            rx,
            endpoint,
            visible: false,
            busy: false,
            stop_removal: None,
            removal_summary: String::new(),
            reload: false,
            path: String::new(),
            dir: String::new(),
            entries: vec![],
            rows: vec![],
            directories: 0,
            reveal_directory: false,
            selected: HashSet::new(),
            marquee: None,
            anchor: None,
            hidden: false,
            open_queue: false,
            transfer_rate: 0,
            tasks: vec![],
            serial: 0,
            sheets: VecDeque::new(),
            issue: String::new(),
            message: String::new(),
            picker: None,
            tracker: Default::default(),
            follow: false,
            query: None,
            next_dir: None,
            dropped: Vec::new(),
            editors: Vec::new(),
            previews: Vec::new(),
        }
    }
    pub fn running(&self) -> usize {
        self.tasks.iter().filter(|j| !j.done).count()
    }
    pub fn recovery_paths(&self) -> Vec<String> {
        self.tasks
            .iter()
            .filter(|j| !j.done || j.failed)
            .filter_map(|j| {
                j.copy
                    .as_ref()
                    .map(|p| format!("{} → {}", j.task.remote, p.display()))
            })
            .collect()
    }
    #[cfg(test)]
    pub fn with_test_edit() -> Self {
        let (mut panel, pipe) = pair(Default::default(), "test".into());
        panel.enqueue("/config.txt".into(), Work::Edit);
        pipe.sink
            .send(Update::Synced(panel.serial, "fixture-edit.txt".into()));
        panel.poll();
        panel
    }
    pub fn pending(&self) -> bool {
        !self.sheets.is_empty()
    }
    // Each listing is already sorted, directories first. Index just once per
    // listing/filter change so both scrolling views only paint visible rows.
    fn index_rows(&mut self) {
        self.rows = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| self.hidden || !entry.name.starts_with('.'))
            .map(|(i, _)| i)
            .collect();
        self.directories = self
            .rows
            .partition_point(|&i| self.entries[i].attr.is_dir());
        self.anchor = None;
        self.marquee = None;
    }
    pub fn take_queue_request(&mut self) -> bool {
        std::mem::take(&mut self.open_queue)
    }
    pub fn set_visible(&mut self, visible: bool) {
        if !visible {
            self.marquee = None;
        }
        if visible && !self.visible && self.dir.is_empty() && !self.busy && self.issue.is_empty() {
            self.go(".".into());
        }
        self.visible = visible;
    }
    fn go(&mut self, path: String) {
        if self.busy {
            self.next_dir = Some(path);
            return;
        }
        self.busy = true;
        self.marquee = None;
        self.issue.clear();
        self.removal_summary.clear();
        self.message = "正在读取目录…".into();
        let _ = self.tx.send(Cmd::List(path));
    }
    fn refresh(&mut self) {
        if self.dir.is_empty() {
            self.go(".".into());
        } else {
            self.go(self.dir.clone());
        }
    }
    fn change(&mut self, op: Change) {
        self.busy = true;
        self.issue.clear();
        self.message = "正在处理…".into();
        let _ = self.tx.send(Cmd::Change(op));
    }
    pub fn observe(&mut self, data: &[u8]) {
        if (self.follow || self.query.is_some())
            && let Some(path) = self.tracker.feed(data)
        {
            self.query = None;
            if self.busy || path != self.dir {
                self.next_dir = Some(path);
            } else {
                self.next_dir = None;
            }
        }
    }
    fn enqueue(&mut self, remote: String, work: Work) {
        if self
            .tasks
            .iter()
            .any(|j| !j.done && j.task.remote == remote && j.task.work == work)
        {
            self.issue = "该任务已经在队列中".into();
            return;
        }
        self.serial += 1;
        let task = Task {
            id: self.serial,
            endpoint: self.endpoint.clone(),
            remote,
            work,
            rate_limit: self.transfer_rate,
            stop: Arc::new(AtomicBool::new(false)),
        };
        self.tasks.push(Row {
            task: task.clone(),
            message: "排队中".into(),
            percent: 0.,
            done: false,
            failed: false,
            copy: None,
        });
        self.open_queue = true;
        let _ = self.tx.send(Cmd::Job(task));
    }
    fn drop_files(&mut self, files: Vec<PathBuf>) {
        self.visible = true;
        if self.dir.is_empty() || self.busy {
            self.dropped.extend(files);
            if !self.busy {
                self.refresh();
            }
        } else {
            self.upload(self.dir.clone(), files);
        }
    }
    fn upload(&mut self, dir: String, paths: Vec<PathBuf>) {
        if !paths.is_empty() {
            self.sheets.push_back(Sheet::Upload(dir, paths));
        }
    }
    fn pick(&mut self, ctx: &egui::Context, download: Option<Vec<String>>) {
        let dir = self.dir.clone();
        let ctx = ctx.clone();
        let (tx, rx) = oneshot::channel();
        self.picker = Some(rx);
        std::thread::spawn(move || {
            let picker = rfd::FileDialog::new();
            let action = match download {
                Some(names) => picker
                    .set_title("选择下载目录")
                    .pick_folder()
                    .map(|p| Pick::Download(p, names)),
                None => picker
                    .set_title("上传文件（可多选）")
                    .pick_files()
                    .map(|v| Pick::Upload(dir, v)),
            };
            let _ = tx.send(action);
            ctx.request_repaint();
        });
    }
    pub fn poll(&mut self) {
        if let Some(rx) = &mut self.picker {
            match rx.try_recv() {
                Ok(Some(pick)) => {
                    self.picker = None;
                    match pick {
                        Pick::Upload(dir, v) => self.upload(dir, v),
                        Pick::Download(dir, names) => {
                            for remote in names {
                                let name = remote.rsplit('/').next().unwrap();
                                if !transfer::windows_name(name) {
                                    self.issue = format!("Windows 文件名无效，已跳过：{name}");
                                    continue;
                                }
                                let path = dir.join(name);
                                self.enqueue(remote, Work::Download(path));
                            }
                        }
                    }
                }
                Err(oneshot::error::TryRecvError::Empty) => (),
                _ => self.picker = None,
            }
        }
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Update::Listing(result) => {
                    self.busy = false;
                    self.message.clear();
                    match result {
                        Ok((dir, entries)) => {
                            if dir != self.dir {
                                self.selected.clear();
                                self.reveal_directory = true;
                            }
                            self.path = dir.clone();
                            self.dir = dir;
                            self.entries = entries;
                            self.index_rows();
                            if !self.dropped.is_empty() {
                                let paths = std::mem::take(&mut self.dropped);
                                self.upload(self.dir.clone(), paths);
                            }
                            if !self.selected.is_empty() {
                                let names: HashSet<_> =
                                    self.entries.iter().map(|e| e.name.as_str()).collect();
                                self.selected.retain(|name| names.contains(name.as_str()));
                            }
                        }
                        Err(e) => {
                            self.dropped.clear();
                            self.issue = format!("读取失败：{e:#}");
                        }
                    }
                }
                Update::Changed(result) => {
                    self.busy = false;
                    self.selected.clear();
                    self.refresh();
                    if let Err(e) = result {
                        self.issue = format!("操作失败：{e:#}");
                    }
                }
                Update::Removing(message) => self.message = message,
                Update::Removed(result) => {
                    self.stop_removal = None;
                    self.busy = false;
                    self.selected.clear();
                    self.refresh();
                    match result {
                        Ok(report) if report.failed + report.skipped + report.unfinished > 0 => {
                            self.sheets.push_back(Sheet::Report(report));
                        }
                        Ok(report) => self.removal_summary = report.summary(),
                        Err(e) => self.issue = format!("删除失败：{e:#}"),
                    }
                }
                Update::Question(id, body, tx) => {
                    self.sheets.push_back(Sheet::Overwrite(id, body, tx));
                    if let Some(j) = self.row(id) {
                        j.message = "等待确认覆盖".into();
                    }
                }
                Update::Progress(id, message, percent) => {
                    if let Some(j) = self.row(id) {
                        j.percent = percent;
                        j.message = message;
                    }
                }
                Update::Synced(id, path) => {
                    if !self.editors.iter().any(|e| e.id == id) {
                        match std::fs::read_to_string(&path) {
                            Ok(text) => {
                                let remote = self
                                    .row(id)
                                    .map(|j| j.task.remote.clone())
                                    .unwrap_or_default();
                                let language = language_for(&remote);
                                self.editors.push(Editor {
                                    id,
                                    state: Arc::new(Mutex::new(EditorState {
                                        remote,
                                        path: path.clone(),
                                        text,
                                        language,
                                        error: None,
                                        closed: false,
                                    })),
                                });
                            }
                            Err(e) => self.issue = format!("打开内置编辑器失败：{e}"),
                        }
                    }
                    if let Some(j) = self.row(id) {
                        j.message = if j.copy.is_some() {
                            "已回传 · 监听保存中"
                        } else {
                            "编辑中 · 保存后自动回传"
                        }
                        .into();
                        j.copy = Some(path);
                        j.percent = 1.;
                    }
                    self.reload = true;
                }
                Update::Preview(id, bytes) => {
                    let remote = self
                        .row(id)
                        .map(|j| j.task.remote.clone())
                        .unwrap_or_default();
                    let state = PreviewState::decode(&bytes).unwrap_or_else(|err| PreviewState {
                        error: Some(format!("无法预览此文件：{err}")),
                        ..Default::default()
                    });
                    self.previews.push(Preview {
                        id,
                        remote,
                        state: Arc::new(Mutex::new(state)),
                    });
                }
                Update::Finished(id, result) => {
                    self.sheets
                        .retain(|s| !matches!(s,Sheet::Overwrite(x,_,_) if *x==id));
                    if let Some(j) = self.row(id) {
                        j.done = true;
                        j.failed = result.is_err();
                        j.message = match result {
                            Ok(()) => {
                                j.percent = 1.;
                                if j.task.work == Work::Edit {
                                    "已停止监听".into()
                                } else {
                                    "已完成".into()
                                }
                            }
                            Err(e) => format!("{e:#}"),
                        };
                        if !matches!(j.task.work, Work::Download(_)) {
                            self.reload = true;
                        }
                    }
                    self.editors.retain(|e| e.id != id);
                }
            }
        }
        if self
            .query
            .is_some_and(|t| t.elapsed() > Duration::from_secs(6))
        {
            self.query = None;
            self.issue = "终端未返回路径，请确认已回到 Shell 提示符。".into();
        }
        if self.visible && !self.busy && !self.pending() {
            if let Some(path) = self.next_dir.take() {
                self.reload = false;
                self.go(path);
            } else if self.reload {
                self.reload = false;
                self.refresh();
            }
        }
    }
    fn row(&mut self, id: u64) -> Option<&mut Row> {
        let i = self.tasks.binary_search_by_key(&id, |j| j.task.id).ok()?;
        self.tasks.get_mut(i)
    }
    fn action(&mut self, ctx: &egui::Context, act: Act) {
        self.removal_summary.clear();
        self.issue.clear();
        let selected = self
            .entries
            .iter()
            .filter(|e| self.selected.contains(&e.name));
        if let Act::Remove(mode) = act {
            let items: Vec<_> = selected
                .map(|e| Target {
                    path: child(&self.dir, &e.name),
                    directory: e.attr.is_dir(),
                })
                .collect();
            if !items.is_empty() && (mode == RemoveMode::Plain || items.iter().any(|t| t.directory))
            {
                self.sheets.push_back(Sheet::Remove(mode, items));
            }
            return;
        }
        let names: Vec<_> = selected.map(|e| child(&self.dir, &e.name)).collect();
        let first = names.first().cloned().unwrap_or_default();
        let entry = self
            .entries
            .iter()
            .find(|e| self.selected.contains(&e.name));
        match act {
            Act::Reset => {
                let _ = self.tx.send(Cmd::Reset);
                self.refresh();
            }
            Act::Enter => self.go(first),
            Act::Query | Act::Cd => self
                .sheets
                .push_back(Sheet::Confirm(act, vec![self.dir.clone()])),
            Act::Upload => self.pick(ctx, None),
            Act::Download => {
                if self.entries.iter().any(|e| {
                    self.selected.contains(&e.name) && (e.attr.is_dir() || e.attr.is_symlink())
                }) {
                    self.issue = "请选择一个或多个普通文件下载".into();
                } else {
                    self.pick(ctx, Some(names));
                }
            }
            Act::Create | Act::Folder => {
                self.sheets
                    .push_back(Sheet::Input(act, String::new(), String::new()))
            }
            Act::Rename => {
                if let Some(e) = entry {
                    self.sheets
                        .push_back(Sheet::Input(act, first, e.name.clone()));
                }
            }
            Act::Mode => {
                if let Some(e) = entry {
                    self.sheets.push_back(Sheet::Input(
                        act,
                        first,
                        format!("{:03o}", e.attr.permissions.unwrap_or(0) & 0o7777),
                    ));
                }
            }
            Act::Edit if entry.is_none_or(|e| e.attr.is_symlink() || e.attr.is_dir()) => {
                self.issue = "请选择一个普通文本文件".into();
            }
            Act::Preview if entry.is_none_or(|e| e.attr.is_symlink() || e.attr.is_dir()) => {
                self.issue = "请选择一个普通文件".into();
            }
            Act::Preview if !first.is_empty() => self.enqueue(first, Work::Preview),
            Act::Preview => (),
            Act::Edit if !names.is_empty() => self.sheets.push_back(Sheet::Confirm(act, names)),
            Act::Remove(_) | Act::Edit => (),
            Act::Copy => ctx.copy_text(names.join("\r\n")),
        }
    }
    fn sheet_body(
        ui: &mut Ui,
        sheet: &mut Sheet,
        dir_name: &str,
        valid: &mut bool,
        button: &mut &'static str,
    ) {
        match sheet {
            Sheet::Input(act, old, value) => {
                ui.heading(match act {
                    Act::Folder => "新建文件夹",
                    Act::Mode => "修改权限",
                    Act::Rename => "重命名",
                    _ => "新建文件",
                });
                ui.colored_label(
                    QUIET,
                    if old.is_empty() {
                        dir_name
                    } else {
                        old.as_str()
                    },
                );
                ui.add(TextEdit::singleline(value).desired_width(f32::INFINITY));
                *valid = if *act == Act::Mode {
                    ui.label("使用三位或四位八进制权限，例如 644、755。");
                    (3..=4).contains(&value.len())
                        && value.bytes().all(|d| (b'0'..=b'7').contains(&d))
                } else {
                    valid_name(value)
                };
            }
            Sheet::Upload(dir, paths) => {
                ui.heading(format!("上传 {} 个文件？", paths.len()));
                ui.label(format!("远程目录  {dir}"));
                ScrollArea::vertical().max_height(148.).show(ui, |ui| {
                    for p in paths.iter() {
                        ui.label(p.display().to_string());
                    }
                });
                ui.colored_label(QUIET, "同名文件会单独询问。中断后重新选择同一文件可续传。");
                *button = "开始上传";
            }
            Sheet::Remove(mode, items) => {
                let dirs = items.iter().filter(|item| item.directory).count();
                if *mode == RemoveMode::Recursive {
                    ui.heading("确认递归删除？");
                    let others = items.len() - dirs;
                    ui.label(if others == 0 {
                        format!("已选 {dirs} 个目录")
                    } else {
                        format!("已选 {dirs} 个目录、{others} 个文件或链接")
                    });
                    ui.colored_label(RED, "将永久删除所选项目及目录内的全部内容，包括子目录和隐藏文件。仅删除链接本身。此操作无法撤销。");
                    *button = "确认递归删除";
                } else {
                    ui.heading(format!("删除 {} 项？", items.len()));
                    ui.colored_label(
                        RED,
                        "将永久删除远端文件、链接或空目录，无法撤销。非空目录会跳过。",
                    );
                    *button = "确认删除";
                }
                removal_list(ui, items, |item| &item.path);
            }
            Sheet::Report(report) => {
                ui.heading("删除结果");
                ui.label(report.summary());
                ui.colored_label(
                    QUIET,
                    format!(
                        "含目录内容共删除 {} 项，已删除的内容无法恢复。",
                        report.deleted
                    ),
                );
                removal_list(ui, &report.details, String::as_str);
            }
            Sheet::Confirm(act, paths) => {
                match act {
                    Act::Edit => {
                        ui.heading("在内置编辑器中打开？");
                        ui.label("创建本地 .txt 明文副本。保存后自动替换远端文件，检测到远端内容变化时停止回传。");
                        ui.colored_label(
                            palette::WARNING,
                            "替换可能改变所有者、硬链接或 ACL。请先备份重要文件。",
                        );
                        ui.colored_label(
                            QUIET,
                            "仅限 8 MiB 内的普通文本。请在关闭编辑器后停止监听。",
                        );
                        *button = "编辑并同步";
                    }
                    Act::Cd | Act::Query => {
                        ui.heading(if *act == Act::Cd {
                            "切换终端目录？"
                        } else {
                            "读取终端当前目录？"
                        });
                        ui.label(
                            "将向当前终端发送下方命令，请确认已回到空白的 POSIX Shell 提示符。",
                        );
                        let cmd = if *act == Act::Cd {
                            cwd::cd(&paths[0]).unwrap_or_default()
                        } else {
                            cwd::QUERY.into()
                        };
                        ui.label(RichText::new(cmd.trim_end()).monospace().color(BLUE));
                        *valid = !cmd.is_empty();
                        *button = "发送命令";
                    }
                    _ => (),
                }
                if matches!(act, Act::Edit) {
                    ScrollArea::vertical().max_height(145.).show(ui, |ui| {
                        for p in paths.iter() {
                            ui.label(p);
                        }
                    });
                }
            }
            Sheet::Overwrite(_, message, _) => {
                ui.heading("目标文件已存在");
                ui.colored_label(RED, message.as_str());
                ui.label("完成后用临时文件替换目标，文件所有者或权限可能改变。取消将跳过此文件。");
                *button = "确认覆盖";
            }
        }
    }
    pub fn dialog(&mut self, ctx: &egui::Context) -> Vec<u8> {
        let Some(sheet) = self.sheets.front_mut() else {
            return vec![];
        };
        let mut valid = true;
        let mut button = "确定";
        let modal = dialog("file-dialog").show(ctx, |ui| {
            ui.set_width(462.);
            ui.colored_label(QUIET, &self.endpoint);
            Self::sheet_body(ui, sheet, &self.dir, &mut valid, &mut button);
            if matches!(sheet, Sheet::Report(_)) {
                ui.separator();
                let close = ui
                    .with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add(primary("关闭")).clicked()
                    })
                    .inner;
                return (close, false);
            }
            let submit = if matches!(sheet, Sheet::Remove(..) | Sheet::Overwrite(..)) {
                danger(button)
            } else {
                primary(button)
            };
            dialog_actions(ui, "取消", submit, valid)
        });
        let cancel = modal.should_close() || modal.inner.0;
        if cancel || modal.inner.1 {
            let sheet = self.sheets.pop_front().unwrap();
            if let Sheet::Overwrite(_, _, reply) = sheet {
                let _ = reply.send(!cancel);
            } else if !cancel {
                match sheet {
                    Sheet::Input(act, old, value) => {
                        let path = child(&self.dir, &value);
                        let op = match act {
                            Act::Rename => Change::Rename(old, path),
                            Act::Mode => Change::Mode(old, u32::from_str_radix(&value, 8).unwrap()),
                            _ => Change::Create(path, act == Act::Folder),
                        };
                        self.change(op);
                    }
                    Sheet::Remove(mode, items) => {
                        let stop = Arc::new(AtomicBool::new(false));
                        self.stop_removal = Some(stop.clone());
                        self.busy = true;
                        self.message = "正在删除…".into();
                        let _ = self.tx.send(Cmd::Remove(Removal { items, mode, stop }));
                    }
                    Sheet::Report(_) => (),
                    Sheet::Confirm(act, paths) => match act {
                        Act::Edit => self.enqueue(paths[0].clone(), Work::Edit),
                        Act::Cd => return cwd::cd(&paths[0]).unwrap_or_default().into_bytes(),
                        Act::Query => {
                            self.query = Some(std::time::Instant::now());
                            ctx.request_repaint_after(Duration::from_secs(7));
                            return cwd::QUERY.as_bytes().to_vec();
                        }
                        _ => (),
                    },
                    Sheet::Upload(dir, paths) => {
                        for path in paths {
                            if let Some(name) = path
                                .file_name()
                                .and_then(|n| n.to_str())
                                .filter(|n| valid_name(n))
                            {
                                self.enqueue(child(&dir, name), Work::Upload(path));
                            } else {
                                self.issue = "已跳过无效的本地文件名".into();
                            }
                        }
                    }
                    Sheet::Overwrite(..) => unreachable!(),
                }
            }
            ctx.request_repaint();
        }
        vec![]
    }

    pub fn queue(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 0.;
        Frame::NONE
            .fill(palette::SURFACE)
            .inner_margin(Margin::symmetric(11, 5))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.colored_label(QUIET, "单任务限速");
                    egui::ComboBox::from_id_salt(("transfer-rate", &self.endpoint))
                        .selected_text(rate_label(self.transfer_rate))
                        .show_ui(ui, |ui| {
                            for rate in [
                                0,
                                128 * 1024,
                                512 * 1024,
                                1024 * 1024,
                                5 * 1024 * 1024,
                                10 * 1024 * 1024,
                            ] {
                                ui.selectable_value(
                                    &mut self.transfer_rate,
                                    rate,
                                    rate_label(rate),
                                );
                            }
                        });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let clear = |j: &Row| j.done && !(j.failed && j.copy.is_some());
                        if ui
                            .add_enabled(self.tasks.iter().any(clear), Button::new("清理已结束"))
                            .on_hover_text("保留编辑失败的副本记录")
                            .clicked()
                        {
                            self.tasks.retain(|j| !clear(j));
                        }
                        let cancel = |j: &Row| !j.done && j.task.work != Work::Edit;
                        if ui
                            .add_enabled(self.tasks.iter().any(cancel), Button::new("取消全部"))
                            .on_hover_text("取消传输和预览，保留编辑中的文件")
                            .clicked()
                        {
                            for j in self.tasks.iter().filter(|j| cancel(j)) {
                                j.task.stop.store(true, Ordering::Relaxed);
                            }
                        }
                    });
                });
            });
        crate::widgets::rule(ui);
        if self.tasks.is_empty() {
            empty_queue(ui);
            return;
        }
        let mut retry = None;
        ScrollArea::vertical()
            .id_salt("jobs")
            .min_scrolled_height(24.)
            .auto_shrink([false, false])
            .show_rows(ui, 32., self.tasks.len(), |ui, range| {
                for i in range {
                    let j = &self.tasks[self.tasks.len() - 1 - i];
                    if j.show(ui) {
                        retry = Some(j.task.clone());
                    }
                }
            });
        if let Some(t) = retry {
            self.enqueue(t.remote, t.work);
        }
    }
    pub fn prepare(&mut self, ctx: &egui::Context, tab_id: u64, allow_drop: bool) -> bool {
        // Independent windows stay open if the user switches to a different tab.
        if !self.editors.is_empty() || !self.previews.is_empty() {
            self.editors_ui(ctx, tab_id);
        }
        if allow_drop && ctx.current_pass_index() == 0 {
            let files = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .map(|e| e.path().to_owned())
                    .collect::<Vec<_>>()
            });
            if !files.is_empty() {
                self.drop_files(files);
                return true;
            }
        }
        false
    }
    fn editors_ui(&mut self, ctx: &egui::Context, tab_id: u64) {
        let mut close_tasks = Vec::new();
        for editor in &mut self.editors {
            let state = editor.state.clone();
            let id = egui::ViewportId::from_hash_of(("remote-editor", tab_id, editor.id));
            let title = {
                let state = state.lock().unwrap();
                format!("编辑 · {} · {}", state.remote, state.language)
            };
            ctx.show_viewport_deferred(
                id,
                crate::window::viewport(title)
                    .with_inner_size([780., 560.])
                    .with_min_inner_size([380., 220.]),
                move |ui, _| {
                    let mut state = state.lock().unwrap();
                    if ui.input(|i| i.viewport().close_requested()) {
                        state.closed = true;
                        return;
                    }
                    windows::editor(ui, &mut state);
                },
            );
            if editor.state.lock().unwrap().closed {
                close_tasks.push(editor.id);
            }
        }
        for id in close_tasks {
            if let Some(row) = self.row(id) {
                row.task
                    .stop
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        self.editors
            .retain(|editor| !editor.state.lock().unwrap().closed);

        for preview in &mut self.previews {
            let state = preview.state.clone();
            let id = egui::ViewportId::from_hash_of(("remote-preview", tab_id, preview.id));
            let remote = preview.remote.clone();
            let title = format!("图片预览 · {remote}");
            ctx.show_viewport_deferred(
                id,
                crate::window::viewport(title)
                    .with_inner_size([820., 620.])
                    .with_min_inner_size([380., 220.]),
                move |ui, _| {
                    let mut state = state.lock().unwrap();
                    if ui.input(|i| i.viewport().close_requested()) {
                        state.closed = true;
                        return;
                    }
                    windows::image_preview(ui, &remote, &mut state);
                },
            );
        }
        self.previews.retain(|p| !p.state.lock().unwrap().closed);
    }
}

impl Row {
    fn colors(&self) -> (Color32, Color32) {
        if self.task.cancelled() && !(self.failed && self.copy.is_some()) {
            (palette::MUTED, QUIET)
        } else if self.failed {
            (RED, RED)
        } else if self.done {
            (palette::ONLINE, palette::SUCCESS)
        } else {
            (palette::ACCENT, BLUE)
        }
    }

    // Keep column positions fixed across rows, including those with two actions.
    fn show(&self, ui: &mut Ui) -> bool {
        use crate::widgets::{self, Icon};
        let (name, icon, local) = match &self.task.work {
            Work::Download(p) => ("下载", Icon::Download, Some(p)),
            Work::Upload(p) => ("上传", Icon::Upload, Some(p)),
            Work::Edit => ("编辑", Icon::Document, self.copy.as_ref()),
            Work::Preview => ("预览", Icon::Search, None),
        };
        let file = self.task.remote.rsplit('/').next().unwrap_or("");
        let (bar, text) = self.colors();
        let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 32.), Sense::hover());
        let p = ui.painter_at(r);
        if response.hovered() {
            p.rect_filled(r, 0., palette::HOVER);
        }
        response.on_hover_ui(|ui| {
            ui.label(&self.task.remote);
            if let Some(path) = local {
                ui.colored_label(QUIET, path.display().to_string());
            }
            ui.colored_label(text, &self.message);
        });
        let width = (r.width() - 132.).max(240.);
        let cell = |start: f32, end: f32| {
            Rect::from_min_max(
                r.left_top() + vec2(start, 0.),
                r.left_bottom() + vec2(end, 0.),
            )
        };
        let progress = width * 0.36;
        let status = width * 0.62;
        icon.paint(&p, r.left_center() + vec2(19., 0.), 16., text);
        widgets::text_cell(
            ui,
            cell(34., progress - 10.),
            format!("{name}    {file}"),
            13.,
            INK,
        );
        let fraction = self.percent.clamp(0., 1.);
        let track = cell(progress, status - 54.).shrink2(vec2(0., 13.5));
        p.rect_filled(track, 2.5, palette::STRIP);
        if fraction > 0. {
            let filled =
                Rect::from_min_size(track.min, vec2(track.width() * fraction, track.height()));
            p.rect_filled(filled, 2.5, bar);
        }
        p.text(
            r.left_center() + vec2(status - 12., 0.),
            Align2::RIGHT_CENTER,
            format!("{:.0}%", fraction * 100.),
            FontId::proportional(12.),
            text,
        );
        widgets::text_cell(
            ui,
            cell(status + 6., width),
            &self.message,
            13.,
            if self.done || self.failed {
                text
            } else {
                QUIET
            },
        );
        let mut retry = false;
        let mut actions = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(cell(width, r.width() - 10.))
                .layout(Layout::right_to_left(Align::Center)),
        );
        if (!self.done || self.failed)
            && let Some(path) = &self.copy
            && actions
                .button("路径")
                .on_hover_text("复制本地副本路径")
                .clicked()
        {
            ui.ctx().copy_text(path.display().to_string());
        }
        if !self.done {
            let stop = if self.task.work == Work::Edit {
                "停止监听"
            } else {
                "取消"
            };
            if actions.button(stop).clicked() {
                self.task.stop.store(true, Ordering::Relaxed);
            }
        } else if self.failed && self.task.work != Work::Edit {
            retry = actions.button(RichText::new("重试").color(BLUE)).clicked();
        }
        retry
    }
}

fn rate_label(rate: u64) -> String {
    if rate == 0 {
        "不限速".into()
    } else {
        format!("{}/s", bytes(rate))
    }
}

fn language_for(path: &str) -> &'static str {
    match path
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "rs" => "Rust",
        "py" => "Python",
        "js" | "jsx" => "JavaScript",
        "ts" | "tsx" => "TypeScript",
        "json" => "JSON",
        "toml" => "TOML",
        "sh" | "bash" => "Shell",
        "yml" | "yaml" => "YAML",
        "sql" => "SQL",
        "html" | "htm" => "HTML",
        "css" => "CSS",
        "md" => "Markdown",
        _ => "纯文本",
    }
}

fn image_name(path: &str) -> bool {
    matches!(
        path.rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"
    )
}

fn highlight(text: &str, language: &str) -> egui::text::LayoutJob {
    use egui::text::{LayoutJob, TextFormat};
    let mut job = LayoutJob::default();
    let mono = FontId::monospace(14.);
    if language == "纯文本" {
        return LayoutJob::simple(text.to_owned(), mono, INK, f32::INFINITY);
    }
    let normal = INK;
    let keyword = BLUE;
    let string = palette::SUCCESS;
    let comment = palette::MUTED;
    let number = palette::WARNING;
    let keywords: &[&str] = match language {
        "Rust" => &[
            "fn", "let", "mut", "pub", "use", "mod", "impl", "struct", "enum", "trait", "async",
            "await", "match", "if", "else", "loop", "for", "while", "return", "const", "static",
            "true", "false", "self", "Self",
        ],
        "Python" => &[
            "def", "class", "import", "from", "as", "if", "elif", "else", "for", "while", "return",
            "async", "await", "with", "try", "except", "True", "False", "None", "pass",
        ],
        "JavaScript" | "TypeScript" => &[
            "const", "let", "var", "function", "class", "import", "from", "export", "default",
            "async", "await", "return", "if", "else", "new", "true", "false", "null",
        ],
        "JSON" => &["true", "false", "null"],
        "TOML" => &[],
        "Shell" => &[
            "if", "then", "else", "fi", "for", "while", "do", "done", "case", "esac", "function",
            "export", "local",
        ],
        "SQL" => &[
            "SELECT", "FROM", "WHERE", "INSERT", "UPDATE", "DELETE", "CREATE", "TABLE", "JOIN",
            "AND", "OR", "NULL", "AS", "ORDER", "BY",
        ],
        "HTML" => &["DOCTYPE"],
        "CSS" => &["important"],
        "Markdown" => &[],
        _ => &[],
    };
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        let ch = rest.chars().next().unwrap();
        let (end, color) = if language == "Markdown"
            && (i == 0 || text.as_bytes().get(i.wrapping_sub(1)) == Some(&b'\n'))
            && rest.starts_with('#')
        {
            (rest.find('\n').unwrap_or(rest.len()), keyword)
        } else if (rest.starts_with("//") && language != "Shell")
            || rest.starts_with('#') && matches!(language, "Python" | "Shell" | "TOML" | "YAML")
            || rest.starts_with("--") && language == "SQL"
        {
            (rest.find('\n').unwrap_or(rest.len()), comment)
        } else if rest.starts_with("/*") {
            (rest.find("*/").map_or(rest.len(), |n| n + 2), comment)
        } else if rest.starts_with("<!--") {
            (rest.find("-->").map_or(rest.len(), |n| n + 3), comment)
        } else if ch == '"' || ch == '\'' || ch == '`' {
            let mut escaped = false;
            let mut end = ch.len_utf8();
            for c in rest[ch.len_utf8()..].chars() {
                end += c.len_utf8();
                if c == ch && !escaped {
                    break;
                }
                escaped = c == '\\' && !escaped;
                if c != '\\' {
                    escaped = false;
                }
            }
            (end, string)
        } else if ch.is_ascii_digit() {
            let end = rest
                .char_indices()
                .find(|(_, c)| !c.is_ascii_alphanumeric() && *c != '.' && *c != '_')
                .map(|(n, _)| n)
                .unwrap_or(rest.len());
            (end, number)
        } else if ch.is_ascii_alphabetic() || ch == '_' {
            let end = rest
                .char_indices()
                .find(|(_, c)| !c.is_ascii_alphanumeric() && *c != '_')
                .map(|(n, _)| n)
                .unwrap_or(rest.len());
            let word = &rest[..end];
            let is_keyword = keywords.contains(&word)
                || (language == "SQL" && keywords.contains(&word.to_ascii_uppercase().as_str()));
            (end, if is_keyword { keyword } else { normal })
        } else {
            (ch.len_utf8(), normal)
        };
        let end = end.max(ch.len_utf8());
        // Merge adjacent spans of the same color. In particular, do not allocate
        // one layout section for every character of a Chinese document.
        if let Some(last) = job.sections.last_mut()
            && last.format.color == color
        {
            job.text.push_str(&rest[..end]);
            last.byte_range.end += end;
        } else {
            job.append(&rest[..end], 0., TextFormat::simple(mono.clone(), color));
        }
        i += end;
    }
    job
}

#[cfg(test)]
impl Panel {
    pub(crate) fn directory(&self) -> &str {
        &self.dir
    }
    pub(crate) fn is_visible(&self) -> bool {
        self.visible
    }
    pub(crate) fn listed(&self) -> bool {
        self.dir == "/" && self.entries.len() == 4
    }
    pub(crate) fn refused(&self) -> bool {
        self.issue.contains("拒绝")
    }
    pub(crate) fn download_demo(&mut self, path: PathBuf) {
        self.enqueue("/hello.txt".into(), Work::Download(path));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_sessions_keep_independent_editor_and_preview_windows() {
        use crate::{
            Action,
            storage::tests::Temp,
            tests::{recovery_app, wait_for},
        };
        let dir = Temp::new();
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        let mut app = recovery_app(&dir, &ctx, Arc::default());
        app.perform(&ctx, Action::Duplicate(1));
        wait_for(&mut app, &ctx, |app| app.tabs.iter().all(|tab| tab.live));
        let path = dir.0.join("edit.txt");
        std::fs::write(&path, "hello").unwrap();
        for tab in &mut app.tabs {
            let (mut panel, pipe) = pair(ctx.clone(), "same host".into());
            panel.enqueue("/edit.txt".into(), Work::Edit);
            panel.enqueue("/preview.png".into(), Work::Preview);
            pipe.sink.send(Update::Synced(1, path.clone()));
            pipe.sink.send(Update::Preview(
                2,
                include_bytes!("../../assets/rustssh.png").to_vec(),
            ));
            panel.poll();
            assert!(panel.previews[0].state.lock().unwrap().error.is_none());
            tab.session.as_mut().unwrap().files = panel;
        }
        for id in [2, 1, 2] {
            app.perform(&ctx, Action::Select(id));
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1080., 700.))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.frame(ui));
            output.textures_delta.clear();
            assert_eq!(
                output.viewport_output.len(),
                5,
                "root and two windows per tab"
            );
            for (id, viewport) in &output.viewport_output {
                if *id != egui::ViewportId::ROOT {
                    assert_eq!(viewport.builder.decorations, Some(false));
                    assert!(viewport.builder.icon.is_some());
                }
            }
        }
    }
    #[test]
    fn first_drop_waits_for_full_path_and_discards_on_error() {
        let (mut panel, mut pipe) = pair(Default::default(), "test".into());
        panel.drop_files(vec!["one.txt".into()]);
        assert!(matches!(pipe.rx.try_recv(),Ok(Cmd::List(p)) if p=="."));
        assert!(panel.visible && !panel.pending());
        pipe.sink
            .send(Update::Listing(Err(anyhow::anyhow!("offline"))));
        panel.poll();
        assert!(!panel.pending() && panel.dropped.is_empty());
        panel.drop_files(vec!["other.txt".into()]);
        pipe.sink
            .send(Update::Listing(Ok(("/home/demo".into(), vec![]))));
        panel.poll();
        assert!(
            matches!(panel.sheets.pop_front(),Some(Sheet::Upload(dir,files)) if dir=="/home/demo" && files==[PathBuf::from("other.txt")])
        );
    }

    #[test]
    fn file_and_tree_filters_use_the_same_sorted_entries() {
        let (mut panel, mut pipe) = pair(Default::default(), "test".into());
        panel.set_visible(true);
        panel.set_visible(true);
        assert!(matches!(pipe.rx.try_recv(),Ok(Cmd::List(path)) if path=="."));
        assert!(pipe.rx.try_recv().is_err());
        let entries = [
            (".hidden-folder", 0o40755),
            ("docs", 0o40755),
            (".config", 0o100644),
            ("notes.txt", 0o100644),
        ]
        .into_iter()
        .map(|(name, permissions)| Entry {
            name: name.into(),
            attr: Attr {
                permissions: Some(permissions),
                ..Default::default()
            },
        })
        .collect();
        pipe.sink.send(Update::Listing(Ok(("/".into(), entries))));
        panel.poll();
        assert_eq!(panel.rows, [1, 3]);
        assert_eq!(panel.directories, 1);
        panel.hidden = true;
        panel.index_rows();
        assert_eq!(panel.rows, [0, 1, 2, 3]);
        assert_eq!(panel.directories, 2);
        panel.set_visible(false);
        panel.set_visible(true);
        assert!(pipe.rx.try_recv().is_err());
    }

    #[test]
    fn editor_detects_common_languages_and_colors_tokens() {
        assert_eq!(language_for("/etc/sshd_config.toml"), "TOML");
        assert_eq!(language_for("/srv/main.rs"), "Rust");
        assert_eq!(language_for("/srv/data.unknown"), "纯文本");
        let text = "let value = 42; \"hi\"; // 中文说明";
        let job = highlight(text, "Rust");
        assert_eq!(job.text, text);
        for (token, expected) in [
            ("let", BLUE),
            ("value", INK),
            ("42", palette::WARNING),
            ("\"hi\"", palette::SUCCESS),
            ("// 中文说明", palette::MUTED),
        ] {
            let start = egui::text::ByteIndex(text.find(token).unwrap());
            let span = job
                .sections
                .iter()
                .find(|s| s.byte_range.contains(&start))
                .unwrap();
            assert!(span.byte_range.end >= start + token.len());
            assert_eq!(span.format.color, expected);
            palette::assert_readable(span.format.color, Color32::WHITE);
        }
        let doc = "一段没有代码的连续文本。".repeat(1024);
        for language in ["纯文本", "Markdown"] {
            let job = highlight(&doc, language);
            assert_eq!(job.text, doc);
            assert_eq!(job.sections.len(), 1);
        }
        assert!(image_name("photo.PNG"));
        assert!(!image_name("photo.txt"));
    }

    #[test]
    fn queue_colors_distinguish_cancel_failure_success_and_recoverable_copies() {
        let (mut panel, pipe) = pair(Default::default(), "test".into());
        for name in ["ok", "cancel", "failed"] {
            panel.enqueue(format!("/{name}"), Work::Download(name.into()));
        }
        panel.enqueue("/edit".into(), Work::Edit);
        assert_eq!(panel.tasks[0].colors().1, BLUE);
        panel.tasks[1].task.stop.store(true, Ordering::Relaxed);
        panel.tasks[3].task.stop.store(true, Ordering::Relaxed);
        panel.tasks[3].copy = Some("copy.txt".into());
        pipe.sink.send(Update::Finished(1, Ok(())));
        for (id, error) in [(2, "已取消"), (3, "权限不足"), (4, "有未回传内容")] {
            pipe.sink
                .send(Update::Finished(id, Err(anyhow::anyhow!(error))));
        }
        panel.poll();
        assert_eq!(panel.tasks[0].colors().1, palette::SUCCESS);
        assert_eq!(panel.tasks[1].colors().1, QUIET);
        assert_eq!(panel.tasks[2].colors().1, RED);
        assert_eq!(panel.tasks[3].colors().1, RED);
        assert_eq!(panel.recovery_paths().len(), 1);
    }

    #[test]
    fn transfer_row_actions_only_affect_the_clicked_job() {
        use egui::{Event, PointerButton};
        let ctx = egui::Context::default();
        crate::configure(&ctx);
        let (mut panel, pipe) = pair(ctx.clone(), "test".into());
        panel.enqueue("/first".into(), Work::Download("first".into()));
        panel.enqueue("/second".into(), Work::Upload("second".into()));
        panel.enqueue("/third".into(), Work::Edit);
        panel.tasks[2].copy = Some("copy.txt".into());
        pipe.sink
            .send(Update::Finished(1, Err(anyhow::anyhow!("传输失败"))));
        panel.poll();
        let frame = |panel: &mut Panel, events| {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(660., 240.))),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| panel.queue(ui));
            out.textures_delta.clear();
            out
        };
        let click = |panel: &mut Panel, label: &str| {
            let out = frame(panel, vec![]);
            let pos = out
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == label => {
                        Some(t.pos + t.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .unwrap();
            for pressed in [true, false] {
                frame(
                    panel,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            pressed,
                            button: PointerButton::Primary,
                            modifiers: Default::default(),
                        },
                    ],
                );
            }
        };
        frame(&mut panel, vec![]);
        click(&mut panel, "取消");
        assert!(!panel.tasks[0].task.cancelled() && panel.tasks[1].task.cancelled());
        assert!(!panel.tasks[2].task.cancelled());
        click(&mut panel, "停止监听");
        assert!(panel.tasks[2].task.cancelled());
        click(&mut panel, "重试");
        assert_eq!(panel.tasks.len(), 4);
        assert_eq!(panel.tasks[3].task.remote, "/first");
        assert!(!panel.tasks[3].task.cancelled());
    }

    #[test]
    fn drag_resize_and_collapse_restore_space() {
        use egui::{Event, PointerButton, pos2};
        let ctx = egui::Context::default();
        let (mut panel, _pipe) = pair(ctx.clone(), "test".into());
        panel.visible = true;
        let frame = |panel: &mut Panel, events: Vec<Event>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(1080., 700.))),
                events,
                ..Default::default()
            };
            let mut bottom = 0.;
            ctx.run_ui(input, |ui| {
                if panel.visible {
                    crate::workspace::bottom_panel(ui).show(ui, |ui| browser(ui, 1, Some(panel)));
                }
                bottom = ui.available_rect_before_wrap().bottom();
                egui::CentralPanel::default().show(ui, |_| {});
            })
            .textures_delta
            .clear();
            bottom
        };
        frame(&mut panel, vec![]);
        let start = frame(&mut panel, vec![]);
        let edge = pos2(300., start + 1.);
        let up = edge - vec2(0., 86.);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(
            &mut panel,
            vec![Event::PointerMoved(edge), button(edge, true)],
        );
        frame(&mut panel, vec![Event::PointerMoved(up)]);
        frame(&mut panel, vec![button(up, false)]);
        let after = frame(&mut panel, vec![]);
        assert!(after < start - 65., "{start} -> {after}");
        panel.set_visible(false);
        assert!(frame(&mut panel, vec![]) > start + 100.);
    }
}
