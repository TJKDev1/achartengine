//! What a View tells the shell of where each chart is and which is active (#1055).

use achart_abi::shell::{LayoutPart, WindowView};
use achart_view::Area;

use super::*;
use crate::keymap::ReservedAction;

impl App {
    /// The View the shell was last sent of the window `key`.
    fn asked(&self, key: WindowKey) -> WindowView {
        self.host.shell_asked(WindowId(key.0)).unwrap().clone()
    }

    /// Splits `next_to` in the window `key`, the new chart after it.
    fn split(&mut self, key: WindowKey, next_to: ChartId, direction: Direction) -> ChartId {
        let beside = Beside {
            next_to,
            direction,
            place: Place::After,
        };
        self.windows
            .split(&mut self.host, key, beside, new_chart("SOL"))
            .unwrap()
    }

    /// Asserts that the View the shell was last sent puts every chart where the window draws it.
    #[track_caller]
    fn assert_places(&mut self, key: WindowKey) {
        let window = self.windows.window(key).unwrap();
        let (place, _) = window.arranged().unwrap().charts().unwrap();
        let drawn = window.chart_areas(SIZE);
        let told: Vec<(ChartId, Area)> = self
            .asked(key)
            .charts
            .iter()
            .map(|chart| (chart.id, chart.part.area_in(place)))
            .collect();
        assert_eq!(told, drawn);
    }

    /// Draws the window, and returns how many Views that took.
    fn draw_counting_views(&mut self, key: WindowKey) -> u64 {
        let before = self.host.shell_views();
        self.draw(key);
        self.host.shell_views() - before
    }
}

/// `at` as a pointer event has it.
#[expect(clippy::cast_possible_truncation, reason = "a pixel of a small window")]
fn pixel(at: f64) -> f32 {
    at as f32
}

/// The part of a chart as wide as `left` to `right` and as tall as `top` to `bottom`.
const fn part(left: f64, top: f64, right: f64, bottom: f64) -> LayoutPart {
    LayoutPart {
        left,
        top,
        right,
        bottom,
    }
}

#[test]
fn a_view_gives_each_chart_its_part_of_the_layout() {
    let mut app = App::new("shell-chart-places", true);
    let (key, left) = app.chart_window();
    assert_eq!(app.draw_counting_views(key), 1);
    let listed = |app: &App| -> Vec<(ChartId, LayoutPart)> {
        let view = app.asked(key);
        view.charts.iter().map(|c| (c.id, c.part)).collect()
    };
    assert_eq!(listed(&app), [(left, LayoutPart::WHOLE)]);
    let right = app.split(key, left, Direction::LeftToRight);
    assert_eq!(app.draw_counting_views(key), 1, "a split");
    assert_eq!(
        listed(&app),
        [
            (left, part(0.0, 0.0, 0.5, 1.0)),
            (right, part(0.5, 0.0, 1.0, 1.0)),
        ]
    );
    app.assert_places(key);
    let below = app.split(key, right, Direction::TopToBottom);
    assert_eq!(app.draw_counting_views(key), 1, "a split in a split");
    assert_eq!(
        listed(&app),
        [
            (left, part(0.0, 0.0, 0.5, 1.0)),
            (right, part(0.5, 0.0, 1.0, 0.5)),
            (below, part(0.5, 0.5, 1.0, 1.0)),
        ]
    );
    app.assert_places(key);
    assert_eq!(app.draw_counting_views(key), 0, "nothing changed");
    let small = LogicalSize::new(311, 207);
    app.windows
        .draw_window(&mut app.host, key, small, &app.theme)
        .unwrap();
    let resized = app.asked(key);
    assert_eq!((resized.width, resized.height), (311.0, 207.0));
    app.draw(key);
    assert_eq!(resized.charts, app.asked(key).charts, "at another size");
    app.windows.close_chart(&mut app.host, key, left).unwrap();
    assert_eq!(app.draw_counting_views(key), 1, "a chart less");
    assert_eq!(
        listed(&app),
        [
            (right, part(0.0, 0.0, 1.0, 0.5)),
            (below, part(0.0, 0.5, 1.0, 1.0)),
        ]
    );
    app.assert_places(key);
}

