//! Tests of divider hovering, dragging, resize cursors, and single-edit undo on release (#332).

use achart_abi::SettingsCodec;
use achart_abi::panel::Cursor;
use achart_chart::ChartView;
use achart_chart::testing::pointer;
use achart_core::{
    AxisId, ChartId, Owner as GraphOwner, PaneId, Placement as SeriesPlacement, Series, Walked,
};
use achart_draw::input::{Button, PointerAction};
use achart_host::read_manifest;
use achart_series::Line;
use achart_view::{Beside, Direction, LinkGroup, Place};

use super::{App, SIZE, moved, new_chart, press, rect, release, secondary};
use crate::YourDefaults;
use crate::host::tests::{wake_and_step, wasm};
use crate::{PlacedPanel, Placement, WindowKey};

fn chart_width(app: &App, key: WindowKey, chart: ChartId) -> f64 {
    let area = app.windows.window(key).unwrap().area(chart, SIZE).unwrap();
    area.x.max() - area.x.min()
}

fn chart_height(app: &App, key: WindowKey, chart: ChartId) -> f64 {
    let area = app.windows.window(key).unwrap().area(chart, SIZE).unwrap();
    area.y.max() - area.y.min()
}

fn undo_layout(app: &mut App) {
    let Walked::Step { app_edits, .. } = app.host.undo().unwrap() else {
        panic!("expected an undo step");
    };
    let rest = app
        .windows
        .walked(app.host.graph(), &app_edits, |_, _, _| ChartView::new());
    assert!(rest.is_empty(), "windows handled layout undo");
}

fn redo_layout(app: &mut App) {
    let Walked::Step { app_edits, .. } = app.host.redo().unwrap() else {
        panic!("expected a redo step");
    };
    let rest = app
        .windows
        .walked(app.host.graph(), &app_edits, |_, _, _| ChartView::new());
    assert!(rest.is_empty(), "windows handled layout redo");
}

#[test]
fn hovering_a_divider_shows_the_matching_resize_cursor() {
    let mut app = App::new("divider-cursor", false);
    let (key, left, _) = app.two_charts();
    let beside = Beside {
        next_to: left,
        direction: Direction::TopToBottom,
        place: Place::After,
    };
    app.windows
        .split(&mut app.host, key, beside, new_chart("SOL"))
        .unwrap();
    // Vertical divider between left column and right chart is at x = 400.
    app.input(key, &moved(400.0, 100.0));
    assert_eq!(app.windows.cursor(key), Cursor::ResizeLeftRight);
    // Horizontal divider in left column is at y = 200.
    app.input(key, &moved(100.0, 200.0));
    assert_eq!(app.windows.cursor(key), Cursor::ResizeUpDown);
    // Moving back inside a chart resets to Arrow.
    app.input(key, &moved(100.0, 50.0));
    assert_eq!(app.windows.cursor(key), Cursor::Arrow);
}

#[test]
fn dragging_a_divider_records_one_app_edit_on_release_and_undoes_cleanly() {
    let mut app = App::new("divider-drag-undo", false);
    let (key, left, right) = app.two_charts();
    let before_left = chart_width(&app, key, left);
    let rev_before = app.host.graph().revision();
    let pressed = app.input(key, &press(400.0, 200.0));
    assert!(pressed.used, "press grabbed the divider");
    assert_eq!(app.windows.cursor(key), Cursor::ResizeLeftRight);
    let m1 = app.input(key, &moved(450.0, 200.0));
    let m2 = app.input(key, &moved(500.0, 200.0));
    assert!(m1.redraw && m1.used, "first move resized");
    assert!(m2.redraw && m2.used, "second move resized");
    assert_eq!(
        app.host.graph().revision(),
        rev_before,
        "no history edit recorded until release"
    );
    assert!(
        (chart_width(&app, key, left) - 500.0).abs() < 1.0,
        "left grew to 500"
    );
    assert!(
        (chart_width(&app, key, right) - 300.0).abs() < 1.0,
        "right shrank to 300"
    );
    let up = app.input(key, &release(500.0, 200.0));
    assert!(up.used, "release ended the drag");
    assert_eq!(
        app.host.graph().revision(),
        rev_before + 1,
        "exactly one app edit recorded on release"
    );
    undo_layout(&mut app);
    assert!(
        (chart_width(&app, key, left) - before_left).abs() < 1e-6,
        "one undo restored exact shares"
    );
    redo_layout(&mut app);
    assert!(
        (chart_width(&app, key, left) - 500.0).abs() < 1.0,
        "redo reapplied drag"
    );
}

