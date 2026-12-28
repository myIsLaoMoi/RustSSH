use super::*;
use crate::{BLUE, INK, LIGHT, QUIET, RED};
use egui::{
    Align, Color32, FontId, Frame, Layout, Margin, RichText, ScrollArea, Sense, Stroke, Ui, pos2,
    vec2,
};
const GREEN: Color32 = Color32::from_rgb(0, 130, 105);
const PURPLE: Color32 = Color32::from_rgb(120, 77, 193);
const AMBER: Color32 = Color32::from_rgb(190, 96, 17);
const DASH: &str = "—";

fn size(n: u64) -> String {
    let mut n = n as f64;
    for unit in ["B", "K", "M", "G", "T", "P"] {
        if n < 1024. || unit == "P" {
            return if n >= 100. || unit == "B" {
                format!("{n:.0}{unit}")
            } else {
                format!("{n:.1}{unit}")
            };
        }
        n /= 1024.;
    }
    unreachable!()
}
fn rate(pair: Option<[f32; 2]>, i: usize) -> String {
    pair.map_or_else(|| DASH.into(), |v| format!("{}/s", size(v[i] as u64)))
}
fn pct(v: Option<f32>) -> String {
    v.map_or_else(|| DASH.into(), |v| format!("{:.1}%", v * 100.))
}
fn line(ui: &mut Ui, name: &str, value: String, color: Color32) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(name).strong().color(INK));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(value).strong().color(color));
        });
    });
}
fn detail(ui: &mut Ui, text: impl Into<String>) {
    let text = text.into();
    ui.add(egui::Label::new(RichText::new(&text).size(12.).color(QUIET)).truncate())
        .on_hover_text(text);
}
fn section(ui: &mut Ui, title: &str) {
    ui.add_space(3.);
    ui.horizontal(|ui| {
        ui.colored_label(BLUE, "▌");
        ui.label(RichText::new(title).strong().color(INK));
    });
}
fn metric(ui: &mut Ui, title: &str, value: String, caption: &str, color: Color32) {
    Frame::NONE
        .fill(LIGHT)
        .corner_radius(6.)
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.label(RichText::new(title).size(11.).color(QUIET));
            ui.label(RichText::new(value).size(17.).strong().color(color));
            ui.label(RichText::new(caption).size(10.).color(QUIET));
        });
}
type Series = (Color32, fn(&Point) -> Option<f32>);
fn chart(ui: &mut Ui, history: &VecDeque<Point>, series: &[Series], scale: f32) {
    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 44.), Sense::hover());
    let p = ui.painter_at(r);
    p.rect_filled(r, 4., LIGHT);
    let r = r.shrink(3.);
    for i in 1..4 {
        let x = r.left() + r.width() * i as f32 / 4.;
        p.vline(x, r.y_range(), (1., Color32::from_rgb(225, 232, 242)));
    }
    let dx = r.width() / (history.len().max(8) - 1) as f32;
    for &(color, get) in series {
        let mut last = None;
        for (i, item) in history.iter().rev().enumerate() {
            let Some(value) = get(item) else {
                last = None;
                continue;
            };
            let here = pos2(
                r.right() - dx * i as f32,
                r.bottom() - r.height() * (value / scale).clamp(0., 1.),
            );
            if let Some(prev) = last {
                p.line_segment([prev, here], Stroke::new(1.8, color));
            }
            if i == 0 {
                p.circle_filled(here, 2.5, color);
            }
            last = Some(here);
        }
    }
    response.on_hover_text(format!("最近 {} 个采样点，右侧为最新值", history.len()));
}
impl Panel {
    fn overview(&self, ui: &mut Ui, s: &Sample) {
        let now = self.history.back().copied().unwrap_or_default();
        if !s.os.is_empty() {
            ui.add(egui::Label::new(RichText::new(&s.os).strong().color(INK)).truncate())
                .on_hover_text(&s.os);
        }
        detail(ui, &s.kernel);
        let sec = s.seconds as u64;
        detail(
            ui,
            format!(
                "已运行  {} 天 {:02} 时 {:02} 分",
                sec / 86400,
                sec / 3600 % 24,
                sec / 60 % 60
            ),
        );
        if let Some([a, b, c]) = s.load {
            detail(ui, format!("负载  {a:.2}   {b:.2}   {c:.2}  (1/5/15 分)"));
        }
        ui.add_space(6.);
        ui.horizontal(|ui| {
            metric(
                ui,
                "CPU",
                pct(now.cpu),
                format!("{} 核", s.cores).as_str(),
                BLUE,
            );
            ui.add_space(6.);
            metric(ui, "内存", pct(now.memory), "当前使用率", PURPLE);
        });
        section(ui, "资源趋势");
        line(ui, &format!("CPU  ·  {} 核", s.cores), pct(now.cpu), BLUE);
        chart(ui, &self.history, &[(BLUE, |p| p.cpu)], 1.);
        line(ui, "内存", pct(now.memory), PURPLE);
        chart(ui, &self.history, &[(PURPLE, |p| p.memory)], 1.);
        if let Some(free) = s.memory.available {
            detail(
                ui,
                format!(
                    "用 {} / {}   可用 {}",
                    size(s.memory.total - free),
                    size(s.memory.total),
                    size(free)
                ),
            );
        } else {
            detail(ui, "未获得内存统计");
        }
        section(ui, "网络流量");
        ui.horizontal(|ui| {
            ui.colored_label(GREEN, format!("收 ↓ {}", rate(now.net, 0)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.colored_label(BLUE, format!("发 ↑ {}", rate(now.net, 1)));
            });
        })
        .response
        .on_hover_text("网络合计，去除本地回环接口");
        let peak = self
            .history
            .iter()
            .filter_map(|p| p.net)
            .flatten()
            .fold(1f32, f32::max);
        chart(
            ui,
            &self.history,
            &[(GREEN, |p| Some(p.net?[0])), (BLUE, |p| Some(p.net?[1]))],
            peak,
        );
        section(ui, "磁盘与分区");
        line(ui, "磁盘读写", String::new(), QUIET);
        detail(
            ui,
            format!("读 {}    写 {}", rate(now.io, 0), rate(now.io, 1)),
        );
        if self.history.len() == 1 {
            detail(ui, "正在等待下一次采样…");
        }
        if s.mounts.is_empty() {
            detail(ui, "未获得本地分区信息");
        }
        for m in &s.mounts {
            let color = if m.percent >= 90 { RED } else { AMBER };
            ui.horizontal(|ui| {
                ui.add_sized(
                    [ui.available_width() - 52., 18.],
                    egui::Label::new(RichText::new(&m.path).color(INK))
                        .halign(Align::LEFT)
                        .truncate(),
                )
                .on_hover_text(format!("{} · {}", m.device, m.path));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.colored_label(color, format!("{}%", m.percent));
                });
            });
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 5.), Sense::hover());
            ui.painter().rect_filled(r, 2., LIGHT);
            let mut fill = r;
            fill.set_width(r.width() * m.percent.min(100) as f32 / 100.);
            ui.painter().rect_filled(fill, 2., color);
            detail(
                ui,
                format!(
                    "用 {} / {}   可用 {}",
                    size(m.used),
                    size(m.total),
                    size(m.free)
                ),
            );
        }
    }
    fn process_list(&mut self, ui: &mut Ui) {
        let compact = ui.available_height() < 118.;
        let mut order = self.order;
        ui.horizontal(|ui| {
            for (title, key) in [
                ("CPU ↓", Order::Cpu),
                ("内存 ↓", Order::Memory),
                ("PID ↑", Order::Pid),
            ] {
                ui.selectable_value(&mut order, key, title);
            }
        });
        if order != self.order {
            self.order = order;
            self.sort();
        }
        let s = self.sample.as_ref().unwrap();
        if s.processes.is_empty() {
            ui.colored_label(QUIET, "未获得进程列表，请检查 ps 命令及权限。");
            return;
        }
        if !compact {
            detail(
                ui,
                format!(
                    "{} 个进程{} · CPU 为运行期平均值",
                    s.processes.len(),
                    if s.truncated { "（已截断）" } else { "" }
                ),
            );
            ui.separator();
        }
        let row = |ui: &mut Ui, item: Option<&linux::Process>, even: bool| {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 22.), Sense::hover());
            let p = ui.painter_at(r);
            if even || resp.hovered() {
                p.rect_filled(r, 3., LIGHT);
            }
            let (name, cpu, rss) = item.map_or_else(
                || ("PID · 进程".to_owned(), "CPU %".into(), "内存".into()),
                |p| {
                    (
                        format!("{}  {}", p.pid, p.name),
                        format!("{:.1}", p.cpu),
                        size(p.rss),
                    )
                },
            );
            let font = FontId::proportional(12.);
            let mut clip = r;
            clip.max.x -= 95.;
            p.with_clip_rect(clip.intersect(ui.clip_rect())).text(
                r.left_center() + vec2(3., 0.),
                egui::Align2::LEFT_CENTER,
                name,
                font.clone(),
                INK,
            );
            for (value, offset, color) in [(cpu, 48., BLUE), (rss, 3., QUIET)] {
                p.text(
                    r.right_center() - vec2(offset, 0.),
                    egui::Align2::RIGHT_CENTER,
                    value,
                    font.clone(),
                    color,
                );
            }
            if let Some(item) = item {
                resp.on_hover_text(format!(
                    "PID {}  ·  {}\nCPU {:.1}%    RSS {}",
                    item.pid,
                    item.name,
                    item.cpu,
                    size(item.rss)
                ));
            }
        };
        if !compact {
            row(ui, None, false);
        }
        ScrollArea::vertical()
            .min_scrolled_height(24.)
            .id_salt("proc")
            .auto_shrink([false, false])
            .show_rows(ui, 22., s.processes.len(), |ui, rows| {
                for i in rows {
                    row(ui, Some(&s.processes[i]), i % 2 == 0);
                }
            });
    }
    pub fn show(&mut self, ui: &mut Ui, id: u64) {
        if !self.visible {
            return;
        }
        let max_width = if ui.available_width() >= 960. {
            (ui.available_width() - 660.).min(440.)
        } else {
            (ui.available_width() - 380.).min(400.)
        };
        egui::Panel::left(("monitor", id))
            .resizable(true)
            .default_size(246.)
            .size_range(222.0..=max_width.max(222.))
            .frame(
                Frame::NONE
                    .fill(Color32::WHITE)
                    .inner_margin(Margin::symmetric(12, 8)),
            )
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(5., 4.);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("系统监控").color(INK).strong().size(16.));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("收起").clicked() {
                            self.toggle();
                        }
                        ui.menu_button(format!("{} 秒", self.interval), |ui| {
                            for n in [1, 2, 3, 5, 10, 15, 30, 60] {
                                if ui
                                    .selectable_label(self.interval == n, format!("每 {n} 秒"))
                                    .clicked()
                                {
                                    self.interval = n;
                                    self.custom = n;
                                    self.configure();
                                    ui.close();
                                }
                            }
                            ui.separator();
                            ui.horizontal(|ui| {
                                ui.label("自定义");
                                ui.add(
                                    egui::DragValue::new(&mut self.custom)
                                        .range(1..=60)
                                        .suffix(" 秒"),
                                );
                                if ui.button("应用").clicked() {
                                    self.interval = self.custom;
                                    self.configure();
                                    ui.close();
                                }
                            });
                        });
                    });
                });
                ui.horizontal(|ui| {
                    let before = self.processes;
                    ui.selectable_value(&mut self.processes, false, "概览");
                    ui.selectable_value(&mut self.processes, true, "进程");
                    if before != self.processes {
                        self.change_view();
                    }
                });
                ui.separator();
                if let Some(error) = &self.error {
                    let retry = ui
                        .horizontal(|ui| {
                            ui.colored_label(RED, "监控已暂停");
                            ui.button("重试").clicked()
                        })
                        .inner;
                    ScrollArea::vertical()
                        .min_scrolled_height(24.)
                        .id_salt("problem")
                        .show(ui, |ui| {
                            ui.label(error);
                        });
                    if retry {
                        self.configure();
                    }
                } else if self.sample.is_none() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.colored_label(QUIET, "正在读取 Linux 统计…");
                    });
                } else if self.processes {
                    if self.sample.as_ref().is_some_and(|s| !s.processes_requested) {
                        ui.spinner();
                    } else {
                        self.process_list(ui);
                    }
                } else if let Some(s) = &self.sample {
                    ScrollArea::vertical()
                        .min_scrolled_height(24.)
                        .id_salt("metrics")
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.overview(ui, s));
                }
            });
    }
}
