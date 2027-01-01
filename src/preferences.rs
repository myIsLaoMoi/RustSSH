use crate::{
    BLUE, INK, QUIET, RED, dialog,
    palette::{self, rgb},
    primary,
};
use eframe::egui::{self, Color32, FontFamily, FontId, RichText};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    Midnight,
    Forest,
    Paper,
    Sand,
}

impl Theme {
    pub const ALL: [(Self, &'static str); 4] = [
        (Self::Midnight, "午夜蓝"),
        (Self::Forest, "深松绿"),
        (Self::Paper, "纸白"),
        (Self::Sand, "暖沙"),
    ];

    pub fn background(self) -> Color32 {
        match self {
            Self::Midnight => palette::NIGHT,
            Self::Forest => rgb(0x112D29),
            Self::Paper => rgb(0xFBFCFC),
            Self::Sand => rgb(0xFBF3E1),
        }
    }
    pub fn foreground(self) -> Color32 {
        match self {
            Self::Midnight => rgb(0xDFECF6),
            Self::Forest => rgb(0xD9EEE5),
            Self::Paper => rgb(0x263440),
            Self::Sand => rgb(0x443D35),
        }
    }
    pub fn light(self) -> bool {
        matches!(self, Self::Paper | Self::Sand)
    }

    pub fn selection(self) -> (Color32, Color32) {
        match self {
            Self::Midnight => (rgb(0x286295), Color32::WHITE),
            Self::Forest => (rgb(0x226755), Color32::WHITE),
            Self::Paper => (rgb(0xBBDDFB), self.foreground()),
            Self::Sand => (rgb(0xECD49F), self.foreground()),
        }
    }

    /// ANSI slots 0–7 and 8–15. Indexed and true-color output above these
    /// sixteen slots is independent of the selected theme.
    pub fn ansi(self, slot: usize) -> Color32 {
        let colors = match self {
            Self::Midnight => &[
                0x08141F, 0xFF9390, 0x80D8A7, 0xF4CE82, 0x79BBFF, 0xD6ADF3, 0x6ED4DA, 0xD1DFEC,
                0x97ADBF, 0xFFAAA6, 0x9DE9BC, 0xFFE39D, 0x9BCEFF, 0xE4C4FF, 0x92EBEF, 0xFFFFFF,
            ],
            Self::Forest => &[
                0x071B18, 0xFF9985, 0x82D6A0, 0xE8CD79, 0x86C1EA, 0xDAADC9, 0x64D4C0, 0xCDE5DB,
                0x93B2A7, 0xFFB39A, 0xABEDB7, 0xFFE899, 0xA2DAFC, 0xEAC6D8, 0x91E8D8, 0xF6FFFA,
            ],
            Self::Paper => &[
                0x19232E, 0xAE3038, 0x136845, 0x885606, 0x155A9C, 0x773F92, 0x076874, 0xE4E8ED,
                0x586878, 0xBC3340, 0x087148, 0x905B07, 0x1467B4, 0x84479F, 0x007479, 0xFFFFFF,
            ],
            Self::Sand => &[
                0x2B261F, 0xA43226, 0x446324, 0x844D04, 0x265986, 0x803F70, 0x07625E, 0xEFE7D6,
                0x6B6155, 0xB4352E, 0x436C26, 0x915106, 0x1A6396, 0x8C416D, 0x086B62, 0xFFFDF4,
            ],
        };
        rgb(colors[slot])
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub theme: Theme,
    pub font: String,
    pub size: u16,
    pub history: usize,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            font: String::new(),
            size: 16,
            history: 10000,
        }
    }
}

fn fonts_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into())).join("Fonts")
}

const FONTS: [(&str, &str); 5] = [
    ("Cascadia Mono", "CascadiaMono.ttf"),
    ("Consolas", "consola.ttf"),
    ("Courier New", "cour.ttf"),
    ("Lucida Console", "lucon.ttf"),
    ("Cascadia Code", "CascadiaCode.ttf"),
];

