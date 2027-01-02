use super::*;
use egui::{Context, Event, Modifiers, PointerButton, Pos2, pos2};

fn frame(panel: &mut Panel, ctx: &Context, modifiers: Modifiers, mut events: Vec<Event>) {
    events.insert(0, Event::ModifiersChanged(modifiers));
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(680., 300.))),
        events,
        ..Default::default()
    };
    ctx.run_ui(input, |ui| {
        panel.file_keys(ctx, 1);
        browser(ui, 1, Some(panel));
    })
    .textures_delta
    .clear();
}

fn setup(n: usize) -> (Panel, Context, Rect) {
    let ctx = Context::default();
    let (mut panel, pipe) = pair(ctx.clone(), "test".into());
    let entries = (0..n)
        .map(|i| Entry {
            name: format!("file-{i}.txt"),
            attr: Attr {
                permissions: Some(0o100644),
                ..Default::default()
            },
        })
        .collect();
    pipe.sink.send(Update::Listing(Ok(("/".into(), entries))));
    panel.poll();
    panel.set_visible(true);
    for _ in 0..2 {
        frame(&mut panel, &ctx, Modifiers::NONE, vec![]);
    }
    let rect = ctx.read_response(list_id(1)).unwrap().rect;
    (panel, ctx, rect)
}

fn button(panel: &mut Panel, ctx: &Context, pos: Pos2, pressed: bool, modifiers: Modifiers) {
    frame(
        panel,
        ctx,
        modifiers,
        vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers,
            },
        ],
    );
}

#[test]
fn marquee_from_empty_space_supports_reverse_append_cancel_and_clear() {
    let (mut panel, ctx, rect) = setup(6);
    let blank = rect.center_bottom() - vec2(0., 8.);
    let row = |i: usize| {
        pos2(
            rect.left() + 180.,
            rect.top() + (i as f32 + 0.5) * ROW_HEIGHT,
        )
    };
    let none = Modifiers::NONE;
    button(&mut panel, &ctx, blank, true, none);
    frame(&mut panel, &ctx, none, vec![Event::PointerMoved(row(4))]);
    assert_eq!(panel.selection_count(), 2);
    button(&mut panel, &ctx, row(4), false, none);
    assert_eq!(
        panel.selected,
        HashSet::from(["file-4.txt".into(), "file-5.txt".into()])
    );

    button(&mut panel, &ctx, row(1), true, Modifiers::CTRL);
    frame(
        &mut panel,
        &ctx,
        Modifiers::CTRL,
        vec![Event::PointerMoved(row(4))],
    );
    assert_eq!(panel.selection_count(), 5);
    button(&mut panel, &ctx, row(2), false, Modifiers::CTRL);
    assert_eq!(panel.selected.len(), 4);
    assert!(panel.selected.contains("file-1.txt") && !panel.selected.contains("file-3.txt"));

    let saved = panel.selected.clone();
    button(&mut panel, &ctx, row(0), true, none);
    frame(&mut panel, &ctx, none, vec![Event::PointerMoved(row(5))]);
    assert_eq!(panel.selection_count(), 6);
    frame(
        &mut panel,
        &ctx,
        none,
        vec![Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: none,
        }],
    );
    button(&mut panel, &ctx, row(5), false, none);
    assert_eq!(panel.selected, saved);
    for pressed in [true, false] {
        button(&mut panel, &ctx, blank, pressed, none);
    }
    assert!(panel.selected.is_empty());
}

#[test]
fn marquee_auto_scrolls_beyond_visible_rows_and_back() {
    let (mut panel, ctx, rect) = setup(1000);
    let start = rect.left_top() + vec2(198., 37.);
    let end = rect.center_bottom() - vec2(0., 1.);
    let none = Modifiers::NONE;
    button(&mut panel, &ctx, start, true, none);
    for _ in 0..32 {
        frame(&mut panel, &ctx, none, vec![Event::PointerMoved(end)]);
    }
    assert!(
        panel.selection_count() > 15,
        "selected {}",
        panel.selection_count()
    );
    for _ in 0..42 {
        frame(
            &mut panel,
            &ctx,
            none,
            vec![Event::PointerMoved(rect.center_top())],
        );
    }
    button(&mut panel, &ctx, rect.center_top(), false, none);
    assert_eq!(
        panel.selected,
        HashSet::from(["file-0.txt".into(), "file-1.txt".into()])
    );
    let bar = rect.right_top() + vec2(-3., 8.);
    button(&mut panel, &ctx, bar, true, none);
    frame(&mut panel, &ctx, none, vec![Event::PointerMoved(end)]);
    assert!(panel.marquee.is_none());
    button(&mut panel, &ctx, end, false, none);
    assert_eq!(panel.selected.len(), 2);
}

#[test]
fn clicking_text_keeps_ctrl_shift_and_dragging_text_does_not_box_select() {
    let (mut panel, ctx, rect) = setup(6);
    let name = |i: usize| rect.left_top() + vec2(40., (i as f32 + 0.5) * ROW_HEIGHT);
    for (row, modifiers) in [
        (0, Modifiers::NONE),
        (3, Modifiers::CTRL),
        (5, Modifiers::SHIFT),
    ] {
        for pressed in [true, false] {
            button(&mut panel, &ctx, name(row), pressed, modifiers);
        }
        assert_eq!(
            panel.selected.len(),
            match row {
                0 => 1,
                3 => 2,
                _ => 3,
            }
        );
    }
    assert!(!panel.selected.contains("file-0.txt"));
    assert!(panel.selected.contains("file-4.txt"));
    let saved = panel.selected.clone();
    button(&mut panel, &ctx, name(0), true, Modifiers::NONE);
    frame(
        &mut panel,
        &ctx,
        Modifiers::NONE,
        vec![Event::PointerMoved(name(5))],
    );
    assert!(panel.marquee.is_none());
    button(&mut panel, &ctx, name(5), false, Modifiers::NONE);
    assert_eq!(panel.selected, saved);
}
