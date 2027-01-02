use super::*;
use egui::{Context, Event, Pos2, ViewportId, pos2};

fn frame(
    ctx: &Context,
    maximized: bool,
    events: Vec<Event>,
    mut content: impl FnMut(&mut Ui),
) -> Vec<ViewportCommand> {
    let mut input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(680., 460.))),
        events,
        ..Default::default()
    };
    input
        .viewports
        .get_mut(&ViewportId::ROOT)
        .unwrap()
        .maximized = Some(maximized);
    let mut out = ctx.run_ui(input, |ui| content(ui));
    out.textures_delta.clear();
    out.viewport_output
        .remove(&ViewportId::ROOT)
        .unwrap()
        .commands
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    }
}

fn error_window(ui: &mut Ui) {
    crate::StartupError("测试错误".into()).show(ui);
}

#[test]
fn title_buttons_dispatch_to_the_current_window_and_reach_the_maximized_corner() {
    for (maximized, pos, expected) in [
        (false, pos2(574., 22.), ViewportCommand::Minimized(true)),
        (false, pos2(614., 22.), ViewportCommand::Maximized(true)),
        (true, pos2(614., 22.), ViewportCommand::Maximized(false)),
        (false, pos2(653., 22.), ViewportCommand::Close),
        (true, pos2(679., 0.), ViewportCommand::Close),
    ] {
        let ctx = Context::default();
        let run = |events| frame(&ctx, maximized, events, error_window);
        run(vec![]);
        run(vec![]);
        assert!(run(vec![Event::PointerMoved(pos), button(pos, true)]).is_empty());
        assert_eq!(run(vec![button(pos, false)]), [expected], "{pos:?}");
    }
}

#[test]
fn dragging_and_double_clicking_the_title_work_on_the_brand_and_empty_space() {
    for origin in [pos2(47., 22.), pos2(350., 22.)] {
        for maximized in [false, true] {
            let ctx = Context::default();
            let run = |events| frame(&ctx, maximized, events, error_window);
            run(vec![]);
            run(vec![]);
            let press = || vec![Event::PointerMoved(origin), button(origin, true)];
            run(press());
            assert!(run(vec![button(origin, false)]).is_empty());
            run(press());
            assert_eq!(
                run(vec![button(origin, false)]),
                [ViewportCommand::Maximized(!maximized)]
            );
            run(press());
            assert_eq!(
                run(vec![Event::PointerMoved(origin + vec2(36., 8.))]),
                [ViewportCommand::StartDrag]
            );
        }
    }
}

#[test]
fn workspace_buttons_do_not_start_a_drag_and_toolbar_gaps_still_move_the_window() {
    let dir = crate::storage::tests::Temp::new();
    let ctx = Context::default();
    crate::configure(&ctx);
    let mut app = crate::App::new(dir.open()).unwrap();
    let mut run = |events| frame(&ctx, false, events, |ui| app.frame(ui));
    run(vec![]);
    run(vec![]);
    for (x, drag) in [
        (24., true),
        (183., false),
        (346., true),
        (452., false),
        (574., false),
    ] {
        let origin = pos2(x, 22.);
        let end = origin + vec2(0., 28.);
        run(vec![Event::PointerMoved(origin), button(origin, true)]);
        let commands = run(vec![Event::PointerMoved(end)]);
        assert_eq!(
            commands.contains(&ViewportCommand::StartDrag),
            drag,
            "{origin:?}"
        );
        run(vec![button(end, false)]);
    }
    assert!(!app.blocked());
}

#[test]
fn every_edge_and_corner_resizes_only_while_restored() {
    use ResizeDirection::*;
    for (pos, direction) in [
        (pos2(300., 2.), North),
        (pos2(300., 459.), South),
        (pos2(679., 170.), East),
        (pos2(2., 170.), West),
        (pos2(2., 2.), NorthWest),
        (pos2(679., 2.), NorthEast),
        (pos2(2., 459.), SouthWest),
        (pos2(679., 459.), SouthEast),
    ] {
        for maximized in [false, true] {
            let ctx = Context::default();
            let run = |events| frame(&ctx, maximized, events, error_window);
            run(vec![]);
            run(vec![]);
            let commands = run(vec![Event::PointerMoved(pos), button(pos, true)]);
            if maximized {
                assert!(commands.is_empty());
            } else {
                assert_eq!(commands, [ViewportCommand::BeginResize(direction)]);
            }
        }
    }
}

#[test]
fn custom_chrome_uses_the_same_icon_for_every_viewport() {
    let main = viewport("RustSSH");
    let editor = viewport("编辑");
    assert_eq!(main.decorations, Some(false));
    assert_eq!(main.resizable, Some(true));
    assert!(Arc::ptr_eq(
        main.icon.as_ref().unwrap(),
        editor.icon.as_ref().unwrap()
    ));
    let ico = include_bytes!("../../assets/rustssh.ico");
    let png = include_bytes!("../../assets/rustssh.png");
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    let (entries, _) = ico[6..6 + count * 16].as_chunks::<16>();
    for size in [16, 20, 24, 32, 48, 64, 128, 0] {
        let entry = entries.iter().find(|row| row[..2] == [size, size]).unwrap();
        let len = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
        let start = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
        let data = &ico[start..start + len];
        let icon = eframe::icon_data::from_png_bytes(data).unwrap();
        let pixels = if size == 0 { 256 } else { u32::from(size) };
        assert_eq!([icon.width, icon.height], [pixels, pixels]);
        if size == 0 {
            assert_eq!(data, png);
        }
    }
}
