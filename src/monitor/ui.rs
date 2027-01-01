use super::*;
use crate::{
    BLUE, INK, LIGHT, QUIET, RED,
    palette::{self, MUTED, SURFACE, TEAL},
    widgets::{self, Icon},
};
use egui::{
    Align, Color32, FontId, Frame, Layout, Margin, RichText, ScrollArea, Sense, Ui, pos2, vec2,
};
const CHART_BLUE: Color32 = palette::rgb(0x217FC1);
const CHART_GREEN: Color32 = palette::rgb(0x148675);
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
fn detail(ui: &mut Ui, text: impl Into<String>) {
    let text = text.into();
    ui.add(egui::Label::new(RichText::new(&text).size(12.).color(QUIET)).truncate())
        .on_hover_text(text);
}

impl Panel {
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
            if item.is_none() {
                p.rect_filled(r, 0., LIGHT);
            } else if resp.hovered() {
                p.rect_filled(r, 0., palette::HOVER);
            } else if even {
                p.rect_filled(r, 0., SURFACE);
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
            for (value, offset, color) in [
                (cpu, 48., if item.is_some() { BLUE } else { QUIET }),
                (rss, 3., QUIET),
            ] {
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

    fn interval_menu(&mut self, ui: &mut Ui) {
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
    }
}

pub fn show(ui: &mut Ui, host: &str, status: &str, mut panel: Option<&mut Panel>) -> bool {
    let mut collapse = false;
    let width = ui.available_width();
    let max = if width >= 940. {
        width - 660.
    } else {
        width - 384.
    };
    egui::Panel::left("monitor")
        .resizable(true)
        .default_size(246.)
        .size_range(216.0..=max.clamp(216., 430.))
        .frame(Frame::NONE.fill(Color32::WHITE))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            let header =
                egui::Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 34.));
            ui.painter().rect_filled(header, 0., LIGHT);
            ui.horizontal(|ui| {
                ui.set_height(34.);
                ui.add_space(12.);
                let (r, _) = ui.allocate_exact_size(vec2(17., 17.), Sense::hover());
                Icon::Server.paint(ui.painter(), r.center(), 17., BLUE);
                ui.add_space(7.);
                ui.label(RichText::new("主机信息").size(14.).strong().color(INK));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(4.);
                    collapse = widgets::tool(ui, Icon::Left, "", false, "收起系统监控").clicked();
                    ui.add_space(5.);
                    if let Some(p) = panel.as_deref_mut() {
                        p.interval_menu(ui);
                    } else {
                        ui.label(RichText::new(status).size(12.).color(QUIET));
                    }
                });
            });
            widgets::rule(ui);
            let s = panel.as_ref().and_then(|p| p.sample.as_ref());
            let compact = ui.available_height() < 330.;
            if !compact {
                Frame::NONE
                    .fill(SURFACE)
                    .inner_margin(Margin::symmetric(12, 7))
                    .show(ui, |ui| {
                        ui.spacing_mut().interact_size.y = 21.;
                        let sec = s.map(|s| s.seconds as u64);
                        let uptime = sec.map(|n| {
                            format!(
                                "{} 天 {:02} 时 {:02} 分",
                                n / 86400,
                                n / 3600 % 24,
                                n / 60 % 60
                            )
                        });
                        let load = s
                            .and_then(|s| s.load)
                            .map(|[a, b, c]| format!("{a:.2}   {b:.2}   {c:.2}"));
                        let os = s.map(|s| {
                            if s.os.is_empty() {
                                s.kernel.as_str()
                            } else {
                                &s.os
                            }
                        });
                        for (key, val, tip) in [
                            ("主机", host, host),
                            (
                                "系统",
                                os.unwrap_or(DASH),
                                s.map_or("", |s| s.kernel.as_str()),
                            ),
                            ("运行", uptime.as_deref().unwrap_or(DASH), "系统运行时间"),
                            (
                                "负载",
                                load.as_deref().unwrap_or(DASH),
                                "1 / 5 / 15 分钟平均负载",
                            ),
                        ] {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(key).size(12.).color(QUIET));
                                ui.add_space(10.);
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let value = if val.is_empty() { DASH } else { val };
                                    let color = if value == DASH { MUTED } else { INK };
                                    let resp = ui.add(
                                        egui::Label::new(
                                            RichText::new(value).size(13.).color(color),
                                        )
                                        .truncate(),
                                    );
                                    if !tip.is_empty() {
                                        resp.on_hover_text(tip);
                                    }
                                });
                            });
                        }
                    });
                widgets::rule(ui);
            }
            let processes = panel.as_ref().is_some_and(|p| p.processes);
            ui.horizontal(|ui| {
                let overview = widgets::tab(ui, Icon::Monitor, "系统监控", !processes).clicked();
                let list = ui
                    .add_enabled_ui(panel.is_some(), |ui| {
                        widgets::tab(ui, Icon::List, "进程", processes)
                    })
                    .inner
                    .on_disabled_hover_text("连接后可查看进程")
                    .clicked();
                if let Some(p) = panel.as_deref_mut()
                    && ((processes && overview) || (!processes && list))
                {
                    p.processes = list;
                    p.change_view();
                }
            });
            widgets::rule(ui);
            Frame::NONE
                .inner_margin(Margin::symmetric(12, 6))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(4., 2.);
                    ui.spacing_mut().interact_size.y = 21.;
                    if let Some(p) = panel.as_deref_mut() {
                        if let Some(error) = &p.error {
                            let retry = ui
                                .horizontal(|ui| {
                                    ui.colored_label(RED, "监控已暂停");
                                    ui.button("重试").clicked()
                                })
                                .inner;
                            ScrollArea::vertical()
                                .id_salt("problem")
                                .min_scrolled_height(22.)
                                .show(ui, |ui| {
                                    ui.label(error);
                                });
                            if retry {
                                p.configure();
                            }
                            return;
                        }
                        if p.processes {
                            if p.sample.as_ref().is_some_and(|s| s.processes_requested) {
                                p.process_list(ui);
                            } else {
                                ui.label("正在读取进程…");
                            }
                            return;
                        }
                    }
                    let height = ui.available_height();
                    ScrollArea::vertical()
                        .min_scrolled_height(22.)
                        .id_salt("metrics")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            overview(ui, panel.as_deref(), height);
                        });
                });
        });
    collapse
}