#[test]
fn vertical_divider_drag_respects_minimum_size_and_commits_on_leave() {
    let mut app = App::new("divider-vertical", false);
    let (key, top) = app.chart_window();
    let beside = Beside {
        next_to: top,
        direction: Direction::TopToBottom,
        place: Place::After,
    };
    let bottom = app
        .windows
        .split(&mut app.host, key, beside, new_chart("ETH"))
        .unwrap();
    let rev_before = app.host.graph().revision();
    app.input(key, &press(200.0, 200.0));
    app.input(key, &moved(200.0, 260.0));
    assert!(
        (chart_height(&app, key, top) - 260.0).abs() < 1.0,
        "vertical drag moved divider to y=260"
    );
    assert!(
        (chart_height(&app, key, bottom) - 140.0).abs() < 1.0,
        "bottom shrank to 140"
    );
    app.input(key, &moved(200.0, 395.0));
    assert!(
        chart_height(&app, key, bottom) >= 40.0 - 1e-6,
        "minimum chart height respected"
    );
    app.input(key, &pointer(PointerAction::Left, 200.0, 395.0));
    assert_eq!(app.windows.cursor(key), Cursor::Arrow);
    assert_eq!(
        app.host.graph().revision(),
        rev_before + 1,
        "leaving commits one app edit"
    );
}

#[test]
fn zero_net_drag_and_secondary_press_on_divider_record_no_edit() {
    let mut app = App::new("divider-noop", false);
    let (key, _, _) = app.two_charts();
    let rev = app.host.graph().revision();
    app.input(key, &press(400.0, 200.0));
    app.input(key, &moved(440.0, 200.0));
    app.input(key, &moved(400.0, 200.0));
    app.input(key, &release(400.0, 200.0));
    assert_eq!(
        app.host.graph().revision(),
        rev,
        "dragging back to start records nothing"
    );
    app.input(key, &press(400.0, 200.0));
    app.input(key, &release(400.0, 200.0));
    assert_eq!(
        app.host.graph().revision(),
        rev,
        "click without drag records nothing"
    );
    app.input(key, &secondary(400.0, 200.0));
    assert_eq!(
        app.windows.cursor(key),
        Cursor::Arrow,
        "secondary press does not grab"
    );
}

#[test]
fn chart_shown_alone_by_shell_has_no_draggable_divider() {
    let mut app = App::new("divider-alone", true);
    let (key, _, _) = app.two_charts();
    app.draw(key);
    app.click(key, "BTC 1h");
    app.draw(key);
    app.input(key, &moved(400.0, 200.0));
    assert_eq!(
        app.windows.cursor(key),
        Cursor::Arrow,
        "no divider when chart shown alone"
    );
}

fn attach_series_to(app: &mut App, charts: &[ChartId]) {
    app.host
        .add_native_series("test.line", || Box::new(Line))
        .unwrap();
    let walk_wasm = wasm("achart-test-plugin-random-walk");
    let manifest = read_manifest(&walk_wasm).unwrap();
    let walk_id = app
        .host
        .load_plugin(&walk_wasm, &manifest.permissions)
        .unwrap();
    let walk = app
        .host
        .add_resolved(
            &walk_id,
            Some(GraphOwner::Chart(charts[0])),
            YourDefaults::none(),
        )
        .unwrap();
    for step in 1..=4 {
        wake_and_step(&mut app.host, walk, step * 60_000);
    }
    let settings = Line::SETTINGS
        .defaults()
        .with("column", "close")
        .encode()
        .unwrap();
    for &chart in charts {
        app.host
            .graph_mut()
            .add_series(Series {
                kind: "test.line".into(),
                settings_version: None,
                settings: settings.clone(),
                inputs: vec![walk.output(0)],
                owner: Some(GraphOwner::Chart(chart)),
                placements: vec![SeriesPlacement {
                    chart,
                    pane: PaneId(0),
                    axis: AxisId(1),
                }],
            })
            .unwrap();
    }
}

#[test]
fn hovering_or_pressing_a_divider_clears_hovered_chart_crosshair() {
    let mut app = App::new("divider-hover-clear", false);
    let (key, left, right) = app.two_charts();
    attach_series_to(&mut app, &[left, right]);
    app.draw(key);
    app.input(key, &moved(200.0, 200.0));
    let left_area = app.windows.window(key).unwrap().area(left, SIZE).unwrap();
    assert!(
        app.windows
            .window(key)
            .unwrap()
            .crosshair_time(app.host.graph(), left, left_area)
            .unwrap()
            .is_some(),
        "left has crosshair while hovered"
    );
    let pressed_div = app.input(key, &press(400.0, 200.0));
    assert!(pressed_div.redraw, "pressing divider clears crosshair");
    assert_eq!(
        app.windows
            .window(key)
            .unwrap()
            .crosshair_time(app.host.graph(), left, left_area)
            .unwrap(),
        None,
        "left crosshair cleared by Left action"
    );
    app.input(key, &release(400.0, 200.0));
    app.input(key, &moved(200.0, 200.0));
    assert!(app.input(key, &moved(400.0, 200.0)).redraw);
    app.windows
        .set_link_group(&mut app.host, key, left, Some(LinkGroup(1)))
        .unwrap();
    app.windows
        .set_link_group(&mut app.host, key, right, Some(LinkGroup(1)))
        .unwrap();
    app.input(key, &moved(200.0, 200.0));
    assert!(app.input(key, &moved(400.0, 200.0)).redraw);
}

