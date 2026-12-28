use crate::{BLUE, QUIET, RED, dialog, primary};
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
    pub fn background(self) -> Color32 {
        match self {
            Self::Midnight => crate::terminal::BG,
            Self::Forest => Color32::from_rgb(15, 38, 37),
            Self::Paper => Color32::from_rgb(248, 250, 253),
            Self::Sand => Color32::from_rgb(253, 246, 227),
        }
    }
    pub fn foreground(self) -> Color32 {
        match self {
            Self::Midnight => Color32::from_rgb(220, 229, 240),
            Self::Forest => Color32::from_rgb(206, 239, 220),
            Self::Paper => Color32::from_rgb(28, 43, 66),
            Self::Sand => Color32::from_rgb(70, 78, 75),
        }
    }
    pub fn light(self) -> bool {
        matches!(self, Self::Paper | Self::Sand)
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

    pub fn show(&mut self, ctx: &egui::Context, previous: usize, issue: &str) -> Option<bool> {
        let m = dialog("terminal-settings").show(ctx, |ui| {
            ui.set_width(458.);
            ui.heading("终端设置");
            ui.colored_label(QUIET, "应用到所有会话，并保存在本机");
            ui.horizontal(|ui| {
                ui.label("配色");
                for (theme, name) in [
                    (Theme::Midnight, "午夜蓝"),
                    (Theme::Forest, "深松绿"),
                    (Theme::Paper, "纸白"),
                    (Theme::Sand, "暖沙"),
                ] {
                    ui.selectable_value(&mut self.theme, theme, name);
                }
            });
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
                ui.add(egui::Slider::new(&mut self.size, 10..=36));
            });
            egui::Frame::NONE
                .fill(self.theme.background())
                .inner_margin(12)
                .corner_radius(5)
                .show(ui, |ui| {
                    ui.set_min_width(430.);
                    ui.add(
                        egui::Label::new(
                            RichText::new("guest ~ $  RustSSH  中文 0123")
                                .font(self.font_id(ctx))
                                .color(self.theme.foreground()),
                        )
                        .truncate(),
                    );
                });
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
                ui.colored_label(RED, issue);
            }
            ui.horizontal(|ui| {
                if ui.button(RichText::new("恢复默认").color(BLUE)).clicked() {
                    *self = Self::default();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    (
                        ui.add(primary("保存")).clicked(),
                        ui.button("  取消  ").clicked(),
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
