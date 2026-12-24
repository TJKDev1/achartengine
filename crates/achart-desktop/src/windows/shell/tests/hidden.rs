//! Tests of title-bar marks and dropdown listing for hidden panels with permissions (#332).

use achart_abi::panel::Cursor;
use achart_chart::testing::leaves;
use achart_core::{NodeId, Owner as GraphOwner, WindowId};
use achart_draw::input::{
    Button, Input, Key, Modifiers, NamedKey, PointerAction, TouchEvent, TouchPhase, WheelDelta,
    WheelEvent,
};
use achart_draw::theme::{LengthToken, Mode, Theme};
use achart_draw::{Command, Point, Rect};
use achart_host::manifest::Permission;
use achart_host::read_manifest;
use winit::dpi::LogicalSize;

use super::calls::undo;
use super::{App, key_press, moved, pointer, press, rect, release, secondary, texts};
use crate::YourDefaults;
use crate::host::Estimate;
use crate::host::tests::{form_settings, no_settings, wasm};
use crate::windows::Placement;
use crate::windows::shell::{HiddenMarks, draw_hidden_marks, hidden_marks_input};
use crate::{HiddenPanel, PlacedPanel, Subject, WindowKey};

pub(super) fn mark_center(app: &App, key: WindowKey, index: usize) -> Point {
    let (_, r) = app
        .windows
        .window(key)
        .unwrap()
        .panel_state
        .hidden_marks
        .marks()[index];
    Point::new(r.x + r.width * 0.5, r.y + r.height * 0.5)
}

#[test]
fn hidden_panel_with_permission_is_marked_and_listed_in_title_bar() {
    let mut app = App::new("hidden-privileged-panel", true);
    let (key, _) = app.chart_window();
    let title_bar = rect(100.0, 0.0, 400.0, 30.0);
    app.windows.set_title_bar(key, Some(title_bar)).unwrap();
    let panel = app.panel(key);
    app.draw(key);
    assert!(
        app.windows
            .hidden_privileged_panels(&app.host, key)
            .is_empty(),
        "visible panel is not marked"
    );
    assert!(app.windows.shell_command(&mut app.host, key, "hide-panels"));
    let drawn = app.draw(key);
    let hidden = app.windows.hidden_privileged_panels(&app.host, key);
    assert_eq!(hidden.len(), 1);
    assert_eq!(hidden[0].node, panel);
    assert_eq!(hidden[0].plugin, "test.panel");
    assert_eq!(
        hidden[0].permissions,
        vec![Permission::Storage, Permission::Clipboard]
    );
    let marks = app
        .windows
        .window(key)
        .unwrap()
        .panel_state
        .hidden_marks
        .marks();
    assert_eq!(
        marks.len(),
        1,
        "one mark drawn for the hidden privileged panel"
    );
    assert!(
        marks[0].1.x >= title_bar.x + title_bar.width,
        "mark sits in host title bar"
    );
    assert!(
        marks[0].1.y < title_bar.y + title_bar.height,
        "mark sits vertically inside title bar"
    );
    assert!(
        !texts(&drawn).contains(&"Hidden panels with permissions".to_owned()),
        "list starts closed"
    );
}