fn heading(ui: &mut Ui, icon: Icon, title: &str, value: &str, color: Color32) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(16., 17.), Sense::hover());
        icon.paint(
            ui.painter(),
            r.center(),
            16.,
            if value == DASH { QUIET } else { color },
        );
        ui.label(RichText::new(title).color(INK).size(13.).strong());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(value)
                    .color(if value == DASH { MUTED } else { color })
                    .size(13.),
            );
        });
    });
}

type Series = (Color32, fn(&Point) -> Option<f32>);
fn chart(ui: &mut Ui, history: &VecDeque<Point>, series: &[Series], scale: f32, height: f32) {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let p = ui.painter_at(r);
    let grid = palette::rgb(0xE4E9EE);
    p.rect_filled(r, 2., palette::rgb(0xFBFCFD));
    p.rect_stroke(r, 2., (1., grid), egui::StrokeKind::Inside);
    for i in 1..10 {
        p.vline(
            r.left() + r.width() * i as f32 / 10.,
            r.y_range(),
            (0.8, grid),
        );
    }
    for i in 1..4 {
        p.hline(
            r.x_range(),
            r.top() + r.height() * i as f32 / 4.,
            (0.8, grid),
        );
    }
    let rect = r.shrink(3.);
    let dx = rect.width() / (history.len().max(12) - 1) as f32;
    // Draw the translucent fills behind both traces, leaving gaps for missing samples.
    let background = p.add(egui::Shape::Noop);
    let mut fill = egui::Mesh::default();
    fill.reserve_vertices(history.len() * series.len() * 2);
    fill.reserve_triangles(history.len() * series.len() * 2);
    for &(color, get) in series {
        let mut previous = None;
        for (i, item) in history.iter().rev().enumerate() {
            let Some(v) = get(item) else {
                previous = None;
                continue;
            };
            let here = pos2(
                rect.right() - dx * i as f32,
                rect.bottom() - rect.height() * (v / scale).clamp(0., 1.),
            );
            let n = fill.vertices.len() as u32;
            fill.colored_vertex(here, color.gamma_multiply(0.21));
            fill.colored_vertex(pos2(here.x, rect.bottom()), color.gamma_multiply(0.035));
            if let Some(prev) = previous {
                fill.add_triangle(n - 2, n - 1, n);
                fill.add_triangle(n, n - 1, n + 1);
                p.line_segment([prev, here], (1.5, color));
            }
            if i == 0 {
                p.circle_filled(here, 2.2, color);
            }
            previous = Some(here);
        }
    }
    if !fill.indices.is_empty() {
        p.set(background, fill);
    }
    if history.is_empty() {
        resp.on_hover_text("等待服务器采样");
    } else {
        resp.on_hover_text(format!("最近 {} 个采样点，右侧为最新值", history.len()));
    }
}

