use super::*;
use crate::{BLUE, INK, LIGHT, QUIET, RED, dialog, primary};
use egui::{
    Align, Align2, Button, Color32, FontId, Frame, Key, Layout, Margin, Rect, RichText, ScrollArea,
    Sense, Stroke, TextEdit, Ui, vec2,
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
struct PreviewState {
    size: [usize; 2],
    rgba: Vec<u8>,
    texture: Option<egui::TextureHandle>,
    error: Option<String>,
    closed: bool,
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
    Remove,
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
    pub visible: bool,
    busy: bool,
    reload: bool,
    path: String,
    dir: String,
    entries: Vec<Entry>,
    selected: HashSet<String>,
    anchor: Option<usize>,
    hidden: bool,
    show_tasks: bool,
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
            reload: false,
            path: String::new(),
            dir: String::new(),
            entries: vec![],
            selected: HashSet::new(),
            anchor: None,
            hidden: false,
            show_tasks: false,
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
    pub fn toggle(&mut self) {
        self.visible = !self.visible;
        if self.visible && self.dir.is_empty() && !self.busy {
            self.go(".".into());
        }
    }
    fn go(&mut self, path: String) {
        if self.busy {
            self.next_dir = Some(path);
            return;
        }
        self.busy = true;
        self.issue.clear();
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
        if self.visible
            && (self.follow || self.query.is_some())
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
        self.show_tasks = true;
        self.visible = true;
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
                            }
                            self.anchor = None;
                            self.path = dir.clone();
                            self.dir = dir;
                            self.entries = entries;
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
                    let state = match image::load_from_memory(&bytes) {
                        Ok(decoded) => {
                            let width = decoded.width() as usize;
                            let height = decoded.height() as usize;
                            if width
                                .checked_mul(height)
                                .is_none_or(|pixels| pixels > 40_000_000)
                            {
                                PreviewState {
                                    size: [0, 0],
                                    rgba: Vec::new(),
                                    texture: None,
                                    error: Some("图片像素超过 4000 万，拒绝预览".into()),
                                    closed: false,
                                }
                            } else {
                                PreviewState {
                                    size: [width, height],
                                    rgba: decoded.to_rgba8().into_raw(),
                                    texture: None,
                                    error: None,
                                    closed: false,
                                }
                            }
                        }
                        Err(e) => PreviewState {
                            size: [0, 0],
                            rgba: Vec::new(),
                            texture: None,
                            error: Some(format!("无法预览此文件：{e}")),
                            closed: false,
                        },
                    };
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
        let names: Vec<_> = self
            .entries
            .iter()
            .filter(|e| self.selected.contains(&e.name))
            .map(|e| child(&self.dir, &e.name))
            .collect();
        let first = names.first().cloned().unwrap_or_default();
        let entry = self
            .entries
            .iter()
            .find(|e| self.selected.contains(&e.name));
        self.issue.clear();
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
            Act::Remove | Act::Edit if !names.is_empty() => {
                self.sheets.push_back(Sheet::Confirm(act, names))
            }
            Act::Remove | Act::Edit => (),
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
                ui.label(if old.is_empty() {
                    dir_name
                } else {
                    old.as_str()
                });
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
            Sheet::Confirm(act, paths) => {
                match act {
                    Act::Remove => {
                        ui.heading(format!("删除 {} 项？", paths.len()));
                        ui.colored_label(
                            RED,
                            "将永久删除远端文件或空目录，无法撤销。非空目录会保留。",
                        );
                        *button = "确认删除";
                    }
                    Act::Edit => {
                        ui.heading("在内置编辑器中打开？");
                        ui.label("创建本地 .txt 明文副本。保存后自动替换远端文件，检测到远端内容变化时停止回传。");
                        ui.label("替换可能改变所有者、硬链接或 ACL。请先备份重要文件。");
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
                        ui.monospace(cmd.trim_end());
                        *valid = !cmd.is_empty();
                        *button = "发送命令";
                    }
                    _ => (),
                }
                if matches!(act, Act::Remove | Act::Edit) {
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
            ui.add_space(8.);
            ui.horizontal(|ui| {
                let cancel = ui.button("  取消  ").clicked();
                let confirm = ui.add_enabled(valid, primary(button)).clicked();
                (cancel, confirm)
            })
            .inner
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
                    Sheet::Confirm(act, paths) => match act {
                        Act::Remove => self.change(Change::Remove(paths)),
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

    fn queue(&mut self, ui: &mut Ui) {
        let mut retry = None;
        Frame::NONE
            .fill(LIGHT)
            .stroke(Stroke::new(1., Color32::from_rgb(226, 232, 240)))
            .corner_radius(6.)
            .inner_margin(Margin::symmetric(9, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.colored_label(BLUE, "传输队列");
                    ui.separator();
                    ui.label("单任务限速");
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
                    if ui
                        .button("清理已结束")
                        .on_hover_text("保留编辑失败的副本记录")
                        .clicked()
                    {
                        self.tasks
                            .retain(|t| !t.done || (t.failed && t.copy.is_some()));
                    }
                    if ui.button("取消全部").clicked() {
                        for j in &self.tasks {
                            if j.task.work != Work::Edit {
                                j.task.stop.store(true, Ordering::Relaxed);
                            }
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.colored_label(QUIET, format!("{} 项任务", self.tasks.len()));
                    });
                });
            });
        ui.add_space(5.);
        ScrollArea::vertical()
            .id_salt("jobs")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.tasks.is_empty() {
                    ui.colored_label(QUIET, "暂无传输任务");
                }
                for j in self.tasks.iter().rev() {
                    ui.horizontal(|ui| {
                        let (name, local) = match &j.task.work {
                            Work::Download(p) => ("下载", Some(p)),
                            Work::Upload(p) => ("上传", Some(p)),
                            Work::Edit => ("编辑", j.copy.as_ref()),
                            Work::Preview => ("预览", None),
                        };
                        let file = j.task.remote.rsplit('/').next().unwrap_or("");
                        let detail = format!(
                            "{}\n{}\n{}",
                            j.task.remote,
                            local.map(|p| p.display().to_string()).unwrap_or_default(),
                            j.message
                        );
                        let w = ui.available_width();
                        ui.add_sized(
                            [w * 0.28, 26.],
                            egui::Label::new(format!("{name}    {file}")).truncate(),
                        )
                        .on_hover_text(&detail);
                        ui.add(
                            egui::ProgressBar::new(j.percent)
                                .desired_width(w * 0.16)
                                .show_percentage(),
                        );
                        ui.add_sized(
                            [w * 0.35, 26.],
                            egui::Label::new(RichText::new(&j.message).color(if j.failed {
                                RED
                            } else {
                                QUIET
                            }))
                            .truncate(),
                        )
                        .on_hover_text(&detail);
                        if !j.done {
                            if ui
                                .button(if j.task.work == Work::Edit {
                                    "停止监听"
                                } else {
                                    "取消"
                                })
                                .clicked()
                            {
                                j.task.stop.store(true, Ordering::Relaxed);
                            }
                        } else if j.failed
                            && j.task.work != Work::Edit
                            && ui.button("重试").clicked()
                        {
                            retry = Some(j.task.clone());
                        }
                        if (!j.done || j.failed)
                            && let Some(path) = &j.copy
                            && ui
                                .button("路径")
                                .on_hover_text("复制本地副本路径")
                                .clicked()
                        {
                            ui.ctx().copy_text(path.display().to_string());
                        }
                    });
                }
            });
        if let Some(t) = retry {
            self.enqueue(t.remote, t.work);
        }
    }
    fn table(&mut self, ui: &mut Ui, act: &mut Option<Act>) {
        let rows: Vec<_> = self
            .entries
            .iter()
            .filter(|e| self.hidden || !e.name.starts_with('.'))
            .collect();
        let columns = |ui: &mut Ui, row: Option<&Entry>, sel: bool| {
            let (r, resp) = ui.allocate_exact_size(
                vec2(ui.available_width(), 24.),
                if row.is_some() {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            );
            let p = ui.painter_at(r);
            if sel {
                p.rect_filled(r, 3., Color32::from_rgb(212, 231, 255));
            } else if resp.hovered() || row.is_none() {
                p.rect_filled(r, 3., LIGHT);
            }
            let (kind, name, size, mode, stamp) = match row {
                None => (
                    "类型",
                    "名称",
                    "大小".into(),
                    "权限".into(),
                    "修改时间 (UTC)".into(),
                ),
                Some(e) => (
                    e.kind(),
                    e.name.as_str(),
                    if e.attr.is_dir() {
                        "—".into()
                    } else {
                        e.attr.size.map(bytes).unwrap_or_else(|| "—".into())
                    },
                    e.attr
                        .permissions
                        .map_or_else(|| "—".into(), |v| format!("{:03o}", v & 0o7777)),
                    timestamp(e.attr.mtime),
                ),
            };
            let w = r.width();
            for (x, end, text, color) in [
                (8., 53., kind, QUIET),
                (
                    55.,
                    w - 322.,
                    name,
                    if row.is_some_and(|e| e.attr.is_dir()) {
                        BLUE
                    } else {
                        INK
                    },
                ),
                (w - 315., w - 220., &size, QUIET),
                (w - 213., w - 156., &mode, QUIET),
                (w - 150., w, &stamp, QUIET),
            ] {
                let clip =
                    Rect::from_min_max(r.left_top() + vec2(x, 0.), r.left_bottom() + vec2(end, 0.))
                        .intersect(ui.clip_rect());
                p.with_clip_rect(clip).text(
                    r.left_center() + vec2(x, 0.),
                    Align2::LEFT_CENTER,
                    text,
                    FontId::proportional(13.),
                    color,
                );
            }
            resp
        };
        columns(ui, None, false);
        ScrollArea::vertical()
            .id_salt(("list", &self.dir))
            .auto_shrink([false, false])
            .show_rows(ui, 24., rows.len(), |ui, range| {
                for i in range {
                    let e = rows[i];
                    let selected = self.selected.contains(&e.name);
                    let r = columns(ui, Some(e), selected).on_hover_text(&e.name);
                    if r.clicked() || r.double_clicked() || (r.secondary_clicked() && !selected) {
                        let modifiers = ui.input(|input| input.modifiers);
                        if modifiers.shift
                            && let Some(a) = self.anchor.filter(|a| *a < rows.len())
                        {
                            self.selected.clear();
                            for item in &rows[a.min(i)..=a.max(i)] {
                                self.selected.insert(item.name.clone());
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
                    if r.double_clicked() {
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
                            ("删除", Act::Remove, true),
                        ] {
                            if ui.add_enabled(enabled, Button::new(title)).clicked() {
                                *act = Some(a);
                                ui.close();
                            }
                        }
                    });
                }
            });
    }
    pub fn show(&mut self, ui: &mut Ui, id: u64, allow: bool) -> bool {
        let ctx = ui.ctx().clone();
        if allow && ctx.current_pass_index() == 0 {
            let files = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .map(|e| e.path().to_owned())
                    .collect::<Vec<_>>()
            });
            if !files.is_empty() {
                self.drop_files(files);
            }
        }
        self.editors_ui(&ctx);
        if !self.visible {
            return false;
        }
        let mut act = None;
        let mut commands = false;
        crate::bottom_panel(ui, id).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(6., 3.);
            ui.horizontal(|ui| {
                ui.colored_label(BLUE, "▣ SFTP");
                ui.selectable_value(
                    &mut self.show_tasks,
                    false,
                    RichText::new("远程文件").strong(),
                );
                let running = self.running();
                ui.selectable_value(
                    &mut self.show_tasks,
                    true,
                    format!("任务  {} / {}", running, self.tasks.len()),
                );
                commands = ui.selectable_label(false, "常用命令").clicked();
                if self.busy {
                    ui.spinner();
                }
                let status = if !self.issue.is_empty() {
                    RichText::new(&self.issue).color(RED)
                } else if !self.message.is_empty() {
                    RichText::new(&self.message).color(QUIET)
                } else {
                    RichText::new(format!(
                        "{} 项   ·   已选 {}   ·   Ctrl / Shift 多选",
                        self.entries.len(),
                        self.selected.len()
                    ))
                    .color(QUIET)
                };
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("收起").clicked() {
                        self.visible = false;
                    }
                    if !self.issue.is_empty() && ui.button("×").clicked() {
                        self.issue.clear();
                    }
                    ui.add(egui::Label::new(status).truncate())
                        .on_hover_text(&self.issue);
                });
            });
            ui.separator();
            if self.show_tasks {
                self.queue(ui);
                return;
            }
            ui.add_enabled_ui(!self.busy, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .add(Button::new("⌂ 主目录").fill(Color32::from_rgb(235, 242, 252)))
                        .clicked()
                    {
                        self.go(".".into());
                    }
                    if ui
                        .add(Button::new("↑ 上一级").fill(Color32::from_rgb(235, 242, 252)))
                        .clicked()
                    {
                        self.go(parent(&self.dir).into());
                    }
                    let r = ui.add(
                        TextEdit::singleline(&mut self.path)
                            .id(egui::Id::unique(("remote-path", id)))
                            .hint_text("输入远程路径，回车跳转")
                            .desired_width((ui.available_width() - 242.).max(100.)),
                    );
                    if ui
                        .add(Button::new("转到").fill(Color32::from_rgb(235, 242, 252)))
                        .clicked()
                        || (r.lost_focus() && ctx.input(|i| i.key_pressed(Key::Enter)))
                    {
                        let path = if self.path.starts_with('/') || self.dir.is_empty() {
                            self.path.clone()
                        } else {
                            child(&self.dir, &self.path)
                        };
                        self.go(path);
                    }
                    if ui
                        .add(Button::new("⟳ 刷新").fill(Color32::from_rgb(235, 242, 252)))
                        .clicked()
                    {
                        self.refresh();
                    }
                    ui.menu_button("目录联动", |ui| {
                        if ui.checkbox(&mut self.follow, "跟随终端 OSC 7").changed() {
                            self.tracker = Default::default();
                            self.next_dir = None;
                        }
                        if ui.button("读取终端目录").clicked() {
                            act = Some(Act::Query);
                            ui.close();
                        }
                        if ui
                            .add_enabled(!self.dir.is_empty(), Button::new("终端切到此目录"))
                            .clicked()
                        {
                            act = Some(Act::Cd);
                            ui.close();
                        }
                        ui.separator();
                        if ui
                            .add_enabled(self.running() == 0, Button::new("重开 SFTP 通道"))
                            .clicked()
                        {
                            act = Some(Act::Reset);
                            ui.close();
                        }
                    });
                    if ui.checkbox(&mut self.hidden, "隐藏项").changed() {
                        self.anchor = None;
                        if !self.hidden {
                            self.selected.retain(|n| !n.starts_with('.'));
                        }
                    }
                });
                ui.add_enabled_ui(!self.dir.is_empty(), |ui| {
                    ui.horizontal(|ui| {
                        let n = self.selected.len();
                        for (name, a, ok) in [
                            ("上传", Act::Upload, self.picker.is_none()),
                            ("下载", Act::Download, n > 0 && self.picker.is_none()),
                            ("新建文件", Act::Create, true),
                            ("新建目录", Act::Folder, true),
                            ("重命名", Act::Rename, n == 1),
                            ("权限", Act::Mode, n == 1),
                            ("编辑", Act::Edit, n == 1),
                            (
                                "预览图片",
                                Act::Preview,
                                n == 1
                                    && self
                                        .selected
                                        .iter()
                                        .next()
                                        .is_some_and(|name| image_name(name)),
                            ),
                            ("删除", Act::Remove, n > 0),
                        ] {
                            if ui.add_enabled(ok, Button::new(name)).clicked() {
                                act = Some(a);
                            }
                        }
                        if ui.available_width() > 155. {
                            ui.colored_label(QUIET, "可从资源管理器拖入文件");
                        }
                    });
                    self.table(ui, &mut act);
                });
            });
        });
        if let Some(a) = act {
            self.action(&ctx, a);
        }
        commands
    }

    fn editors_ui(&mut self, ctx: &egui::Context) {
        let mut close_tasks = Vec::new();
        for editor in &mut self.editors {
            let state = editor.state.clone();
            let id = egui::ViewportId::from_hash_of((
                "remote-editor",
                self.endpoint.as_str(),
                editor.id,
            ));
            let title = {
                let state = state.lock().unwrap();
                format!("编辑 · {} · {}", state.remote, state.language)
            };
            ctx.show_viewport_deferred(
                id,
                egui::ViewportBuilder::default()
                    .with_title(title)
                    .with_inner_size([780., 560.])
                    .with_resizable(true),
                move |ctx, _| {
                    let mut state = state.lock().unwrap();
                    if ctx.input(|i| i.viewport().close_requested()) {
                        state.closed = true;
                        return;
                    }
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(format!(
                                "{}  ·  UTF-8  ·  {}",
                                state.language,
                                state.path.display()
                            ));
                            if let Some(err) = &state.error {
                                ui.colored_label(RED, err);
                            } else {
                                ui.colored_label(QUIET, "修改后自动保存并回传");
                            }
                        });
                        let language = state.language;
                        let mut layouter =
                            move |ui: &Ui, text: &dyn egui::TextBuffer, wrap_width: f32| {
                                let mut job = highlight(text.as_str(), language);
                                job.wrap.max_width = wrap_width;
                                ui.fonts_mut(|fonts| fonts.layout_job(job))
                            };
                        let response = ui.add_sized(
                            ui.available_size(),
                            TextEdit::multiline(&mut state.text)
                                .font(FontId::monospace(14.))
                                .code_editor()
                                .background_color(Color32::WHITE)
                                .text_color(Color32::BLACK)
                                .desired_width(f32::INFINITY)
                                .layouter(&mut layouter),
                        );
                        if response.changed() {
                            match std::fs::write(&state.path, state.text.as_bytes()) {
                                Ok(()) => state.error = None,
                                Err(e) => state.error = Some(format!("本地保存失败：{e}")),
                            }
                        }
                    });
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
            let id = egui::ViewportId::from_hash_of((
                "remote-preview",
                self.endpoint.as_str(),
                preview.id,
            ));
            let title = format!("图片预览 · {}", preview.remote);
            ctx.show_viewport_deferred(
                id,
                egui::ViewportBuilder::default()
                    .with_title(title)
                    .with_inner_size([820., 620.])
                    .with_resizable(true),
                move |ctx, _| {
                    let mut state = state.lock().unwrap();
                    if ctx.input(|i| i.viewport().close_requested()) {
                        state.closed = true;
                        return;
                    }
                    if state.texture.is_none() && state.error.is_none() {
                        let image =
                            egui::ColorImage::from_rgba_unmultiplied(state.size, &state.rgba);
                        state.texture = Some(ctx.load_texture(
                            "remote-image-preview",
                            image,
                            egui::TextureOptions::LINEAR,
                        ));
                    }
                    egui::CentralPanel::default().show(ctx, |ui| {
                        if let Some(err) = &state.error {
                            ui.colored_label(RED, err);
                        } else if let Some(texture) = &state.texture {
                            ui.label(format!("{} × {}", state.size[0], state.size[1]));
                            ui.add(egui::Image::new(texture).fit_to_fraction(vec2(1., 1.)));
                        }
                    });
                },
            );
        }
        self.previews.retain(|p| !p.state.lock().unwrap().closed);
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
    let normal = Color32::from_rgb(20, 20, 20);
    let keyword = Color32::from_rgb(0, 70, 170);
    let string = Color32::from_rgb(0, 115, 55);
    let comment = Color32::from_rgb(95, 95, 95);
    let number = Color32::from_rgb(150, 75, 0);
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
        job.append(
            &rest[..end],
            0.,
            TextFormat {
                font_id: mono.clone(),
                color,
                ..Default::default()
            },
        );
        i += end;
    }
    job
}

#[cfg(test)]
impl Panel {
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
    fn editor_detects_common_languages_and_colors_tokens() {
        assert_eq!(language_for("/etc/sshd_config.toml"), "TOML");
        assert_eq!(language_for("/srv/main.rs"), "Rust");
        assert_eq!(language_for("/srv/data.unknown"), "纯文本");
        let job = highlight("let value = \"hi\"; // note", "Rust");
        assert!(job.text.contains("let value = \"hi\"; // note"));
        assert!(
            job.sections
                .iter()
                .any(|s| s.format.color == Color32::from_rgb(0, 70, 170))
        );
        assert!(
            job.sections
                .iter()
                .any(|s| s.format.color == Color32::from_rgb(0, 115, 55))
        );
        assert!(
            job.sections
                .iter()
                .any(|s| s.format.color == Color32::from_rgb(95, 95, 95))
        );
        assert!(image_name("photo.PNG"));
        assert!(!image_name("photo.txt"));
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
                panel.show(ui, 1, true);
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
        panel.toggle();
        assert!(frame(&mut panel, vec![]) > start + 100.);
    }
}
