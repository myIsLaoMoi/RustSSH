use super::*;

fn key(app: &mut App, ctx: &egui::Context, key: Key) {
    let down = press(key, egui::Modifiers::CTRL | egui::Modifiers::SHIFT);
    let mut up = down.clone();
    if let egui::Event::Key { pressed, .. } = &mut up {
        *pressed = false;
    }
    ui_frame(app, ctx, vec![down, up]);
}
fn pointer(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    }
}

#[test]
fn split_input_and_resize_are_per_shell() {
    let dir = storage::tests::Temp::new();
    let ctx = egui::Context::default();
    let mut app = recovery_app(&dir, &ctx, Arc::default());
    ui_frame(&mut app, &ctx, vec![]);
    key(&mut app, &ctx, Key::E);
    wait_for(&mut app, &ctx, |a| {
        a.tabs.len() == 2 && a.tabs.iter().all(|t| t.live)
    });
    ui_frame(&mut app, &ctx, vec![]);
    let left = app.splits.visible[0].1;
    let right = app.splits.visible[1].1;
    assert!(left.right() < right.left() && left.height() == right.height());
    assert_eq!(app.active, 2);
    ui_frame(&mut app, &ctx, vec![egui::Event::Text("right-only".into())]);
    let pos = left.center();
    ui_frame(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(pos), pointer(pos, true)],
    );
    ui_frame(&mut app, &ctx, vec![pointer(pos, false)]);
    assert_eq!(app.active, 1);
    ui_frame(&mut app, &ctx, vec![egui::Event::Paste("left-only".into())]);
    wait_for(&mut app, &ctx, |a| {
        a.tabs[0].terminal.contents().contains("left-only")
            && a.tabs[1].terminal.contents().contains("right-only")
    });
    assert!(!app.tabs[0].terminal.contents().contains("right-only"));
    assert!(!app.tabs[1].terminal.contents().contains("left-only"));
    let mid = left.right_center().lerp(right.left_center(), 0.5);
    let dest = mid + vec2(95., 0.);
    ui_frame(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(mid), pointer(mid, true)],
    );
    ui_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(dest)]);
    ui_frame(&mut app, &ctx, vec![pointer(dest, false)]);
    let adjusted = app.splits.visible.clone();
    assert!(adjusted[0].1.width() > left.width() + 80., "{adjusted:?}");
    let (cols, rows) = app.tabs[0].terminal.size;
    let (other, h) = app.tabs[1].terminal.size;
    assert!(cols > other && rows == h);
    wait_for(&mut app, &ctx, |a| {
        a.tabs[0]
            .terminal
            .contents()
            .contains(&format!("{cols}x{rows}"))
            && a.tabs[1]
                .terminal
                .contents()
                .contains(&format!("{other}x{h}"))
    });
    key(&mut app, &ctx, Key::M);
    assert_eq!(app.splits.visible.len(), 1);
    assert!(app.tabs[0].terminal.size.0 > cols);
    key(&mut app, &ctx, Key::M);
    assert_eq!(app.splits.visible, adjusted);
    key(&mut app, &ctx, Key::J);
    assert_eq!(app.active, 2);
    key(&mut app, &ctx, Key::U);
    assert_eq!(app.splits.visible.len(), 1);
    assert!(app.tabs.iter().all(|t| t.live && !app.splits.grouped(t.id)));
}

#[test]
fn split_existing_hosts_nested_close_and_reorder() {
    let dir = storage::tests::Temp::new();
    let ctx = egui::Context::default();
    let mut app = recovery_app(&dir, &ctx, Arc::default());
    let (other, _) = loopback(&app.rt, &mut app.store, true);
    app.start(
        &ctx,
        Request {
            profile: other,
            secret: Default::default(),
        },
    );
    wait_for(&mut app, &ctx, |a| a.tabs[1].live);
    let original = app.tabs[0].session.as_ref().unwrap().input.clone();
    app.perform(&ctx, Action::Split(Axis::Columns, Some(1)));
    assert_eq!(app.tabs.len(), 2);
    assert_ne!(app.tabs[0].profile.port, app.tabs[1].profile.port);
    assert!(original.same_channel(&app.tabs[0].session.as_ref().unwrap().input));
    key(&mut app, &ctx, Key::O);
    wait_for(&mut app, &ctx, |a| {
        a.tabs.len() == 3 && a.tabs.iter().all(|t| t.live)
    });
    ui_frame(&mut app, &ctx, vec![]);
    let layout = app.splits.visible.clone();
    let [(2, left), (1, top), (3, bottom)] = layout.as_slice() else {
        panic!("{layout:?}")
    };
    assert!(top.bottom() < bottom.top() && left.right() < top.left());
    assert_eq!(app.tabs[0].profile.port, app.tabs[2].profile.port);
    app.perform(&ctx, Action::Move(3, 1));
    ui_frame(&mut app, &ctx, vec![]);
    assert_eq!(app.splits.visible, layout);
    key(&mut app, &ctx, Key::W);
    assert_eq!(app.tabs.len(), 3);
    let close = app.closing.take().unwrap();
    app.close(&ctx, close);
    ui_frame(&mut app, &ctx, vec![]);
    assert_eq!(app.splits.visible.len(), 2);
    assert_eq!(app.splits.visible[1].1.height(), left.height());
    assert!(app.tabs.iter().all(|t| t.live));
    app.close(&ctx, Close::Others(1));
    assert_eq!(app.active, 1);
    assert!(!app.splits.grouped(1));
    assert!(!original.is_closed());
}