fn load_font(path: &std::path::Path) -> Option<egui::FontData> {
    use std::os::windows::fs::OpenOptionsExt;
    struct FontFile {
        map: memmap2::Mmap,
        _file: std::fs::File,
    }
    impl AsRef<[u8]> for FontFile {
        fn as_ref(&self) -> &[u8] {
            &self.map
        }
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(path)
        .ok()?;
    // SAFETY: Windows disallows conflicting writable opens while the read-only
    // handle is held. The shared font blob retains the handle for the map's lifetime.
    match unsafe { memmap2::Mmap::map(&file) } {
        Ok(map) => Some(egui::FontData::from_blob(
            std::sync::Arc::new(FontFile { map, _file: file }),
            0,
        )),
        Err(_) => std::fs::read(path).ok().map(egui::FontData::from_owned),
    }
}

pub fn install(fonts: &mut egui::FontDefinitions) {
    let dir = fonts_dir();
    for file in ["msyh.ttc", "simhei.ttf", "simsun.ttc", "Deng.ttf"] {
        if let Some(data) = load_font(&dir.join(file)) {
            fonts.font_data.insert("zh".into(), data.into());
            for family in fonts.families.values_mut() {
                family.push("zh".into());
            }
            break;
        }
    }
    for (name, file) in FONTS {
        if let Some(data) = load_font(&dir.join(file)) {
            let mut family = fonts.families[&FontFamily::Monospace].clone();
            family.insert(0, name.into());
            fonts.font_data.insert(name.into(), data.into());
            fonts.families.insert(FontFamily::Name(name.into()), family);
        }
    }
}

impl Preferences {
    pub fn normalize(&mut self) {
        self.size = self.size.clamp(10, 36);
        self.history = self.history.min(50000);
        if !FONTS.iter().any(|(name, _)| *name == self.font) {
            self.font.clear();
        }
    }
    pub fn font_id(&self, ctx: &egui::Context) -> FontId {
        let family = FontFamily::Name(self.font.as_str().into());
        if !self.font.is_empty() && ctx.fonts(|f| f.definitions().families.contains_key(&family)) {
            FontId::new(self.size as f32, family)
        } else {
            FontId::monospace(self.size as f32)
        }
    }

    fn theme_picker(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let width = (ui.available_width() - ui.spacing().item_spacing.x * 3.) / 4.;
            for (theme, name) in Theme::ALL {
                let (r, response) =
                    ui.allocate_exact_size(egui::vec2(width, 58.), egui::Sense::click());
                if response.clicked() {
                    self.theme = theme;
                }
                let selected = self.theme == theme;
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::Role::RadioButton,
                        ui.is_enabled(),
                        selected,
                        name,
                    )
                });
                let hover = response.hovered() || response.has_focus();
                let p = ui.painter_at(r);
                let (stroke, border) = if selected {
                    (2., palette::ACCENT)
                } else if hover {
                    (1., BLUE)
                } else {
                    (1., palette::BORDER)
                };
                p.rect_filled(r.shrink(2.), 3., theme.background());
                p.rect_stroke(r, 4., (stroke, border), egui::StrokeKind::Inside);
                p.text(
                    r.min + egui::vec2(11., 16.),
                    egui::Align2::LEFT_CENTER,
                    ">_",
                    FontId::monospace(15.),
                    theme.ansi(10),
                );
                for (i, slot) in [4, 6, 3, 1].into_iter().enumerate() {
                    p.circle_filled(
                        r.right_top() + egui::vec2(-49. + i as f32 * 12., 16.),
                        3.8,
                        theme.ansi(slot),
                    );
                }
                p.text(
                    r.left_bottom() + egui::vec2(11., -17.),
                    egui::Align2::LEFT_CENTER,
                    name,
                    FontId::proportional(13.),
                    theme.foreground(),
                );
                if selected {
                    let c = r.right_bottom() - egui::vec2(18., 17.);
                    p.circle_filled(c, 7., BLUE);
                    p.line_segment(
                        [c + egui::vec2(-3.5, 0.), c + egui::vec2(-1., 2.5)],
                        (1.5, Color32::WHITE),
                    );
                    p.line_segment(
                        [c + egui::vec2(-1., 2.5), c + egui::vec2(3.5, -2.5)],
                        (1.5, Color32::WHITE),
                    );
                }
                response.on_hover_cursor(egui::CursorIcon::PointingHand);
            }
        });
    }

    fn preview(&self, ui: &mut egui::Ui) {
        let theme = self.theme;
        let fg = theme.foreground();
        let font = self.font_id(ui.ctx());
        let compact = self.size > 24;
        egui::Frame::NONE
            .fill(theme.background())
            .inner_margin(12)
            .stroke((1., palette::BORDER))
            .corner_radius(4)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 2.;
                for parts in [
                    [
                        (if compact { "guest" } else { "guest@host" }, theme.ansi(10)),
                        (":", fg),
                        ("~", theme.ansi(12)),
                        ("$ 中文 0123", fg),
                    ],
                    [
                        ("docs/  ", theme.ansi(12)),
                        ("run.sh", theme.ansi(2)),
                        ("  ", fg),
                        (if compact { "log" } else { "notes.txt" }, fg),
                    ],
                ] {
                    let mut job = egui::text::LayoutJob::default();
                    for (text, color) in parts {
                        job.append(text, 0., egui::TextFormat::simple(font.clone(), color));
                    }
                    ui.add(egui::Label::new(job).truncate().selectable(false));
                }
            });
    }

    pub fn show(&mut self, ctx: &egui::Context, previous: usize, issue: &str) -> Option<bool> {
        let m = dialog("terminal-settings").show(ctx, |ui| {
            ui.set_width(458.);
            ui.horizontal(|ui| {
                ui.label(RichText::new("终端设置").size(20.).strong().color(INK));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.colored_label(QUIET, "应用到所有会话，并保存在本机");
                });
            });
            ui.separator();
            self.theme_picker(ui);
            ui.add_space(4.);
            ui.horizontal(|ui| {
                ui.label("字体");
                egui::ComboBox::from_id_salt("font")
                    .width(165.)
                    .selected_text(if self.font.is_empty() {
                        "默认等宽字体"
                    } else {
                        &self.font
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.font, String::new(), "默认等宽字体");
                        for (name, _) in FONTS {
                            if ui.fonts(|f| {
                                f.definitions()
                                    .families
                                    .contains_key(&FontFamily::Name(name.into()))
                            }) {
                                ui.selectable_value(&mut self.font, name.into(), name);
                            }
                        }
                    });
                ui.label("字号");
                ui.spacing_mut().slider_width = 128.;
                ui.visuals_mut().widgets.inactive.bg_fill = palette::BORDER;
                ui.visuals_mut().selection.bg_fill = palette::ACCENT;
                ui.add(egui::Slider::new(&mut self.size, 10..=36).trailing_fill(true));
            });
            self.preview(ui);
            ui.add_space(3.);
            ui.horizontal(|ui| {
                ui.label("每个会话保留");
                ui.add(
                    egui::DragValue::new(&mut self.history)
                        .range(0..=50000)
                        .speed(50),
                );
                ui.label("行历史输出");
            });
            if self.history < previous {
                ui.colored_label(RED, "保存后会立即丢弃超出上限的旧输出。");
            } else {
                ui.colored_label(QUIET, "范围 0–50,000 行。按需占用内存，关闭标签后释放。");
            }
            if !issue.is_empty() {
                ui.add(egui::Label::new(RichText::new(issue).color(RED)).truncate())
                    .on_hover_text(issue);
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.set_height(32.);
                if ui.button(RichText::new("恢复默认").color(BLUE)).clicked() {
                    *self = Self::default();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    (
                        ui.add(primary("保存")).clicked(),
                        ui.add(egui::Button::new("取消").min_size(egui::vec2(76., 32.)))
                            .clicked(),
                    )
                })
                .inner
            })
            .inner
        });
        if m.should_close() || m.inner.1 {
            Some(false)
        } else if m.inner.0 {
            Some(true)
        } else {
            None
        }
    }
}