#[test]
fn clicking_mark_opens_list_and_escape_or_outside_click_closes_it() {
    let mut app = App::new("hidden-marks-interact", true);
    let (key, _) = app.chart_window();
    let _panel = app.panel(key);
    assert!(app.windows.shell_command(&mut app.host, key, "hide-panels"));
    app.draw(key);
    let at = mark_center(&app, key, 0);
    app.input(key, &moved(at.x, at.y));
    assert_eq!(app.windows.cursor(key), Cursor::Hand);
    let opened = app.input(key, &press(at.x, at.y));
    assert!(opened.used && opened.redraw, "click opened list");
    assert!(app.windows.hidden_panels_open(key), "list is open");
    let drawn = app.draw(key);
    let all_text = texts(&drawn);
    assert!(
        all_text.contains(&"Hidden panels with permissions".to_owned()),
        "{all_text:?}"
    );
    assert!(
        all_text
            .iter()
            .any(|t| t.contains("Keep its own data on this computer")),
        "permission summary listed: {all_text:?}"
    );
    let list_rect = app
        .windows
        .window(key)
        .unwrap()
        .panel_state
        .hidden_marks
        .list_rect()
        .unwrap();
    let has_shadow = leaves(&drawn)
        .into_iter()
        .any(|command| matches!(command, Command::Shadow { rect, .. } if *rect == list_rect));
    assert!(has_shadow, "the list looks like every panel that floats");
    let inside = app.input(key, &press(list_rect.x + 5.0, list_rect.y + 5.0));
    assert!(
        inside.used && !inside.redraw,
        "click inside list keeps it open"
    );
    assert!(app.windows.hidden_panels_open(key), "still open");
    let outside = app.input(key, &press(5.0, 200.0));
    assert!(outside.used && outside.redraw, "click outside closes list");
    assert!(
        !app.windows.hidden_panels_open(key),
        "closed on outside click"
    );
    app.input(key, &press(at.x, at.y));
    assert!(app.windows.hidden_panels_open(key), "reopened");
    let esc = app.input(key, &key_press(Key::Named(NamedKey::Escape)));
    assert!(esc.used && esc.redraw, "Escape closes list");
    assert!(!app.windows.hidden_panels_open(key), "closed on Escape");
}

#[test]
fn hidden_panels_without_approved_permissions_are_not_marked() {
    let mut app = App::new("hidden-no-perms", false);
    let form_wasm = wasm("achart-test-plugin-form");
    let form_manifest = read_manifest(&form_wasm).unwrap();
    assert_eq!(
        form_manifest.permissions,
        [Permission::Clipboard],
        "the form asks only for the clipboard, which this host doesn't approve"
    );
    app.host.load_plugin(&form_wasm, &[]).unwrap();
    let (key, _) = app.chart_window();
    app.windows
        .open_panel(&mut app.host, key, "test.form", form_settings())
        .unwrap();
    app.draw(key);
    assert!(
        app.windows
            .hidden_privileged_panels(&app.host, key)
            .is_empty(),
        "unprivileged hidden panel is not marked"
    );
    assert!(
        app.windows
            .window(key)
            .unwrap()
            .panel_state
            .hidden_marks
            .marks()
            .is_empty(),
        "no mark drawn"
    );
    // Panel whose permission was NOT approved at load is also not marked.
    let panel_wasm = wasm("achart-test-plugin-panel");
    let mut host = crate::host::tests::host(&crate::tests::empty_folder("hidden-unapproved-host"));
    host.load_plugin(&panel_wasm, &[]).unwrap();
    let mut windows = crate::Windows::new(host.bus());
    let (w, _) = windows.open(&mut host, super::new_chart("BTC")).unwrap();
    windows
        .open_panel(&mut host, w, "test.panel", no_settings())
        .unwrap();
    assert!(
        windows.hidden_privileged_panels(&host, w).is_empty(),
        "refused permission is not held"
    );
}

fn place_panels(app: &mut App, key: WindowKey, panels: Vec<(NodeId, Rect)>) {
    let placed = panels
        .into_iter()
        .map(|(node, area)| PlacedPanel {
            node,
            area,
            step: 1,
        })
        .collect();
    app.windows
        .place(
            &mut app.host,
            key,
            Placement {
                charts: None,
                panels: placed,
            },
        )
        .unwrap();
}

#[test]
fn multiple_hidden_privileged_panels_each_get_a_mark_and_closing_clears_marks() {
    let mut app = App::new("hidden-multiple", false);
    let (key, _) = app.chart_window();
    let (p1, p2) = (app.panel(key), app.panel(key));
    place_panels(&mut app, key, vec![(p2, rect(0.0, 0.0, 0.0, 100.0))]);
    app.draw(key);
    let hidden = app.windows.hidden_privileged_panels(&app.host, key);
    assert_eq!(hidden.len(), 2, "omitted and zero-area panels are hidden");
    assert_eq!((hidden[0].node, hidden[1].node), (p1, p2));
    let marks = app
        .windows
        .window(key)
        .unwrap()
        .panel_state
        .hidden_marks
        .marks();
    assert_eq!(marks.len(), 2, "one mark per hidden privileged panel");
    assert!(marks[0].1.x + marks[0].1.width < marks[1].1.x);
    let at = mark_center(&app, key, 0);
    app.input(key, &press(at.x, at.y));
    assert!(app.windows.hidden_panels_open(key), "opened");
    place_panels(
        &mut app,
        key,
        vec![
            (p1, rect(0.0, 0.0, 200.0, 200.0)),
            (p2, rect(200.0, 0.0, 200.0, 200.0)),
        ],
    );
    app.draw(key);
    assert!(
        app.windows
            .hidden_privileged_panels(&app.host, key)
            .is_empty()
    );
    assert!(!app.windows.hidden_panels_open(key), "list closed");
    assert!(
        app.windows
            .hidden_privileged_panels(&app.host, WindowKey(99))
            .is_empty()
    );
    assert!(!app.windows.hidden_panels_open(WindowKey(99)));
}

