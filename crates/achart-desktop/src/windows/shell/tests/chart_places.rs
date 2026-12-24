//! What a View tells the shell of where each chart is and which is active (#1055).

use achart_abi::shell::{ChartShares, WindowView};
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
            .map(|chart| (chart.id, chart.shares.area_in(place)))
            .collect();
        assert_eq!(told, drawn);
    }

    /// Draws the window, and returns how many Views that took.
    fn views(&mut self, key: WindowKey) -> u64 {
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

/// The shares of a chart as wide as `left` to `right` and as tall as `top` to `bottom`.
const fn shares(left: f64, top: f64, right: f64, bottom: f64) -> ChartShares {
    ChartShares {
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
    assert_eq!(app.views(key), 1);
    let listed = |app: &App| -> Vec<(ChartId, ChartShares)> {
        let view = app.asked(key);
        view.charts.iter().map(|c| (c.id, c.shares)).collect()
    };
    assert_eq!(listed(&app), [(left, ChartShares::WHOLE)]);
    let right = app.split(key, left, Direction::LeftToRight);
    assert_eq!(app.views(key), 1, "a split");
    assert_eq!(
        listed(&app),
        [
            (left, shares(0.0, 0.0, 0.5, 1.0)),
            (right, shares(0.5, 0.0, 1.0, 1.0)),
        ]
    );
    app.assert_places(key);
    let below = app.split(key, right, Direction::TopToBottom);
    assert_eq!(app.views(key), 1, "a split in a split");
    assert_eq!(
        listed(&app),
        [
            (left, shares(0.0, 0.0, 0.5, 1.0)),
            (right, shares(0.5, 0.0, 1.0, 0.5)),
            (below, shares(0.5, 0.5, 1.0, 1.0)),
        ]
    );
    app.assert_places(key);
    assert_eq!(app.views(key), 0, "nothing changed");
    let small = LogicalSize::new(311, 207);
    app.windows
        .draw_window(&mut app.host, key, small, &app.theme)
        .unwrap();
    let resized = app.asked(key);
    assert_eq!((resized.width, resized.height), (311.0, 207.0));
    app.draw(key);
    assert_eq!(resized.charts, app.asked(key).charts, "at another size");
    app.windows.close_chart(&mut app.host, key, left).unwrap();
    assert_eq!(app.views(key), 1, "a chart less");
    assert_eq!(
        listed(&app),
        [
            (right, shares(0.0, 0.0, 1.0, 0.5)),
            (below, shares(0.0, 0.5, 1.0, 1.0)),
        ]
    );
    app.assert_places(key);
}

#[test]
fn a_dragged_divider_sends_a_view_for_each_place_it_is_at() {
    let mut app = App::new("shell-chart-places-drag", true);
    let (key, left, _) = app.two_charts();
    app.draw(key);
    let edge = |app: &App| app.asked(key).charts[0].shares.right;
    assert_eq!(edge(&app).to_bits(), 0.5_f64.to_bits());
    let window = app.windows.window(key).unwrap();
    let area = window.area(left, SIZE).unwrap();
    let (x, y) = (pixel(area.x.end), 200.0);
    let _pressed = app.input(key, &press(x, y));
    app.draw(key);
    for by in [40.0_f32, 80.0] {
        let _dragged = app.input(key, &moved(x + by, y));
        assert_eq!(app.views(key), 1, "moved by {by}");
        let expected = 0.5 + f64::from(by) / f64::from(x * 2.0);
        assert!((edge(&app) - expected).abs() < 1e-6, "{}", edge(&app));
        app.assert_places(key);
        assert_eq!(app.views(key), 0, "it rests");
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
    let _pressed = app.input(key, &press(x, y));
    let _released = app.input(key, &release(x, y));
    assert_eq!(app.views(key), 1, "another chart is active");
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
    assert_eq!(app.views(key), 0, "nothing changed");
}

#[test]
fn a_chart_shown_alone_is_active_in_the_same_draw() {
    let mut app = App::new("shell-active-alone", false);
    let (key, left, right) = app.two_charts();
    app.start(Some(alone(&[(key, right)])));
    assert_eq!(app.focus(key), Some(left));
    assert_eq!(
        app.views(key),
        2,
        "the answer hid the active chart, so the shell is told once more"
    );
    let view = app.asked(key);
    assert_eq!(view.active, Some(right));
    assert_eq!(
        view.charts[1].shares,
        shares(0.5, 0.0, 1.0, 1.0),
        "its part of the layout stays"
    );
    assert_eq!(app.views(key), 0, "nothing changed");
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