#[test]
fn a_dragged_divider_sends_a_view_for_each_place_it_is_at() {
    let mut app = App::new("shell-chart-places-drag", true);
    let (key, left, _) = app.two_charts();
    app.draw(key);
    let edge = |app: &App| app.asked(key).charts[0].part.right;
    assert_eq!(edge(&app).to_bits(), 0.5_f64.to_bits());
    let window = app.windows.window(key).unwrap();
    let area = window.area(left, SIZE).unwrap();
    let (x, y) = (pixel(area.x.end), 200.0);
    let _pressed = app.input(key, &press(x, y));
    app.draw(key);
    for by in [40.0_f32, 80.0] {
        let _dragged = app.input(key, &moved(x + by, y));
        assert_eq!(app.draw_counting_views(key), 1, "moved by {by}");
        let expected = 0.5 + f64::from(by) / f64::from(x * 2.0);
        assert!((edge(&app) - expected).abs() < 1e-6, "{}", edge(&app));
        app.assert_places(key);
        assert_eq!(app.draw_counting_views(key), 0, "it rests");
    }
    let _released = app.input(key, &release(x + 80.0, y));
    let after = edge(&app);
    app.draw(key);
    assert_eq!(edge(&app).to_bits(), after.to_bits(), "let go where it was");
}

#[test]
fn a_view_names_the_active_chart_whatever_has_the_keyboard() {
    let mut app = App::new("shell-active-chart", true);
    let (key, left, right) = app.two_charts();
    let node = app.panel(key);
    app.draw(key);
    let told = |app: &App| {
        let view = app.asked(key);
        (view.active, view.keyboard)
    };
    assert_eq!(told(&app), (Some(left), KeyboardTarget::Chart(left)));
    // By a click.
    let area = app.windows.window(key).unwrap().area(right, SIZE).unwrap();
    let (x, y) = (pixel(area.x.start) + 40.0, 200.0);
    // The pointer rests there already, so the press alone has to ask for the redraw.
    let _moved = app.input(key, &moved(x, y));
    app.draw(key);
    assert!(app.input(key, &press(x, y)).redraw, "for the shell's mark");
    let released = app.input(key, &release(x, y));
    assert!(!released.redraw, "the chart is active already");
    assert_eq!(app.draw_counting_views(key), 1, "another chart is active");
    assert_eq!(told(&app), (Some(right), KeyboardTarget::Chart(right)));
    // By the key that goes to the next part of the window, and back.
    let number = node_number(node);
    for (keyboard, action) in [
        (KeyboardTarget::Panel(number), ReservedAction::FocusNext),
        (KeyboardTarget::Chart(right), ReservedAction::FocusNext),
        (KeyboardTarget::Panel(number), ReservedAction::FocusPrevious),
    ] {
        assert!(app.windows.cycle_focus(&mut app.host, key, action, SIZE));
        app.draw(key);
        assert_eq!(told(&app), (Some(right), keyboard), "{action:?}");
    }
    for keyboard in [KeyboardTarget::Shell, KeyboardTarget::Chart(left)] {
        app.windows
            .set_keyboard_target(&mut app.host, key, keyboard)
            .unwrap();
        app.draw(key);
        let active = if keyboard == KeyboardTarget::Shell {
            right
        } else {
            left
        };
        assert_eq!(told(&app), (Some(active), keyboard));
    }
    assert_eq!(app.draw_counting_views(key), 0, "nothing changed");
}

#[test]
fn a_chart_shown_alone_is_active_in_the_same_draw() {
    let mut app = App::new("shell-active-alone", false);
    let (key, left, right) = app.two_charts();
    app.start(Some(alone(&[(key, right)])));
    assert_eq!(app.focus(key), Some(left));
    assert_eq!(
        app.draw_counting_views(key),
        2,
        "the answer hid the active chart, so the shell is told once more"
    );
    let view = app.asked(key);
    assert_eq!(view.active, Some(right));
    assert_eq!(
        view.keyboard,
        KeyboardTarget::Chart(left),
        "the hidden chart kept it"
    );
    assert_eq!(
        view.charts[1].part,
        part(0.5, 0.0, 1.0, 1.0),
        "its part of the layout stays"
    );
    assert_eq!(app.draw_counting_views(key), 0, "nothing changed");
    let _all = app.click(key, "All");
    app.draw(key);
    assert_eq!(app.asked(key).active, Some(left), "the whole layout again");
}

