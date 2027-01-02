//! Content of the independent file windows. Both share the same document header.
use super::*;
use crate::{widgets, window};

fn header(ui: &mut Ui, remote: &str, detail: &str) -> bool {
    let close = window::title_bar(ui, |ui| {
        window::drag(ui, ui.max_rect());
        let (r, _) = ui.allocate_exact_size(vec2(26., 26.), Sense::hover());
        window::mark(ui.painter(), r);
        ui.add_space(4.);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !detail.is_empty() && ui.available_width() >= 260. {
                ui.colored_label(BLUE, detail);
                widgets::divider(ui);
            }
            let name = remote.rsplit('/').next().unwrap_or(remote);
            let path = if ui.available_width() > 280. {
                remote
            } else {
                name
            };
            let (bounds, response) =
                ui.allocate_exact_size(vec2(ui.available_width().max(0.), 24.), Sense::hover());
            widgets::text_cell(ui, bounds, path, 13., INK);
            response.on_hover_text(remote);
        });
    });
    if close {
        ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
    }
    close
}

pub(super) fn editor(ui: &mut Ui, state: &mut EditorState) {
    if header(
        ui,
        &state.remote,
        &format!("{}    ·    UTF-8", state.language),
    ) {
        state.closed = true;
        return;
    }
    egui::Panel::bottom("editor-status")
        .frame(
            Frame::NONE
                .fill(LIGHT)
                .inner_margin(Margin::symmetric(12, 4)),
        )
        .show(ui, |ui| {
            if let Some(err) = &state.error {
                ui.add(egui::Label::new(RichText::new(err).color(RED)).truncate())
                    .on_hover_text(err);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().interact_size.y = 20.;
                if state.error.is_none() {
                    let (r, _) = ui.allocate_exact_size(vec2(8., 12.), Sense::hover());
                    ui.painter().circle_filled(r.center(), 3.5, palette::ONLINE);
                    ui.colored_label(palette::SUCCESS, "修改后自动保存并回传");
                    widgets::divider(ui);
                }
                let path = state.path.display().to_string();
                ui.add(egui::Label::new(RichText::new(&path).color(QUIET).size(12.)).truncate())
                    .on_hover_text(path);
            });
        });
    egui::CentralPanel::default()
        .frame(Frame::NONE.fill(Color32::WHITE))
        .show(ui, |ui| {
            let language = state.language;
            let mut layouter = move |ui: &Ui, text: &dyn egui::TextBuffer, wrap_width: f32| {
                let mut job = highlight(text.as_str(), language);
                job.wrap.max_width = wrap_width;
                ui.fonts_mut(|fonts| fonts.layout_job(job))
            };
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let response = ui.add_sized(
                        ui.available_size(),
                        TextEdit::multiline(&mut state.text)
                            .code_editor()
                            .font(FontId::monospace(14.))
                            .frame(Frame::NONE.inner_margin(Margin::symmetric(14, 12)))
                            .text_color(INK)
                            .desired_width(f32::INFINITY)
                            .layouter(&mut layouter),
                    );
                    if response.changed() {
                        state.error = std::fs::write(&state.path, state.text.as_bytes())
                            .err()
                            .map(|e| format!("本地保存失败：{e}"));
                    }
                });
        });
}

// Measure the native limit in physical pixels even when Windows scaling is enabled.
fn fit_image(area: Rect, size: [usize; 2], pixels_per_point: f32) -> Rect {
    let native = vec2(size[0] as f32, size[1] as f32) / pixels_per_point;
    let scale = (area.size() / native).min_elem().clamp(0., 1.);
    let fitted = native * scale;
    let start =
        ((area.center() - fitted * 0.5).to_vec2() * pixels_per_point).round() / pixels_per_point;
    Rect::from_min_size(start.to_pos2(), fitted)
}

impl PreviewState {
    pub(super) fn decode(bytes: &[u8]) -> Result<Self> {
        let format = image::guess_format(bytes)?;
        let reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
        let (width, height) = reader.into_dimensions()?;
        ensure!(width > 0 && height > 0, "图片尺寸无效");
        // Reject oversized dimensions before allocating a full decoded image.
        ensure!(
            u64::from(width) * u64::from(height) <= 40_000_000,
            "图片像素超过 4000 万，拒绝预览"
        );
        Ok(Self {
            size: [width as usize, height as usize],
            pending: Some(image::load_from_memory_with_format(bytes, format)?),
            ..Default::default()
        })
    }

    fn upload(&mut self, ctx: &egui::Context) {
        let Some(mut decoded) = self.pending.take() else {
            return;
        };
        let limit = ctx.input(|i| i.max_texture_side) as u32;
        if decoded.width().max(decoded.height()) > limit {
            decoded = decoded.thumbnail(limit, limit);
        }
        let size = [decoded.width() as usize, decoded.height() as usize];
        let alpha = decoded.color().has_alpha();
        let pixels = decoded.into_rgba8();
        let image = egui::ColorImage::from_rgba_unmultiplied(size, pixels.as_raw());
        if alpha && image.pixels().iter().any(|p| !p.is_opaque()) {
            // A tiny repeating texture avoids one rectangle per checkerboard tile.
            let light = Color32::WHITE;
            let dark = palette::BORDER;
            let tile = egui::ColorImage::new([2, 2], vec![light, dark, dark, light]);
            self.checker =
                Some(ctx.load_texture("alpha-grid", tile, egui::TextureOptions::NEAREST_REPEAT));
        }
        self.texture =
            Some(ctx.load_texture("remote-image-preview", image, egui::TextureOptions::LINEAR));
    }
}

