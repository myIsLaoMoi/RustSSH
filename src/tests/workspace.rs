use super::*;
use egui::{Context, Event, Pos2, Vec2};

// Exercise the actual widget layout and input routing, including names that
// appear in more than one place (e.g. the toolbar and the bottom tabs).
type Labels = Vec<(String, Rect)>;

fn draw(app: &mut App, ctx: &Context, size: Vec2, events: Vec<Event>) -> Labels {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| app.frame(ui));
    output.textures_delta.clear();
    output
        .shapes
        .into_iter()
        .filter_map(|clipped| {
            if let egui::Shape::Text(t) = clipped.shape {
                let bounds = t.galley.rect.translate(t.pos.to_vec2());
                if clipped.clip_rect.intersects(bounds) {
                    return Some((t.galley.text().to_owned(), bounds));
                }
            }
            None
        })
        .collect()
}

fn layout(app: &mut App, ctx: &Context) -> Labels {
    draw(app, ctx, vec2(1080., 700.), vec![])
}

fn label(labels: &Labels, name: &str) -> Rect {
    labels
        .iter()
        .rev()
        .find(|(s, _)| s == name)
        .unwrap_or_else(|| panic!("missing {name} in {labels:?}"))
        .1
}

fn click(app: &mut App, ctx: &Context, pos: Pos2) {
    let button = |pressed| Event::PointerButton {
        pos,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: Default::default(),
    };
    ui_frame(app, ctx, vec![Event::PointerMoved(pos), button(true)]);
    ui_frame(app, ctx, vec![button(false)]);
}

#[test]
fn idle_workspace_is_visible_and_resizes_without_a_session() {
    let dir = storage::tests::Temp::new();
    let mut app = App::new(dir.open()).unwrap();
    let ctx = Context::default();
    configure(&ctx);
    for size in [
        vec2(1080., 700.),
        vec2(680., 460.),
        vec2(940., 620.),
        vec2(1366., 768.),
    ] {
        draw(&mut app, &ctx, size, vec![]);
        let output = draw(&mut app, &ctx, size, vec![]);
        let cpu = label(&output, "CPU");
        let title = label(&output, "连接到服务器");
        let files = label(&output, "远程文件");
        let last = label(&output, "修改时间 (UTC)");
        let hidden = label(&output, "隐藏项");
        assert!(cpu.right() < title.left() && title.bottom() < files.top());
        assert!(
            last.right() <= size.x && hidden.right() <= size.x,
            "{size} {last:?} {hidden:?}"
        );
        assert!(label(&output, "连接管理器").right() < label(&output, "Ctrl+T").left());
        assert!(label(&output, "新建连接").right() < label(&output, "Ctrl+N").left());
        assert!(label(&output, "内存").top() > cpu.bottom());
        assert!(!app.blocked() && app.tabs.is_empty());
    }
}

#[test]
fn idle_tabs_and_toolbar_collapse_and_restore_available_terminal_space() {
    let dir = storage::tests::Temp::new();
    let mut app = App::new(dir.open()).unwrap();
    let ctx = Context::default();
    configure(&ctx);
    let initial = layout(&mut app, &ctx);
    let size = app.size;
    click(&mut app, &ctx, label(&initial, "传输任务").center());
    assert_eq!(app.docks().tool, Tool::Tasks);
    let tasks = layout(&mut app, &ctx);
    label(&tasks, "暂无传输任务");
    click(&mut app, &ctx, label(&tasks, "常用命令").center());
    assert_eq!(app.docks().tool, Tool::Commands);
    let cmds = layout(&mut app, &ctx);
    click(&mut app, &ctx, label(&cmds, "远程文件").center());
    assert_eq!(app.docks().tool, Tool::Files);
    let out = layout(&mut app, &ctx);
    for name in ["系统监控", "远程文件"] {
        let toolbar = out
            .iter()
            .find(|(text, r)| text == name && r.top() < 40.)
            .unwrap()
            .1;
        click(&mut app, &ctx, toolbar.center());
    }
    layout(&mut app, &ctx);
    assert!(!app.docks().monitor && app.docks().tool == Tool::Hidden);
    assert!(app.size.0 > size.0 && app.size.1 > size.1);
    app.perform(&ctx, Action::Monitor);
    app.perform(&ctx, Action::Files);
    layout(&mut app, &ctx);
    assert_eq!(app.size, size);
}