fn rates(ui: &mut Ui, parts: [&str; 2], pair: Option<[f32; 2]>, colors: [Color32; 2]) {
    let value = |i: usize| {
        RichText::new(format!("{}  {}", parts[i], rate(pair, i)))
            .size(12.)
            .color(if pair.is_some() { colors[i] } else { QUIET })
    };
    ui.horizontal(|ui| {
        ui.label(value(0));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(value(1));
        });
    });
}

fn overview(ui: &mut Ui, panel: Option<&Panel>, height: f32) {
    let empty = VecDeque::new();
    let history = panel.map_or(&empty, |p| &p.history);
    let s = panel.and_then(|p| p.sample.as_ref());
    let now = history.back().copied().unwrap_or_default();
    // Leave room for up to two local partitions without pushing them
    // below the fold in the default window.
    let reserved = if s.is_some_and(|s| s.mounts.len() > 1) {
        329.
    } else {
        276.
    };
    let plot = ((height - reserved) / 3.).clamp(30., 136.);
    let cpu = s.map_or_else(|| "CPU".into(), |s| format!("CPU  ·  {} 核", s.cores));
    heading(ui, Icon::Cpu, &cpu, &pct(now.cpu), BLUE);
    chart(ui, history, &[(CHART_BLUE, |p| p.cpu)], 1., plot);
    ui.add_space(6.);
    heading(ui, Icon::Memory, "内存", &pct(now.memory), TEAL);
    chart(ui, history, &[(CHART_GREEN, |p| p.memory)], 1., plot);
    if let Some(s) = s
        && let Some(free) = s.memory.available
    {
        detail(
            ui,
            format!(
                "已用 {} / {}   可用 {}",
                size(s.memory.total - free),
                size(s.memory.total),
                size(free)
            ),
        );
    } else if s.is_some() {
        detail(ui, "未获得内存统计");
    } else {
        detail(ui, "已用  —   /   总计  —");
    }
    ui.add_space(5.);
    heading(ui, Icon::Network, "网络流量", "", QUIET);
    rates(ui, ["↓ 接收", "↑ 发送"], now.net, [TEAL, BLUE]);
    let peak = history
        .iter()
        .filter_map(|p| p.net)
        .flatten()
        .fold(1f32, f32::max);
    chart(
        ui,
        history,
        &[
            (CHART_GREEN, |p| Some(p.net?[0])),
            (CHART_BLUE, |p| Some(p.net?[1])),
        ],
        peak,
        plot + 8.,
    );
    ui.add_space(6.);
    heading(
        ui,
        Icon::Disk,
        "磁盘读写",
        if history.len() == 1 {
            "等待采样"
        } else {
            ""
        },
        QUIET,
    );
    rates(ui, ["读取", "写入"], now.io, [TEAL, BLUE]);
    ui.add_space(4.);
    widgets::rule(ui);
    ui.add_space(4.);
    heading(ui, Icon::Folder, "磁盘分区", "", QUIET);
    if let Some(s) = s {
        if s.mounts.is_empty() {
            detail(ui, "未获得本地分区信息");
        }
        for m in &s.mounts {
            let color = if m.percent >= 90 { RED } else { BLUE };
            let (bar, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), 18.), Sense::hover());
            let mut name = bar;
            name.max.x -= 49.;
            ui.painter_at(name).text(
                name.left_center(),
                egui::Align2::LEFT_CENTER,
                &m.path,
                FontId::proportional(12.),
                INK,
            );
            ui.painter_at(bar).text(
                bar.right_center(),
                egui::Align2::RIGHT_CENTER,
                format!("{}%", m.percent),
                FontId::proportional(12.),
                color,
            );
            response.on_hover_text(format!("{} · {}", m.device, m.path));
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 5.), Sense::hover());
            ui.painter().rect_filled(r, 2., palette::STRIP);
            let mut fill = r;
            fill.set_width(r.width() * m.percent.min(100) as f32 / 100.);
            ui.painter()
                .rect_filled(fill, 2., if m.percent >= 90 { RED } else { CHART_BLUE });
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
    } else {
        detail(
            ui,
            if panel.is_some() {
                "正在读取 Linux 统计…"
            } else {
                "连接后显示分区容量"
            },
        );
    }
}