#[test]
fn split_held_shortcut_vertical_drag_and_background_reconnect() {
    let dir = storage::tests::Temp::new();
    let ctx = egui::Context::default();
    let mut app = recovery_app(&dir, &ctx, Arc::default());
    let mods = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
    ui_frame(&mut app, &ctx, vec![press(Key::O, mods)]);
    wait_for(&mut app, &ctx, |a| a.tabs[1].live);
    ui_frame(&mut app, &ctx, vec![press(Key::O, mods)]);
    assert_eq!(app.tabs.len(), 2);
    let top = app.splits.visible[0].1;
    let bottom = app.splits.visible[1].1;
    let mid = top.center_bottom().lerp(bottom.center_top(), 0.5);
    let dest = mid + vec2(0., 70.);
    ui_frame(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(mid), pointer(mid, true)],
    );
    ui_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(dest)]);
    ui_frame(&mut app, &ctx, vec![pointer(dest, false)]);
    let adjusted = app.splits.visible.clone();
    assert!(adjusted[0].1.height() > top.height() + 60.);
    assert!(app.tabs[0].terminal.size.1 > app.tabs[1].terminal.size.1);
    let original = app.tabs[1].session.as_ref().unwrap().input.clone();
    app.tabs[0].send(b"fixture-drop-transport".to_vec());
    wait_for(&mut app, &ctx, |a| a.tabs[0].waiting());
    ui_frame(
        &mut app,
        &ctx,
        vec![egui::Event::Text("uninterrupted".into())],
    );
    wait_for(&mut app, &ctx, |a| {
        a.tabs[1].terminal.contents().contains("uninterrupted")
    });
    app.tabs[0].reconnect_if_due(
        &ctx,
        app.rt.handle(),
        &app.store,
        std::time::Instant::now() + Duration::from_secs(3),
        true,
    );
    wait_for(&mut app, &ctx, |a| a.tabs[0].live);
    ui_frame(&mut app, &ctx, vec![]);
    assert_eq!(app.active, 2);
    assert_eq!(app.splits.visible, adjusted);
    assert!(original.same_channel(&app.tabs[1].session.as_ref().unwrap().input));
    assert!(!app.tabs[0].terminal.contents().contains("uninterrupted"));
}

#[test]
fn split_monitor_only_collects_for_focused_pane() {
    let dir = storage::tests::Temp::new();
    let ctx = egui::Context::default();
    let mut app = recovery_app(&dir, &ctx, Arc::default());
    assert!(app.docks().monitor);
    let has_data = |a: &App| a.tabs[0].session.as_ref().unwrap().monitor.has_data();
    wait_for(&mut app, &ctx, has_data);
    key(&mut app, &ctx, Key::E);
    wait_for(&mut app, &ctx, |a| a.tabs[1].live);
    assert_eq!(app.splits.visible.len(), 2);
    assert!(!has_data(&app));
    key(&mut app, &ctx, Key::J);
    wait_for(&mut app, &ctx, has_data);
    assert_eq!(app.active, 1);
    assert_eq!(app.splits.visible.len(), 2);
}

#[test]
fn split_small_window_and_multiple_groups_remain_independent() {
    let mut view = Splits::default();
    let ctx = egui::Context::default();
    view.join(1, 2, Axis::Rows);
    view.join(3, 4, Axis::Columns);
    view.join(1, 4, Axis::Columns);
    view.join(2, 5, Axis::Columns);
    assert_eq!(view.next(2), Some(5));
    assert_eq!(view.next(4), Some(3));
    let layout = |view: &mut Splits, size| {
        ctx.run_ui(Default::default(), |ui| {
            view.layout(ui, 2, Rect::from_min_size(egui::Pos2::ZERO, size), false);
        })
        .textures_delta
        .clear();
    };
    layout(&mut view, vec2(320., 150.));
    assert_eq!(view.visible.len(), 1);
    assert_eq!(view.visible[0].0, 2);
    layout(&mut view, vec2(800., 500.));
    assert_eq!(view.visible.len(), 3);
    view.maximized = Some(2);
    view.retain(|id| id != 1 && id != 5);
    assert!(view.maximized.is_none());
    assert!(!view.grouped(2));
    assert_eq!(view.next(3), Some(4));
}