pub(super) fn image_preview(ui: &mut Ui, remote: &str, state: &mut PreviewState) {
    let detail = if state.error.is_some() {
        String::new()
    } else {
        format!("{} × {} px", state.size[0], state.size[1])
    };
    if header(ui, remote, &detail) {
        state.closed = true;
        return;
    }
    egui::CentralPanel::default()
        .frame(Frame::NONE.fill(palette::STRIP).inner_margin(16))
        .show(ui, |ui| {
            if let Some(err) = &state.error {
                ui.colored_label(RED, err);
                return;
            }
            state.upload(ui.ctx());
            let Some(texture) = &state.texture else {
                return;
            };
            let rect = fit_image(
                ui.available_rect_before_wrap(),
                state.size,
                ui.ctx().pixels_per_point(),
            );
            if rect.is_positive() {
                let p = ui.painter();
                p.rect_stroke(
                    rect,
                    0.,
                    (1., palette::CONTROL_BORDER),
                    egui::StrokeKind::Outside,
                );
                if let Some(tile) = &state.checker {
                    let uv = Rect::from_min_size(egui::Pos2::ZERO, rect.size() / 16.);
                    p.image(tile.id(), rect, uv, Color32::WHITE);
                }
                egui::Image::new(texture).paint_at(ui, rect);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_close_buttons_close_only_their_own_window() {
        let mut edit = EditorState {
            remote: "/notes.md".into(),
            path: "notes.md".into(),
            text: String::new(),
            language: "Markdown",
            error: None,
            closed: false,
        };
        let mut preview = PreviewState::default();
        for is_editor in [true, false] {
            let ctx = egui::Context::default();
            let pos = egui::pos2(353., 22.);
            let mut frame = |events| {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(380., 220.))),
                    events,
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    if is_editor {
                        editor(ui, &mut edit);
                    } else {
                        image_preview(ui, "/image.png", &mut preview);
                    }
                });
                out.textures_delta.clear();
                let commands = &out.viewport_output[&egui::ViewportId::ROOT].commands;
                assert!(!commands.contains(&egui::ViewportCommand::Close));
            };
            frame(vec![]);
            frame(vec![]);
            for pressed in [true, false] {
                frame(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ]);
            }
            assert!(edit.closed);
            assert_eq!(preview.closed, !is_editor);
        }
    }

    #[test]
    fn editor_keeps_input_after_a_local_save_error_and_recovers() {
        use egui::{Event, PointerButton};
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        crate::configure(&ctx);
        let mut state = EditorState {
            remote: "/examples/source.rs".into(),
            path: dir.path().join("unavailable/file.rs"),
            text: String::new(),
            language: "Rust",
            error: None,
            closed: false,
        };
        let frame = |state: &mut EditorState, events| {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(420., 280.))),
                events,
                ..Default::default()
            };
            ctx.run_ui(raw, |ui| editor(ui, state))
                .textures_delta
                .clear();
        };
        frame(&mut state, vec![]);
        let pos = egui::pos2(42., 55.);
        for pressed in [true, false] {
            frame(
                &mut state,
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
        frame(&mut state, vec![Event::Text("let value = ".into())]);
        assert!(state.error.is_some());
        assert_eq!(state.text, "let value = ");
        state.path = dir.path().join("copy.rs");
        frame(&mut state, vec![Event::Text("42;".into())]);
        assert!(state.error.is_none());
        assert_eq!(
            std::fs::read_to_string(state.path).unwrap(),
            "let value = 42;"
        );
    }

    #[test]
    fn preview_caps_at_native_pixels_and_centers_downscaled_images() {
        let area = Rect::from_min_size(egui::pos2(16., 51.), vec2(540., 350.));
        for scale in [1., 1.25, 1.5, 2.] {
            for size in [[128, 128], [3200, 1800], [540, 350], [720, 3000]] {
                let rect = fit_image(area, size, scale);
                let px = rect.size() * scale;
                assert!(px.x <= size[0] as f32 + 0.01 && px.y <= size[1] as f32 + 0.01);
                assert!(rect.center().distance(area.center()) * scale < 0.72);
                assert!(area.expand(0.51).contains_rect(rect));
                assert!((rect.aspect_ratio() - size[0] as f32 / size[1] as f32).abs() < 0.001);
                if size[0] == 128 {
                    assert!((px.x - 128.).abs() < 0.01);
                }
            }
        }
    }

    #[test]
    fn preview_releases_pixels_and_reuses_the_uploaded_texture() {
        let ctx = egui::Context::default();
        let mut state = PreviewState {
            size: [16, 16],
            pending: Some(image::DynamicImage::new_rgba8(16, 16)),
            ..Default::default()
        };
        let mut texture = None;
        for _ in 0..3 {
            ctx.run_ui(Default::default(), |ui| {
                image_preview(ui, "/sample.png", &mut state)
            })
            .textures_delta
            .clear();
            let id = state.texture.as_ref().unwrap().id();
            assert!(state.pending.is_none() && state.checker.is_some());
            assert_eq!(*texture.get_or_insert(id), id);
        }
    }
    #[test]
    fn preview_respects_texture_limit_without_changing_reported_dimensions() {
        let ctx = egui::Context::default();
        let mut state = PreviewState {
            size: [3072, 384],
            pending: Some(image::DynamicImage::new_rgb8(3072, 384)),
            ..Default::default()
        };
        let raw = egui::RawInput {
            max_texture_side: Some(2048),
            ..Default::default()
        };
        ctx.run_ui(raw, |ui| state.upload(ui.ctx()))
            .textures_delta
            .clear();
        assert_eq!(state.size, [3072, 384]);
        assert_eq!(state.texture.unwrap().resolution(), [2048, 256]);
        assert!(state.checker.is_none() && state.pending.is_none());
        assert!(PreviewState::decode(b"invalid").is_err());
    }
}