#[test]
fn window_close_confirms_active_sessions_even_with_a_dialog_open() {
    let dir = storage::tests::Temp::new();
    let ctx = Context::default();
    configure(&ctx);
    let mut app = recovery_app(&dir, &ctx, Default::default());
    app.perform(&ctx, Action::Batch);
    layout(&mut app, &ctx);
    layout(&mut app, &ctx);
    click(&mut app, &ctx, egui::pos2(1053., 22.));
    assert!(matches!(app.closing, Some(Close::Exit)) && !app.exiting);
    let confirm = layout(&mut app, &ctx);
    label(&confirm, "退出 RustSSH？");
    click(&mut app, &ctx, label(&confirm, "取消").center());
    assert!(app.closing.is_none() && app.tabs[0].live && app.batch.open);
    app.batch.open = false;
    layout(&mut app, &ctx);
    layout(&mut app, &ctx);
    click(&mut app, &ctx, egui::pos2(1053., 22.));
    let confirm = layout(&mut app, &ctx);
    click(&mut app, &ctx, label(&confirm, "确认断开").center());
    assert!(app.exiting);
}

#[test]
fn panels_are_inert_during_host_key_confirmation() {
    let dir = storage::tests::Temp::new();
    let mut app = App::new(dir.open()).unwrap();
    let ctx = Context::default();
    let (profile, auth) = loopback(&app.rt, &mut app.store, false);
    app.start(
        &ctx,
        Request {
            profile,
            secret: Default::default(),
        },
    );
    wait_for(&mut app, &ctx, |a| a.tabs[0].pending());
    layout(&mut app, &ctx);
    let session = app.tabs[0].session.as_ref().unwrap();
    assert!(app.docks().monitor && app.docks().tool == Tool::Files);
    assert!(!session.files.is_visible() && !session.monitor.sampling());
    assert!(!auth.load(Ordering::SeqCst));
}

#[test]
fn collapsed_home_is_inherited_and_reconnect_keeps_tab_layout() {
    let dir = storage::tests::Temp::new();
    let mut app = App::new(dir.open()).unwrap();
    let ctx = Context::default();
    app.perform(&ctx, Action::Monitor);
    app.perform(&ctx, Action::Files);
    let (profile, _) = loopback(&app.rt, &mut app.store, true);
    app.start(
        &ctx,
        Request {
            profile,
            secret: Default::default(),
        },
    );
    wait_for(&mut app, &ctx, |a| a.tabs[0].live);
    let s = app.tabs[0].session.as_ref().unwrap();
    assert!(!s.monitor.sampling() && !s.files.is_visible() && s.files.directory().is_empty());
    app.perform(&ctx, Action::Monitor);
    app.perform(&ctx, Action::Files);
    let loaded = |a: &App| {
        let s = a.tabs[0].session.as_ref().unwrap();
        s.files.listed() && s.monitor.has_data()
    };
    wait_for(&mut app, &ctx, loaded);
    app.close(&ctx, Close::Disconnect(1));
    let offline = layout(&mut app, &ctx);
    label(&offline, "连接后可浏览和传输文件");
    assert!(!offline.iter().any(|(v, _)| v == "hello.txt"));
    app.perform(&ctx, Action::Retry(1));
    wait_for(&mut app, &ctx, loaded);
    app.close(&ctx, Close::One(1));
    assert!(app.tabs.is_empty() && !app.docks().monitor && app.docks().tool == Tool::Hidden);
}

#[test]
fn saved_shortcut_and_directory_tree_open_the_selected_target() {
    let dir = storage::tests::Temp::new();
    let mut app = App::new(dir.open()).unwrap();
    let ctx = Context::default();
    configure(&ctx);
    let (profile, auth) = loopback(&app.rt, &mut app.store, true);
    let first = layout(&mut app, &ctx);
    let row = label(&first, &profile.name);
    assert!(!auth.load(Ordering::SeqCst));
    click(&mut app, &ctx, row.center());
    assert!(app.tabs.is_empty());
    click(&mut app, &ctx, row.center());
    assert_eq!(app.tabs.len(), 1);
    wait_for(&mut app, &ctx, |a| {
        a.tabs[0].session.as_ref().unwrap().files.listed()
    });
    let out = layout(&mut app, &ctx);
    let folders = out
        .iter()
        .filter(|(text, _)| text == "docs")
        .collect::<Vec<_>>();
    assert_eq!(folders.len(), 2);
    assert!(folders[0].1.left() < folders[1].1.left());
    click(&mut app, &ctx, folders[0].1.center());
    wait_for(&mut app, &ctx, |a| {
        a.tabs[0].session.as_ref().unwrap().files.directory() == "/docs"
    });
    label(&layout(&mut app, &ctx), "test.txt");
}

