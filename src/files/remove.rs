use super::*;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RemoveMode {
    Plain,
    Recursive,
}

pub(super) struct Target {
    pub path: String,
    pub directory: bool,
}

pub(super) struct Removal {
    pub items: Vec<Target>,
    pub mode: RemoveMode,
    pub stop: Arc<AtomicBool>,
}

#[derive(Default)]
pub(super) struct Report {
    // The summary counts selected items. Progress also counts their descendants.
    pub succeeded: usize,
    pub skipped: usize,
    pub failed: usize,
    pub unfinished: usize,
    pub deleted: usize,
    pub details: Vec<String>,
}

impl Report {
    pub fn summary(&self) -> String {
        let mut text = format!(
            "删除成功 {} 项 · 跳过 {} · 失败 {}",
            self.succeeded, self.skipped, self.failed
        );
        if self.unfinished > 0 {
            text = format!("已取消 · {text} · 未完成 {}", self.unfinished);
        }
        text
    }
}

enum Outcome {
    Deleted,
    NonEmpty,
    Cancelled,
}

impl Removal {
    pub async fn run(self, s: &Sftp, sink: &Sink) -> Report {
        let mut report = Report::default();
        let mut last_update = None;
        let total = self.items.len();
        for (i, item) in self.items.iter().enumerate() {
            let progress = |path: &str, deleted: usize| {
                let now = Instant::now();
                if last_update
                    .is_none_or(|last| now.duration_since(last) >= Duration::from_millis(100))
                {
                    last_update = Some(now);
                    sink.send(Update::Removing(format!(
                        "正在删除 {}/{total} · 已删除 {deleted} 项 · {path}",
                        i + 1
                    )));
                }
            };
            match self
                .remove_one(s, item, &mut report.deleted, progress)
                .await
            {
                Ok(Outcome::Deleted) => report.succeeded += 1,
                Ok(Outcome::NonEmpty) => {
                    report.skipped += 1;
                    report.details.push(format!(
                        "目录非空，已跳过 {}。如需删除其内容，请选择「递归删除」。",
                        item.path
                    ));
                }
                Ok(Outcome::Cancelled) => {
                    report.unfinished = total - i;
                    break;
                }
                Err(error) => {
                    report.failed += 1;
                    report.details.push(format!("{error:#}"));
                }
            }
        }
        report
    }

    async fn remove_one(
        &self,
        s: &Sftp,
        item: &Target,
        deleted: &mut usize,
        mut progress: impl FnMut(&str, usize),
    ) -> Result<Outcome> {
        // Only descend from an absolute, non-root target confirmed by the user.
        ensure!(
            item.path
                .strip_prefix('/')
                .is_some_and(|p| p.split('/').all(safe_component)),
            "拒绝删除根目录或无效路径 {}",
            item.path
        );
        enum Step {
            Visit(String),
            FinishDir(String),
        }
        let mut stack = vec![Step::Visit(item.path.clone())];
        while let Some(step) = stack.pop() {
            if self.stop.load(Ordering::Relaxed) {
                return Ok(Outcome::Cancelled);
            }
            match step {
                Step::Visit(path) => {
                    progress(&path, *deleted);
                    // LSTAT checks the link itself, even for links to directories.
                    let attr = s
                        .symlink_metadata(path.as_str())
                        .await
                        .with_context(|| format!("无法检查 {path}"))?;
                    ensure!(
                        path != item.path || attr.is_dir() == item.directory,
                        "类型已变化，请刷新后重试 {path}"
                    );
                    if self.stop.load(Ordering::Relaxed) {
                        return Ok(Outcome::Cancelled);
                    }
                    if !attr.is_dir() {
                        s.remove_file(path.as_str())
                            .await
                            .with_context(|| format!("无法删除 {path}"))?;
                    } else if self.mode == RemoveMode::Plain {
                        // RMDIR also works on empty directories without read permission.
                        if let Err(error) = s.remove_dir(path.as_str()).await {
                            if s.read_dir(path.as_str())
                                .await
                                .is_ok_and(|mut dir| dir.next().is_some())
                            {
                                return Ok(Outcome::NonEmpty);
                            }
                            return Err(error).with_context(|| format!("无法删除目录 {path}"));
                        }
                    } else {
                        let actual = s
                            .canonicalize(path.as_str())
                            .await
                            .with_context(|| format!("无法核对目录 {path}"))?;
                        ensure!(actual == path.as_str(), "目录指向已变化，停止删除 {path}");
                        if self.stop.load(Ordering::Relaxed) {
                            return Ok(Outcome::Cancelled);
                        }
                        let entries = s
                            .read_dir(path.as_str())
                            .await
                            .with_context(|| format!("无法读取目录 {path}"))?;
                        // Post-order traversal without recursive futures or a second scan.
                        stack.push(Step::FinishDir(path.clone()));
                        for entry in entries {
                            let name = entry.file_name();
                            ensure!(
                                safe_component(&name),
                                "目录 {path} 含有无法安全处理的文件名"
                            );
                            stack.push(Step::Visit(child(&path, &name)));
                        }
                        continue;
                    }
                }
                Step::FinishDir(path) => {
                    progress(&path, *deleted);
                    s.remove_dir(path.as_str())
                        .await
                        .with_context(|| format!("无法删除目录 {path}"))?;
                }
            }
            *deleted += 1;
        }
        Ok(Outcome::Deleted)
    }
}

fn safe_component(name: &str) -> bool {
    valid_name(name) && !name.contains('\\')
}