#[test]
fn a_window_without_a_chart_has_none_active() {
    let mut app = App::new("shell-active-none", true);
    let (key, _) = app
        .windows
        .open_panel_window(&mut app.host, "test.panel", no_settings())
        .unwrap();
    app.draw(key);
    assert_eq!(app.asked(key).active, None);
}

#[test]
fn a_tap_that_makes_another_chart_active_asks_for_a_redraw() {
    let mut app = App::new("shell-active-tap", true);
    let (key, left, right) = app.two_charts();
    app.draw(key);
    let window = app.windows.window(key).unwrap();
    let x = pixel(window.area(right, SIZE).unwrap().x.start) + 40.0;
    assert!(
        app.input(key, &touch(TouchPhase::Started, 1, x, 200.0))
            .redraw
    );
    let _lifted = app.input(key, &touch(TouchPhase::Ended, 1, x, 200.0));
    app.draw(key);
    assert_eq!(app.asked(key).active, Some(right));
    assert_ne!(left, right);
}

#[test]
fn the_active_chart_that_is_closed_leaves_the_first_one_active() {
    let mut app = App::new("shell-active-closed", true);
    let (key, left, right) = app.two_charts();
    let below = app.split(key, right, Direction::TopToBottom);
    app.windows
        .set_keyboard_target(&mut app.host, key, KeyboardTarget::Chart(below))
        .unwrap();
    app.draw(key);
    assert_eq!(app.asked(key).active, Some(below));
    app.windows.close_chart(&mut app.host, key, below).unwrap();
    assert_eq!(app.draw_counting_views(key), 1);
    assert_eq!(app.asked(key).active, Some(left));
}

#[test]
fn each_window_has_an_active_chart_of_its_own() {
    let mut app = App::new("shell-active-windows", true);
    let (first, _, right) = app.two_charts();
    let (second, only) = app.chart_window();
    app.windows
        .set_keyboard_target(&mut app.host, first, KeyboardTarget::Chart(right))
        .unwrap();
    app.draw(first);
    app.draw(second);
    assert_eq!(app.asked(first).active, Some(right));
    assert_eq!(app.asked(second).active, Some(only));
    assert_eq!(app.asked(second).charts[0].part, LayoutPart::WHOLE);
    let changed = app
        .windows
        .set_keyboard_target(&mut app.host, second, KeyboardTarget::Shell)
        .unwrap();
    assert!(changed);
    app.draw(second);
    assert_eq!(
        app.draw_counting_views(first),
        0,
        "the other window's keyboard"
    );
}

#[test]
fn a_divider_stops_where_a_chart_would_be_too_small() {
    let mut app = App::new("shell-chart-places-minimum", true);
    let (key, left, _) = app.two_charts();
    app.draw(key);
    let window = app.windows.window(key).unwrap();
    let whole = window.arranged().unwrap().charts().unwrap().0.width;
    let x = pixel(window.area(left, SIZE).unwrap().x.end);
    let _pressed = app.input(key, &press(x, 200.0));
    let _dragged = app.input(key, &moved(-500.0, 200.0));
    app.draw(key);
    let edge = app.asked(key).charts[0].part.right;
    assert!((edge - 40.0 / f64::from(whole)).abs() < 1e-6, "{edge}");
    app.assert_places(key);
    let _further = app.input(key, &moved(-600.0, 200.0));
    assert_eq!(app.draw_counting_views(key), 0, "it is as far as it goes");
}

#[test]
fn a_shell_that_changes_its_answer_each_time_is_asked_twice_a_draw() {
    let mut app = App::new("shell-active-alternate", true);
    let (key, left, right) = app.two_charts();
    app.draw(key);
    assert!(app.host.shell_command(WindowId(key.0), "alternate"));
    for draw in 0..3 {
        assert_eq!(app.draw_counting_views(key), 2, "draw {draw}");
    }
    let shown = app.windows.window(key).unwrap().chart_areas(SIZE);
    assert_eq!(shown.len(), 1, "one of {left:?} and {right:?}: {shown:?}");
}