#[test]
fn file_shortcuts_follow_focus_and_plain_delete_preserves_nonempty_folders() {
    let dir = storage::tests::Temp::new();
    let ctx = Context::default();
    configure(&ctx);
    let mut app = recovery_app(&dir, &ctx, Arc::default());
    wait_for(&mut app, &ctx, |a| {
        a.tabs[0].session.as_ref().unwrap().files.listed()
    });
    layout(&mut app, &ctx);
    let row = label(&layout(&mut app, &ctx), "hello.txt").center();
    click(&mut app, &ctx, row);
    assert!(ctx.memory(|m| m.has_focus(files::list_id(app.active))));
    let terminal = app.splits.visible[0].1.center();
    click(&mut app, &ctx, terminal);
    let mut released = press(Key::Delete, egui::Modifiers::NONE);
    if let Event::Key { pressed, .. } = &mut released {
        *pressed = false;
    }
    ui_frame(
        &mut app,
        &ctx,
        vec![press(Key::Delete, egui::Modifiers::NONE), released],
    );
    assert!(!app.blocked());
    click(&mut app, &ctx, row);
    ui_frame(&mut app, &ctx, vec![press(Key::A, egui::Modifiers::CTRL)]);
    ui_frame(
        &mut app,
        &ctx,
        vec![press(Key::Delete, egui::Modifiers::NONE)],
    );
    let prompt = layout(&mut app, &ctx);
    label(&prompt, "删除 3 项？");
    label(&prompt, "/docs");
    label(&prompt, "/hello.txt");
    assert!(!prompt.iter().any(|(text, _)| text == "/.config"));
    click(&mut app, &ctx, label(&prompt, "确认删除").center());
    wait_for(&mut app, &ctx, |a| {
        a.tabs[0].pending() && !a.tabs[0].session.as_ref().unwrap().files.listed()
    });
    layout(&mut app, &ctx);
    let result = layout(&mut app, &ctx);
    label(&result, "删除成功 2 项 · 跳过 1 · 失败 0");
    label(&result, "docs");
    assert!(!result.iter().any(|(text, _)| text == "hello.txt"));
}

#[test]
fn recursive_delete_needs_a_directory_and_explicit_confirmation() {
    let dir = storage::tests::Temp::new();
    let ctx = Context::default();
    configure(&ctx);
    let mut app = recovery_app(&dir, &ctx, Arc::default());
    wait_for(&mut app, &ctx, |a| {
        a.tabs[0].session.as_ref().unwrap().files.listed()
    });
    let menu = |app: &mut App, name| {
        let pos = label(&layout(app, &ctx), name).center();
        for pressed in [true, false] {
            ui_frame(
                app,
                &ctx,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Secondary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
            );
        }
        layout(app, &ctx)
    };
    layout(&mut app, &ctx);
    let file_menu = menu(&mut app, "hello.txt");
    label(&file_menu, "删除");
    let recursive = "递归删除（包含目录内容）";
    assert!(!file_menu.iter().any(|(s, _)| s == recursive));
    ui_frame(
        &mut app,
        &ctx,
        vec![press(Key::Escape, egui::Modifiers::NONE)],
    );
    let directory_menu = menu(&mut app, "docs");
    click(&mut app, &ctx, label(&directory_menu, recursive).center());
    let prompt = layout(&mut app, &ctx);
    label(&prompt, "确认递归删除？");
    label(&prompt, "/docs");
    assert!(app.tabs[0].session.as_ref().unwrap().files.listed());
    click(&mut app, &ctx, label(&prompt, "确认递归删除").center());
    wait_for(&mut app, &ctx, |a| {
        !a.tabs[0].session.as_ref().unwrap().files.listed()
    });
    let result = layout(&mut app, &ctx);
    label(&result, "删除成功 1 项 · 跳过 0 · 失败 0");
    label(&result, "hello.txt");
    assert!(!result.iter().any(|(text, _)| text == "docs"));
}