#[test]
fn divider_drag_left_release_cursor_and_panel_overlap() {
    let mut app = App::new("divider-details", false);
    let (key, left, _) = app.two_charts();
    app.input(key, &press(400.0, 200.0));
    app.input(key, &moved(300.0, 200.0));
    app.input(key, &secondary(300.0, 200.0));
    let sec_up = pointer(PointerAction::Released(Button::Secondary), 300.0, 200.0);
    app.input(key, &sec_up);
    assert!((chart_width(&app, key, left) - 300.0).abs() < 1.0);
    app.input(key, &release(300.0, 200.0));
    assert_eq!(app.windows.cursor(key), Cursor::ResizeLeftRight);
    app.input(key, &press(300.0, 200.0));
    app.input(key, &moved(320.0, 200.0));
    app.input(key, &release(50.0, 200.0));
    assert_eq!(app.windows.cursor(key), Cursor::Arrow);
    let panel = app.panel(key);
    let placement = Placement {
        charts: None,
        panels: vec![PlacedPanel {
            node: panel,
            area: rect(280.0, 0.0, 100.0, 400.0),
            step: 1,
        }],
    };
    app.windows.place(&mut app.host, key, placement).unwrap();
    app.input(key, &moved(320.0, 200.0));
    assert_ne!(app.windows.cursor(key), Cursor::ResizeLeftRight);
}

#[test]
fn chart_pan_drag_past_divider_is_not_aborted_and_secondary_release_over_panel_keeps_drag() {
    let mut app = App::new("divider-chart-capture", false);
    let (key, left, _) = app.two_charts();
    attach_series_to(&mut app, &[left]);
    let panel = app.panel(key);
    let placement = Placement {
        charts: None,
        panels: vec![PlacedPanel {
            node: panel,
            area: rect(550.0, 0.0, 200.0, 400.0),
            step: 1,
        }],
    };
    app.windows.place(&mut app.host, key, placement).unwrap();
    app.draw(key);
    // Pan drag inside `left` across within 4 px of the divider at x=400 must not abort the drag.
    app.input(key, &press(200.0, 200.0));
    app.input(key, &moved(398.0, 200.0));
    assert_eq!(
        app.windows.cursor(key),
        Cursor::Arrow,
        "chart drag kept arrow"
    );
    assert!(
        app.windows
            .window(key)
            .unwrap()
            .chart(left)
            .unwrap()
            .viewport
            .is_some(),
        "chart pan continued across divider"
    );
    app.input(key, &release(398.0, 200.0));
    // Releasing Secondary over a panel while holding Primary during a divider drag keeps the drag.
    app.input(key, &press(400.0, 200.0));
    app.input(key, &moved(600.0, 200.0));
    let sec_up = pointer(PointerAction::Released(Button::Secondary), 600.0, 200.0);
    app.input(key, &sec_up);
    app.input(key, &moved(500.0, 200.0));
    assert!(
        (chart_width(&app, key, left) - 500.0).abs() < 1.0,
        "drag still active"
    );
    app.input(key, &release(500.0, 200.0));
}

#[test]
fn focus_loss_and_set_link_group_end_active_divider_drag() {
    let mut app = App::new("divider-focus-link", false);
    let (key, left, _) = app.two_charts();
    let rev = app.host.graph().revision();
    app.input(key, &press(400.0, 200.0));
    app.input(key, &moved(500.0, 200.0));
    assert!(
        app.windows.set_focused(&mut app.host, key, false),
        "focus loss redraws"
    );
    assert_eq!(app.windows.cursor(key), Cursor::Arrow, "cursor reset");
    assert_eq!(
        app.host.graph().revision(),
        rev + 1,
        "focus loss committed drag"
    );
    assert!(
        !app.windows.set_focused(&mut app.host, key, false),
        "already unfocused"
    );
    app.input(key, &moved(300.0, 200.0));
    assert!(
        (chart_width(&app, key, left) - 500.0).abs() < 1.0,
        "drag no longer active"
    );
    // set_link_group mid-divider-drag clears the drag so later release records no stale edit.
    app.windows.set_focused(&mut app.host, key, true);
    app.input(key, &press(500.0, 200.0));
    app.input(key, &moved(460.0, 200.0));
    app.windows
        .set_link_group(&mut app.host, key, left, Some(LinkGroup(2)))
        .unwrap();
    let rev_after_link = app.host.graph().revision();
    app.input(key, &moved(320.0, 200.0));
    app.input(key, &release(320.0, 200.0));
    assert_eq!(
        app.host.graph().revision(),
        rev_after_link,
        "no stale drag commit"
    );
    assert!(
        (chart_width(&app, key, left) - 460.0).abs() < 1.0,
        "drag cleared by link edit"
    );
}