fn approx(a: f32, b: f32, label: &str) {
    assert!((a - b).abs() < 1e-3, "{label}: expected {b}, got {a}");
}

fn approx_rect(actual: Rect, expected: Rect, label: &str) {
    approx(actual.x, expected.x, label);
    approx(actual.y, expected.y, label);
    approx(actual.width, expected.width, label);
    approx(actual.height, expected.height, label);
}

fn sample_hidden() -> Vec<HiddenPanel> {
    vec![
        HiddenPanel {
            node: NodeId::from_index(1),
            plugin: "p.one".into(),
            title: "Watch".into(),
            permissions: vec![Permission::Storage, Permission::Clipboard],
        },
        HiddenPanel {
            node: NodeId::from_index(2),
            plugin: "p.two".into(),
            title: String::new(),
            permissions: vec![Permission::Notify],
        },
    ]
}

fn outer_commands(cmds: &[Command]) -> &[Command] {
    let [Command::Clip { commands, .. }] = cmds else {
        panic!("expected single outer clip");
    };
    commands
}

fn clipped_texts(cmds: &[Command]) -> Vec<(Rect, Vec<(&str, Point)>)> {
    cmds.iter()
        .filter_map(|c| match c {
            Command::Clip { rect, commands, .. } => {
                let items = commands
                    .iter()
                    .filter_map(|inner| match inner {
                        Command::Text {
                            content, origin, ..
                        } => Some((content.as_str(), *origin)),
                        Command::FillRects { .. }
                        | Command::StrokeRects { .. }
                        | Command::Shadow { .. }
                        | Command::Clip { .. }
                        | Command::FillTriangles { .. }
                        | Command::Segments { .. }
                        | Command::Polyline { .. } => None,
                    })
                    .collect();
                Some((*rect, items))
            }
            Command::FillRects { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Text { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. } => None,
        })
        .collect()
}

fn wheel_at(x: f32, y: f32) -> Input {
    Input::Wheel(WheelEvent {
        point: Point::new(x, y),
        delta: WheelDelta::Lines { x: 0.0, y: 1.0 },
        modifiers: Modifiers::NONE,
    })
}

fn touch_at(phase: TouchPhase, x: f32, y: f32) -> Input {
    Input::Touch(TouchEvent {
        finger: 1,
        phase,
        point: Point::new(x, y),
    })
}

#[test]
fn hidden_marks_exact_badge_geometry() {
    let theme = Theme::new(Mode::Dark);
    let pad = theme.length(LengthToken::SmallSpace);
    let font = theme.length(LengthToken::TextSm);
    let dot = pad.max(4.0);
    let badge_h = font + 2.0 * pad;
    let hidden = sample_hidden();
    let mut state = HiddenMarks::default();
    let bar = rect(100.0, 4.0, 400.0, 30.0);
    let size = LogicalSize::new(800, 400);
    let cmds = draw_hidden_marks(
        &hidden,
        (Some(bar), size, None),
        (&theme, &Estimate),
        &mut state,
    );
    assert_eq!(state.marks().len(), 2, "two badges laid out");
    let w = pad + dot + pad + (5.0 * 0.6 * font) + pad;
    let x2 = 800.0 - pad - w;
    let x1 = x2 - pad - w;
    let y = 4.0 + (30.0 - badge_h) * 0.5;
    approx_rect(state.marks()[1].1, rect(x2, y, w, badge_h), "badge 2");
    approx_rect(state.marks()[0].1, rect(x1, y, w, badge_h), "badge 1");
    let inner = outer_commands(&cmds);
    let fills: Vec<Rect> = inner
        .iter()
        .filter_map(|c| match c {
            Command::FillRects { rects, .. } => rects.first().copied(),
            Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Text { .. }
            | Command::Clip { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. } => None,
        })
        .collect();
    approx_rect(
        fills[1],
        rect(x2 + pad, y + (badge_h - dot) * 0.5, dot, dot),
        "dot 2",
    );
    let clips = clipped_texts(inner);
    assert_eq!(clips.len(), 2, "each badge clips its text");
    approx_rect(clips[0].0, state.marks()[1].1, "badge 2 clip");
    assert_eq!((clips[0].1[0].0, clips[1].1[0].0), ("p.two", "Watch"));
    approx(clips[0].1[0].1.x, x2 + pad + dot + pad, "badge 2 text x");
    approx(clips[0].1[0].1.y, y + pad + 0.8 * font, "badge 2 text y");
}

#[test]
fn hidden_marks_exact_list_geometry() {
    let theme = Theme::new(Mode::Dark);
    let pad = theme.length(LengthToken::SmallSpace);
    let font = theme.length(LengthToken::TextSm);
    let hidden = sample_hidden();
    let mut state = HiddenMarks::default();
    let bar = rect(100.0, 4.0, 400.0, 30.0);
    let size = LogicalSize::new(800, 400);
    let _cmds = draw_hidden_marks(
        &hidden,
        (Some(bar), size, None),
        (&theme, &Estimate),
        &mut state,
    );
    let mut cursor = Cursor::Arrow;
    let r0 = state.marks()[0].1;
    assert!(
        hidden_marks_input(&mut state, &mut cursor, &press(r0.x + 2.0, r0.y + 2.0)).is_some(),
        "opened"
    );
    let cmds = draw_hidden_marks(
        &hidden,
        (Some(bar), size, None),
        (&theme, &Estimate),
        &mut state,
    );
    let list_r = state.list_rect().unwrap();
    let lpad = pad * 2.0;
    let line_h = font + pad;
    // Longest line is "Keep its own data on this computer" (34 chars) at indent 2.
    let expected_max_w = 2.0 * pad + 34.0 * 0.6 * font;
    let expected_list_w = expected_max_w + 2.0 * lpad;
    approx(list_r.width, expected_list_w, "list width");
    approx(list_r.x, 800.0 - pad - expected_list_w, "list x");
    approx(list_r.y, 4.0 + 30.0 + pad, "list y");
    approx(list_r.height, 6.0 * line_h + 2.0 * lpad, "list height");
    approx(list_r.x + list_r.width, 800.0 - pad, "list right aligned");
    let inner = outer_commands(&cmds);
    let clips = clipped_texts(inner);
    assert_eq!(clips.len(), 3, "two badges plus clipped list");
    approx_rect(clips[2].0, list_r, "list text clipped to list rect");
    let text_cmds = &clips[2].1;
    assert_eq!(text_cmds[0].0, "Hidden panels with permissions");
    assert_eq!(text_cmds[1].0, "Watch (p.one)");
    approx(text_cmds[0].1.x, list_r.x + lpad, "heading x");
    approx(text_cmds[0].1.y, list_r.y + lpad + 0.8 * font, "heading y");
    approx(
        text_cmds[2].1.x,
        list_r.x + lpad + 2.0 * pad,
        "indented perm x",
    );
    approx(
        text_cmds[2].1.y,
        list_r.y + lpad + 2.0 * line_h + 0.8 * font,
        "perm y",
    );
}

#[test]
fn hidden_marks_no_title_bar_narrow_clamp_and_input_guards() {
    let theme = Theme::new(Mode::Dark);
    let pad = theme.length(LengthToken::SmallSpace);
    let font = theme.length(LengthToken::TextSm);
    let badge_h = font + 2.0 * pad;
    let hidden = vec![HiddenPanel {
        node: NodeId::from_index(1),
        plugin: "p.one".into(),
        title: String::new(),
        permissions: vec![Permission::Storage],
    }];
    let mut state = HiddenMarks::default();
    let narrow = LogicalSize::new(100, 300);
    let _cmds = draw_hidden_marks(
        &hidden,
        (None, narrow, None),
        (&theme, &Estimate),
        &mut state,
    );
    approx(state.marks()[0].1.y, pad, "no title bar centers badge");
    let mut cursor = Cursor::Arrow;
    let esc = key_press(Key::Named(NamedKey::Escape));
    assert_eq!(hidden_marks_input(&mut state, &mut cursor, &esc), None);
    let mark = state.marks()[0].1;
    let at = Point::new(mark.x + 2.0, mark.y + 2.0);
    let used_only = Some(crate::Routed {
        redraw: false,
        used: true,
    });
    assert_eq!(
        hidden_marks_input(&mut state, &mut cursor, &secondary(at.x, at.y)),
        used_only
    );
    assert!(!state.is_open(), "secondary press did not open");
    assert_eq!(
        hidden_marks_input(&mut state, &mut cursor, &release(at.x, at.y)),
        used_only
    );
    let left = pointer(PointerAction::Left, at.x, at.y);
    assert_eq!(hidden_marks_input(&mut state, &mut cursor, &left), None);
    hidden_marks_input(&mut state, &mut cursor, &press(at.x, at.y));
    let _cmds = draw_hidden_marks(
        &hidden,
        (None, narrow, None),
        (&theme, &Estimate),
        &mut state,
    );
    let list_r = state.list_rect().unwrap();
    approx(list_r.width, 100.0 - 2.0 * pad, "narrow list width clamped");
    approx(list_r.y, badge_h + 3.0 * pad, "list y below default strip");
    assert_eq!(
        hidden_marks_input(&mut state, &mut cursor, &moved(1.0, 290.0)),
        used_only
    );
    assert_eq!(cursor, Cursor::Arrow, "cursor resets off mark");
    assert!(state.is_open(), "move outside keeps list open");
}

#[test]
fn long_badge_title_is_clamped_and_clipped_to_window_width() {
    let theme = Theme::new(Mode::Dark);
    let pad = theme.length(LengthToken::SmallSpace);
    let hidden = vec![HiddenPanel {
        node: NodeId::from_index(1),
        plugin: "p.long".into(),
        title: "A".repeat(80),
        permissions: vec![Permission::Net(vec!["example.com".into()])],
    }];
    let mut state = HiddenMarks::default();
    let narrow = LogicalSize::new(120, 300);
    let cmds = draw_hidden_marks(
        &hidden,
        (None, narrow, None),
        (&theme, &Estimate),
        &mut state,
    );
    let badge = state.marks()[0].1;
    approx(badge.width, 120.0 - 2.0 * pad, "badge clamped to window");
    approx(badge.x, pad, "badge starts at left pad");
    let clips = clipped_texts(outer_commands(&cmds));
    approx_rect(clips[0].0, badge, "long badge text clipped to badge");
}

const USED_ONLY: crate::Routed = crate::Routed {
    redraw: false,
    used: true,
};
const USED_REDRAW: crate::Routed = crate::Routed {
    redraw: true,
    used: true,
};

#[test]
fn closed_mark_handles_touch_and_wheel_and_ignores_off_mark() {
    let mut app = App::new("hidden-closed-touch-wheel", true);
    let (key, _) = app.chart_window();
    let _panel = app.panel(key);
    assert!(app.windows.shell_command(&mut app.host, key, "hide-panels"));
    app.draw(key);
    let at = mark_center(&app, key, 0);
    assert!(!app.input(key, &wheel_at(10.0, 200.0)).used);
    assert!(
        !app.input(key, &touch_at(TouchPhase::Started, 10.0, 200.0))
            .used
    );
    assert_eq!(
        app.input(key, &touch_at(TouchPhase::Moved, at.x, at.y)),
        USED_ONLY
    );
    assert!(!app.windows.hidden_panels_open(key));
    assert_eq!(app.input(key, &wheel_at(at.x, at.y)), USED_ONLY);
    assert_eq!(
        app.input(key, &touch_at(TouchPhase::Started, at.x, at.y)),
        USED_REDRAW
    );
    assert!(app.windows.hidden_panels_open(key), "touch opened dropdown");
    assert_eq!(
        app.input(key, &touch_at(TouchPhase::Started, at.x, at.y)),
        USED_REDRAW
    );
    assert!(!app.windows.hidden_panels_open(key), "touch toggled closed");
}

#[test]
fn open_dropdown_consumes_pointer_wheel_and_touch_without_leaking_to_shell() {
    let mut app = App::new("hidden-consume-all", true);
    let (key, _) = app.chart_window();
    let _panel = app.panel(key);
    assert!(app.windows.shell_command(&mut app.host, key, "hide-panels"));
    app.draw(key);
    let at = mark_center(&app, key, 0);
    app.input(key, &press(at.x, at.y));
    app.draw(key);
    let list = app
        .windows
        .window(key)
        .unwrap()
        .panel_state
        .hidden_marks
        .list_rect()
        .unwrap();
    let inside = Point::new(list.x + 4.0, list.y + 4.0);
    app.host.take_shell_inputs();
    assert_eq!(app.input(key, &release(inside.x, inside.y)), USED_ONLY);
    assert_eq!(app.input(key, &moved(inside.x, inside.y)), USED_ONLY);
    assert_eq!(app.windows.cursor(key), Cursor::Arrow);
    assert_eq!(app.input(key, &secondary(inside.x, inside.y)), USED_ONLY);
    assert!(app.windows.hidden_panels_open(key));
    assert_eq!(app.input(key, &wheel_at(inside.x, inside.y)), USED_ONLY);
    assert_eq!(
        app.input(key, &touch_at(TouchPhase::Moved, 5.0, 200.0)),
        USED_ONLY
    );
    assert_eq!(
        app.input(key, &touch_at(TouchPhase::Started, inside.x, inside.y)),
        USED_ONLY
    );
    let left = pointer(PointerAction::Left, at.x, at.y);
    assert_eq!(app.input(key, &left), USED_ONLY);
    assert_eq!(app.windows.cursor(key), Cursor::Arrow);
    assert!(app.host.take_shell_inputs().is_empty(), "nothing leaked");
    assert_eq!(app.input(key, &secondary(5.0, 200.0)), USED_REDRAW);
    assert!(!app.windows.hidden_panels_open(key));
    assert!(
        app.host.take_shell_inputs().is_empty(),
        "outside never leaked"
    );
    app.input(key, &press(at.x, at.y));
    assert_eq!(
        app.input(key, &touch_at(TouchPhase::Started, 5.0, 200.0)),
        USED_REDRAW
    );
    assert!(!app.windows.hidden_panels_open(key));
}

#[test]
fn closing_moving_or_showing_hidden_panels_prunes_marks_before_draw() {
    let mut app = App::new("hidden-prune", false);
    let (w1, _) = app.chart_window();
    let (w2, _) = app.chart_window();
    let (p1, p2) = (app.panel(w1), app.panel(w1));
    app.draw(w1);
    let at0 = mark_center(&app, w1, 0);
    app.input(w1, &press(at0.x, at0.y));
    assert!(app.windows.hidden_panels_open(w1));
    app.windows.close_panel(&mut app.host, w1, p1).unwrap();
    assert!(app.windows.hidden_panels_open(w1), "p2 still hidden");
    app.windows.move_panel(&mut app.host, p2, w2).unwrap();
    assert!(
        !app.windows.hidden_panels_open(w1),
        "closed immediately on move"
    );
    assert!(
        !app.input(w1, &press(at0.x, at0.y)).used,
        "no stale intercept"
    );
    app.input(w1, &release(at0.x, at0.y));
    let (p3, p4) = (app.panel(w1), app.panel(w1));
    app.draw(w1);
    let at3 = mark_center(&app, w1, 0);
    app.input(w1, &press(at3.x, at3.y));
    assert!(app.windows.hidden_panels_open(w1), "reopened for p3/p4");
    place_panels(&mut app, w1, vec![(p3, rect(0.0, 0.0, 100.0, 100.0))]);
    assert!(app.windows.hidden_panels_open(w1), "p4 still hidden");
    place_panels(
        &mut app,
        w1,
        vec![
            (p3, rect(0.0, 0.0, 100.0, 100.0)),
            (p4, rect(100.0, 0.0, 100.0, 100.0)),
        ],
    );
    assert!(
        !app.windows.hidden_panels_open(w1),
        "closed immediately on place"
    );
}

#[test]
fn shell_unhiding_panel_in_arrange_clears_marks_before_draw() {
    let mut app = App::new("hidden-arrange-prune", true);
    let (key, _) = app.chart_window();
    let _panel = app.panel(key);
    assert!(app.windows.shell_command(&mut app.host, key, "hide-panels"));
    app.draw(key);
    let at = mark_center(&app, key, 0);
    app.input(key, &press(at.x, at.y));
    assert!(app.windows.hidden_panels_open(key));
    assert!(app.windows.shell_command(&mut app.host, key, "show-panels"));
    app.windows
        .arrange(&mut app.host, key, super::SIZE, &app.theme);
    assert!(!app.windows.hidden_panels_open(key), "arrange cleared mark");
}

#[test]
fn hidden_marks_skip_non_panel_window_nodes_and_active_drags() {
    let mut app = App::new("hidden-guards", false);
    let marker_wasm = wasm("achart-test-plugin-marker");
    let manifest = read_manifest(&marker_wasm).unwrap();
    app.host
        .load_plugin(&marker_wasm, &manifest.permissions)
        .unwrap();
    let (key, _, _) = app.two_charts();
    let marker = app
        .host
        .add_node("test.marker", no_settings(), YourDefaults::none())
        .unwrap();
    app.host
        .set_owner(
            Subject::Node(marker),
            Some(GraphOwner::Window(WindowId(key.0))),
        )
        .unwrap();
    let panel = app.panel(key);
    app.draw(key);
    let hidden = app.windows.hidden_privileged_panels(&app.host, key);
    assert_eq!(
        hidden.len(),
        1,
        "only panel is listed, not window-owned compute node"
    );
    assert_eq!(hidden[0].node, panel);
    let at = mark_center(&app, key, 0);
    // Active chart pointer capture prevents mark interception (both hover cursor and primary press).
    app.input(key, &press(50.0, 200.0));
    app.input(key, &moved(at.x, at.y));
    assert_eq!(
        app.windows.cursor(key),
        Cursor::Arrow,
        "chart capture kept cursor off mark"
    );
    app.input(key, &press(at.x, at.y));
    assert!(
        !app.windows.hidden_panels_open(key),
        "chart capture not intercepted"
    );
    app.input(key, &release(at.x, at.y));
    // Active divider drag prevents mark interception (keeps resize cursor and moves divider).
    app.input(key, &press(400.0, 200.0));
    app.input(key, &moved(at.x, at.y));
    assert_eq!(
        app.windows.cursor(key),
        Cursor::ResizeLeftRight,
        "divider drag kept resize cursor over mark"
    );
    app.input(key, &press(at.x, at.y));
    assert!(
        !app.windows.hidden_panels_open(key),
        "divider drag not intercepted"
    );
    app.input(key, &release(at.x, at.y));
}

fn marks_with_reserved(
    hidden: &[HiddenPanel],
    bar: Rect,
    size: LogicalSize<u32>,
    reserved: Option<Rect>,
    theme: &Theme,
) -> Vec<(NodeId, Rect)> {
    let mut state = HiddenMarks::default();
    drop(draw_hidden_marks(
        hidden,
        (Some(bar), size, reserved),
        (theme, &Estimate),
        &mut state,
    ));
    state.marks().to_vec()
}

#[test]
fn hidden_marks_stay_strictly_clear_of_reserved_shells_rect() {
    let theme = Theme::new(Mode::Dark);
    let pad = theme.length(LengthToken::SmallSpace);
    let hidden = sample_hidden();
    let bar = rect(0.0, 0.0, 800.0, 30.0);
    let size = LogicalSize::new(800, 400);

    // Reserved rect at right edge shifts BOTH badges left without jumping the second badge back.
    let right_res = rect(740.0, 7.0, 56.0, 16.0);
    let shifted = marks_with_reserved(&hidden, bar, size, Some(right_res), &theme);
    assert!(shifted[0].1.x + shifted[0].1.width <= shifted[1].1.x - pad + 1e-3);
    for &(_, mark) in &shifted {
        assert!(mark.x + mark.width <= right_res.x - pad + 1e-3);
    }

    // Exact boundary at `res.x + res.width + gap`: touching stays right, 1px closer shifts left.
    let baseline = marks_with_reserved(&hidden[..1], bar, size, None, &theme);
    let b0 = baseline[0].1;
    let exact_res = rect(b0.x - pad - 56.0, 7.0, 56.0, 16.0);
    assert_eq!(
        marks_with_reserved(&hidden[..1], bar, size, Some(exact_res), &theme),
        baseline
    );
    let closer_res = rect(b0.x - pad - 55.0, 7.0, 56.0, 16.0);
    let moved = marks_with_reserved(&hidden[..1], bar, size, Some(closer_res), &theme);
    assert!(moved[0].1.x + moved[0].1.width <= closer_res.x - pad + 1e-3);

    // Narrow window clamps badge width to available space left of `reserved`.
    let narrow = LogicalSize::new(100, 300);
    let narrow_res = rect(40.0, 7.0, 56.0, 16.0);
    let clamped = marks_with_reserved(
        &hidden[..1],
        rect(0.0, 0.0, 100.0, 30.0),
        narrow,
        Some(narrow_res),
        &theme,
    )[0]
    .1;
    approx(clamped.x, 0.0, "clamped badge x");
    approx(
        clamped.width,
        narrow_res.x - pad,
        "clamped badge stops before reserved",
    );
}

/// Presses the primary button at `at`, and ends the capture with another button, so the panel
/// doesn't get what comes next by itself. Then forgets the panel's inputs so far.
fn press_and_lose_the_capture(app: &mut App, key: WindowKey, node: NodeId, at: Point) {
    app.input(key, &press(at.x, at.y));
    app.input(key, &secondary(at.x, at.y));
    let up = PointerAction::Released(Button::Secondary);
    app.input(key, &pointer(up, at.x, at.y));
    assert!(app.inputs(node) >= 3, "the panel had them all");
}

#[test]
fn a_panel_hears_of_a_release_that_a_hidden_panels_mark_takes() {
    let mut app = App::new("hidden-mark-release", false);
    let (key, _) = app.chart_window();
    let (shown, _hidden) = (app.panel(key), app.panel(key));
    place_panels(&mut app, key, vec![(shown, rect(0.0, 40.0, 200.0, 200.0))]);
    app.draw(key);
    let on_panel = Point::new(100.0, 150.0);
    press_and_lose_the_capture(&mut app, key, shown, on_panel);
    let mark = mark_center(&app, key, 0);
    app.input(key, &release(mark.x, mark.y));
    assert_eq!(app.inputs(shown), 1, "that the pointer left");
    // Nothing is held any more, so the panel hears once of each release.
    app.input(key, &release(mark.x, mark.y));
    assert_eq!(app.inputs(shown), 0);
    app.input(key, &moved(on_panel.x, on_panel.y));
    assert_eq!(app.inputs(shown), 1, "a pointer that passes by");
}

#[test]
fn a_panel_that_goes_away_takes_only_its_own_press_along() {
    let mut app = App::new("hidden-mark-release-gone", false);
    let (key, _) = app.chart_window();
    let (shown, other, _hidden) = (app.panel(key), app.panel(key), app.panel(key));
    let area = rect(0.0, 40.0, 200.0, 200.0);
    place_panels(&mut app, key, vec![(shown, area)]);
    app.draw(key);
    let on_panel = Point::new(100.0, 150.0);
    press_and_lose_the_capture(&mut app, key, shown, on_panel);
    app.windows.close_panel(&mut app.host, key, other).unwrap();
    app.draw(key);
    app.inputs(shown);
    let mark = mark_center(&app, key, 0);
    app.input(key, &release(mark.x, mark.y));
    assert_eq!(app.inputs(shown), 1, "that the pointer left");

    press_and_lose_the_capture(&mut app, key, shown, on_panel);
    app.windows.close_panel(&mut app.host, key, shown).unwrap();
    undo(&mut app);
    place_panels(&mut app, key, vec![(shown, area)]);
    app.draw(key);
    let mark = mark_center(&app, key, 0);
    app.input(key, &release(mark.x, mark.y));
    assert_eq!(app.inputs(shown), 0, "nobody pressed anything in this one");
}