#[test]
fn compact_bottom_tabs_keep_identical_terminal_dimensions() {
    let dir = storage::tests::Temp::new();
    let mut app = App::new(dir.open()).unwrap();
    let ctx = Context::default();
    configure(&ctx);
    app.store
        .save_commands(vec![
            commands::Command {
                name: "时间".into(),
                text: "date".into(),
                ..Default::default()
            };
            8
        ])
        .unwrap();
    let size = vec2(680., 460.);
    draw(&mut app, &ctx, size, vec![]);
    let expected = app.size;
    for view in [
        Tool::Commands,
        Tool::Files,
        Tool::Tasks,
        Tool::Commands,
        Tool::Files,
    ] {
        app.perform(&ctx, Action::Tool(view));
        for _ in 0..3 {
            let labels = draw(&mut app, &ctx, size, vec![]);
            if view == Tool::Commands {
                let command = labels.iter().find(|(text, _)| text == "date").unwrap().1;
                assert!(command.bottom() < size.y - 30.);
            }
            assert_eq!(app.size, expected, "{view:?}");
        }
    }
}

#[test]
fn startup_list_respects_opt_out_and_leaves_full_manager_accessible() {
    let dir = storage::tests::Temp::new();
    let mut store = dir.open();
    store.startup(false).unwrap();
    let mut app = App::new(store).unwrap();
    let (profile, auth) = loopback(&app.rt, &mut app.store, true);
    let ctx = Context::default();
    configure(&ctx);
    let first = layout(&mut app, &ctx);
    assert!(!first.iter().any(|(s, _)| s == &profile.name));
    click(&mut app, &ctx, label(&first, "连接管理器").center());
    assert!(app.manager.visible);
    layout(&mut app, &ctx);
    label(&layout(&mut app, &ctx), &profile.name);
    assert!(!auth.load(Ordering::SeqCst));
}

#[test]
fn drop_opens_only_the_target_pane_and_refreshes_after_confirmed_upload() {
    #[derive(Debug)]
    struct File(std::path::PathBuf);
    impl egui::DroppedFile for File {
        fn path(&self) -> &std::path::Path {
            &self.0
        }
        fn bytes(&self) -> Result<Vec<u8>, String> {
            std::fs::read(&self.0).map_err(|e| e.to_string())
        }
    }
    let dir = storage::tests::Temp::new();
    let ctx = Context::default();
    configure(&ctx);
    let mut app = recovery_app(&dir, &ctx, Arc::default());
    wait_for(&mut app, &ctx, |a| {
        a.tabs[0].session.as_ref().unwrap().files.listed()
    });
    app.perform(&ctx, Action::Commands);
    app.perform(&ctx, Action::Split(Axis::Columns, None));
    wait_for(&mut app, &ctx, |a| a.tabs[1].live);
    layout(&mut app, &ctx);
    assert_eq!(app.active, 2);
    let pos = app.splits.visible[0].1.center();
    let path = dir.0.join("upload.txt");
    std::fs::write(&path, b"fixture").unwrap();
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1080., 700.))),
        dropped_files: vec![Arc::new(File(path))],
        events: vec![Event::PointerMoved(pos)],
        ..Default::default()
    };
    ctx.run_ui(input, |ui| app.frame(ui)).textures_delta.clear();
    assert_eq!(app.active, 1);
    assert_eq!(app.docks().tool, Tool::Files);
    assert!(!app.tabs[1].pending());
    assert!(app.tabs[0].pending());
    assert_eq!(app.tabs[0].session.as_ref().unwrap().files.running(), 0);
    let confirm = layout(&mut app, &ctx);
    label(&confirm, "远程目录  /");
    click(&mut app, &ctx, label(&confirm, "开始上传").center());
    wait_for(&mut app, &ctx, |a| {
        a.docks().tool == Tool::Tasks && a.tabs[0].session.as_ref().unwrap().files.running() == 0
    });
    let queue = layout(&mut app, &ctx);
    label(&queue, "已完成");
    label(&queue, "上传    upload.txt");
    click(&mut app, &ctx, label(&queue, "远程文件").center());
    wait_for(&mut app, &ctx, |a| {
        !a.tabs[0].session.as_ref().unwrap().files.listed()
    });
    label(&layout(&mut app, &ctx), "upload.txt");
    assert!(!app.tabs[1].pending());
}

#[test]
fn compact_new_connection_keeps_credentials_above_the_action_bar() {
    let dir = storage::tests::Temp::new();
    let mut app = App::new(dir.open()).unwrap();
    let ctx = Context::default();
    configure(&ctx);
    app.perform(&ctx, Action::New);
    let size = vec2(680., 460.);
    draw(&mut app, &ctx, size, vec![]);
    let modal = draw(&mut app, &ctx, size, vec![]);
    let host = label(&modal, "IP 地址或主机名");
    let port = label(&modal, "端口");
    assert!(host.right() < port.left() && (host.center().y - port.center().y).abs() < 3.);
    let password = label(&modal, "可在连接时输入");
    let save = label(&modal, "保存并连接");
    assert!(password.top() > port.bottom() && password.bottom() < save.top());
    assert!(save.bottom() < size.y);
}

#[test]
fn theme_cards_preview_cancel_and_persist_at_minimum_window_size() {
    use crate::preferences::Theme;
    let dir = storage::tests::Temp::new();
    let ctx = Context::default();
    configure(&ctx);
    let mut app = App::new(dir.open()).unwrap();
    let size = vec2(680., 460.);
    let frame = |app: &mut App| draw(app, &ctx, size, vec![]);
    let select = |app: &mut App, name: &str| {
        let bounds = label(&frame(app), name);
        assert!(Rect::from_min_size(Pos2::ZERO, size).contains_rect(bounds));
        let pos = bounds.center();
        for pressed in [true, false] {
            draw(
                app,
                &ctx,
                size,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        pressed,
                        button: egui::PointerButton::Primary,
                        modifiers: Default::default(),
                    },
                ],
            );
        }
    };
    app.perform(&ctx, Action::Settings);
    app.prefs.as_mut().unwrap().size = 36;
    frame(&mut app);
    for (theme, name) in Theme::ALL {
        select(&mut app, name);
        assert!(app.prefs.as_ref().unwrap().theme == theme);
        assert!(app.store.settings.terminal.theme == Theme::Midnight);
        let out = frame(&mut app);
        let preview = label(&out, "guest:~$ 中文 0123");
        assert!(preview.bottom() < label(&out, "保存").top());
    }
    select(&mut app, "取消");
    assert!(app.prefs.is_none());
    assert!(app.store.settings.terminal.theme == Theme::Midnight);
    assert_eq!(app.store.settings.terminal.size, 16);
    app.perform(&ctx, Action::Settings);
    frame(&mut app);
    select(&mut app, "纸白");
    select(&mut app, "保存");
    assert!(app.prefs.is_none());
    assert!(app.store.settings.terminal.theme == Theme::Paper);
    drop(app);
    assert!(dir.open().settings.terminal.theme == Theme::Paper);
}

#[test]
fn connection_context_menu_keeps_the_selected_target() {
    let dir = storage::tests::Temp::new();
    let ctx = Context::default();
    configure(&ctx);
    let mut app = App::new(dir.open()).unwrap();
    for name in ["第一项", "第二项"] {
        let p = storage::Profile {
            host: "server.example.test".into(),
            name: name.into(),
            user: "user".into(),
            port: 22,
            ..Default::default()
        };
        app.store.update(|c| c.save(p)).unwrap();
    }
    app.perform(&ctx, Action::Manager);
    layout(&mut app, &ctx);
    let pos = label(&layout(&mut app, &ctx), "第二项").center();
    for pressed in [true, false] {
        ui_frame(
            &mut app,
            &ctx,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    pressed,
                    button: egui::PointerButton::Secondary,
                    modifiers: Default::default(),
                },
            ],
        );
    }
    let menu = layout(&mut app, &ctx);
    label(&menu, "复制连接");
    click(&mut app, &ctx, label(&menu, "加入收藏").center());
    assert!(!app.store.catalog.profiles[0].favorite);
    assert!(app.store.catalog.profiles[1].favorite);
    assert!(app.manager.visible && !egui::Popup::is_any_open(&ctx));
}
