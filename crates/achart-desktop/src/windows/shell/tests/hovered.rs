//! The chart under the pointer, as a View names it, and the headers of single charts (#1128).

use std::cell::Cell;

use achart_abi::Settings;
use achart_abi::settings_schema::StaticSettingsSchema;
use achart_core::Dataset;
use achart_series::{Bound, Drawn, Line, Series, SeriesError};
use achart_view::Frame as SeriesFrame;

use super::calls::{attach_price_series, show_close};
use super::plain::ctrl_shift_f12;
use super::view_data::{TRENDLINE, app_with_trendline};
use super::*;

/// Where a legend starts, and how wide the header above it is.
type Header = (Option<Point>, Option<f32>);

const OWN: Header = (None, None);

const fn header(x: f32, y: f32, width: f32) -> Header {
    (Some(Point::new(x, y)), Some(width))
}

impl App {
    /// Sends `input`, and draws if the window asks for it. Returns how many Views that took, and
    /// the chart that the shell was last told the pointer is over.
    fn point(&mut self, key: WindowKey, input: &Input) -> (u64, Option<ChartId>) {
        let routed = self.input(key, input);
        let views = if routed.redraw {
            self.draw_counting_views(key)
        } else {
            0
        };
        (views, self.asked(key).hovered)
    }

    /// The chart the window notes as the one under the pointer.
    fn noted(&self, key: WindowKey) -> Option<ChartId> {
        self.windows.open[&key].panel_state.shell.hovered
    }

    /// Lets a shell answer with a Charts item for the whole window that shows `chart` alone or the
    /// layout, with the headers `item` and `by_chart`.
    fn answer(
        &mut self,
        key: WindowKey,
        chart: Option<ChartId>,
        item: Header,
        by_chart: &[(ChartId, Header)],
    ) {
        let (legend, header_width) = item;
        let by_chart = by_chart
            .iter()
            .map(|&(chart, (legend, header_width))| ChartHeader {
                chart,
                legend,
                header_width,
            });
        let mut items = arranged(Vec::new(), None, None);
        items.items = vec![Item::Charts {
            area: rect(0.0, 0.0, 800.0, 400.0),
            chart,
            legend,
            header_width,
            by_chart: by_chart.collect(),
        }];
        let window = self.windows.open.get_mut(&key).unwrap();
        window.panel_state.shell.arranged = Some(items);
    }

    /// Where the views of `charts` put their legends, and how wide their headers are.
    fn headers<const N: usize>(&self, key: WindowKey, charts: [ChartId; N]) -> [Header; N] {
        let window = self.windows.window(key).unwrap();
        charts.map(|chart| {
            let view = window.view(chart).unwrap();
            (view.legend_origin(), view.header_width())
        })
    }
}

fn left_window() -> Input {
    pointer(PointerAction::Left, 0.0, 0.0)
}

#[test]
fn a_view_names_the_chart_under_the_pointer_only_when_it_changes() {
    let mut app = App::new("hovered-moves", true);
    let (key, left, right) = app.two_charts();
    app.panel(key);
    app.draw(key);
    assert_eq!(app.asked(key).hovered, None);
    // The charts end at the dock, at 560, and meet at 280.
    let on_left = moved(100.0, 200.0);
    assert_eq!(app.point(key, &on_left), (1, Some(left)));
    let inside = app.point(key, &moved(140.0, 230.0));
    assert_eq!(inside, (0, Some(left)), "inside the chart");
    let other = app.point(key, &moved(400.0, 200.0));
    assert_eq!(other, (1, Some(right)));
    for (x, y, over) in [(280.0, 200.0, "a divider"), (700.0, 200.0, "a panel")] {
        app.point(key, &on_left);
        assert_eq!(app.point(key, &moved(x, y)), (1, None), "{over}");
    }
    app.point(key, &on_left);
    let (_, over_bar) = app.point(key, &moved(100.0, 2.0));
    assert_eq!(over_bar, None, "the shell's bar");
    app.point(key, &on_left);
    assert_eq!(app.point(key, &left_window()), (1, None), "outside");
}

#[test]
fn what_lies_over_a_chart_takes_the_pointer_from_it() {
    let mut app = App::new("hovered-over", false);
    let (key, left, right) = app.two_charts();
    let node = app.panel(key);
    let whole = rect(0.0, 0.0, 800.0, 400.0);
    let mut items = arranged(vec![rect(0.0, 0.0, 800.0, 40.0)], Some(whole), None);
    for item in &mut items.items {
        if let Item::Panel { node: panel, .. } = item {
            *panel = node_number(node);
        }
    }
    app.input(key, &moved(100.0, 200.0));
    assert_eq!(app.noted(key), None, "without a shell");
    let window = app.windows.open.get_mut(&key).unwrap();
    window.panel_state.shell.arranged = Some(items);
    for (x, y, over) in [
        (100.0, 200.0, Some(left)),
        (100.0, 20.0, None),
        (500.0, 200.0, Some(right)),
        (700.0, 200.0, None),
        (500.0, 200.0, Some(right)),
    ] {
        app.input(key, &moved(x, y));
        assert_eq!(app.noted(key), over, "at {x}, {y}");
    }
}

#[test]
fn a_drag_keeps_the_chart_it_began_on() {
    let mut app = App::new("hovered-drag", true);
    let (key, left, right) = app.two_charts();
    app.draw(key);
    let (_, pressed) = app.point(key, &press(100.0, 200.0));
    assert_eq!(pressed, Some(left), "a press says it too");
    let across = app.point(key, &moved(600.0, 200.0));
    assert_eq!(across, (0, Some(left)));
    let released = app.point(key, &release(600.0, 200.0));
    assert_eq!(released, (1, Some(right)));
}

#[test]
fn a_drag_out_of_the_window_ends_the_hover() {
    let mut app = App::new("hovered-drag-out", true);
    let (key, left, _) = app.two_charts();
    app.draw(key);
    app.point(key, &press(100.0, 200.0));
    let outside = app.point(key, &left_window());
    assert_eq!(outside, (1, None), "the pointer left");
    app.point(key, &release(100.0, 200.0));

    app.point(key, &press(100.0, 200.0));
    let still = app.point(key, &moved(100.0, 460.0));
    assert_eq!(still, (0, Some(left)), "the drag goes on below the window");
    let released = app.point(key, &release(100.0, 460.0));
    assert_eq!(released, (1, None), "released there");
}

#[test]
fn a_divider_that_is_dragged_is_over_no_chart() {
    let mut app = App::new("hovered-drag-divider", true);
    let (key, _, right) = app.two_charts();
    app.draw(key);
    app.point(key, &moved(400.0, 200.0));
    app.point(key, &press(400.0, 200.0));
    for x in [500.0, 790.0] {
        let (_, over) = app.point(key, &moved(x, 200.0));
        assert_eq!(over, None, "the divider, with the pointer at {x}");
    }
    let (_, over) = app.point(key, &release(790.0, 200.0));
    assert_eq!(over, Some(right), "the divider stopped before it");
}

#[test]
fn a_release_on_a_divider_is_over_no_chart() {
    let mut app = App::new("hovered-release-divider", true);
    let (key, ..) = app.two_charts();
    app.draw(key);
    app.point(key, &press(100.0, 200.0));
    let released = app.point(key, &release(400.0, 200.0));
    assert_eq!(released, (1, None));
}

#[test]
fn the_secondary_button_is_over_the_chart_it_presses() {
    let mut app = App::new("hovered-secondary", true);
    let (key, left, _) = app.two_charts();
    app.draw(key);
    let menu = app.point(key, &secondary(100.0, 200.0));
    assert_eq!(menu.1, Some(left), "a press for the shell's menu");
    let up = pointer(PointerAction::Released(Button::Secondary), 100.0, 200.0);
    assert_eq!(app.point(key, &up).1, Some(left));
}

/// An app whose user has pressed once with the trend line tool on the right one of two charts.
fn app_drawing(test: &str) -> (App, WindowKey, ChartId, ChartId) {
    let mut app = app_with_trendline(test);
    let (key, left, right) = app.two_charts();
    let walk = attach_price_series(&mut app, left);
    show_close(&mut app, right, walk);
    app.draw(key);
    app.host.set_active_tool(Some(TRENDLINE)).unwrap();
    app.input(key, &press(500.0, 130.0));
    assert!(app.host.drawing_captured(right));
    (app, key, left, right)
}

#[test]
fn a_drawing_in_progress_keeps_its_chart() {
    let (mut app, key, left, right) = app_drawing("hovered-drawing");
    assert_eq!(app.noted(key), Some(right));
    app.input(key, &moved(120.0, 180.0));
    assert_eq!(app.noted(key), Some(right));
    app.input(key, &release(120.0, 200.0));
    assert!(!app.host.drawing_captured(right));
    assert_eq!(app.noted(key), Some(left));
}

#[test]
fn a_drawing_in_progress_lets_go_when_the_pointer_leaves_the_window() {
    let (mut app, key, left, right) = app_drawing("hovered-drawing-left");
    app.draw(key);
    assert_eq!(app.asked(key).hovered, Some(right));
    assert_eq!(app.point(key, &left_window()), (1, None));
    assert!(app.host.drawing_captured(right), "the drawing goes on");
    app.input(key, &moved(120.0, 180.0));
    assert_eq!(app.noted(key), None, "until it is done");
    app.input(key, &release(120.0, 200.0));
    assert_eq!(app.noted(key), Some(left));
}

#[test]
fn a_layer_of_the_app_takes_the_pointer_off_the_window() {
    let mut app = App::new("hovered-layer", true);
    let (key, left, right) = app.two_charts();
    let walk = attach_price_series(&mut app, left);
    show_close(&mut app, right, walk);
    app.draw(key);
    let on_left = moved(100.0, 200.0);
    let leave = |app: &mut App| {
        let redraw = app.windows.leave_pointer(&mut app.host, key, SIZE).unwrap();
        (redraw, app.windows.open[&key].hovered, app.noted(key))
    };
    app.point(key, &on_left);
    assert_eq!(app.windows.open[&key].hovered, Some(left), "its crosshair");
    assert_eq!(leave(&mut app), (true, None, None));
    assert_eq!(app.draw_counting_views(key), 1);
    assert_eq!(app.asked(key).hovered, None);
    assert_eq!(app.point(key, &on_left), (1, Some(left)), "it moved again");

    app.point(key, &press(100.0, 200.0));
    assert_eq!(leave(&mut app), (true, None, None), "in a drag");
    let after = app.point(key, &moved(600.0, 200.0));
    assert_eq!(after, (1, Some(right)), "the drag is over");
}

#[test]
fn a_layer_over_a_drawing_takes_the_crosshair_too() {
    let (mut app, key, _, right) = app_drawing("hovered-layer-drawing");
    // Without a gesture on it, the chart would hear of the pointer itself.
    app.windows.open.get_mut(&key).unwrap().hovered = Some(right);
    assert!(app.windows.leave_pointer(&mut app.host, key, SIZE).unwrap());
    assert_eq!(
        (app.windows.open[&key].hovered, app.noted(key)),
        (None, None)
    );
    assert!(app.host.drawing_captured(right));
}

#[test]
fn losing_the_keyboard_in_a_drag_ends_the_hover() {
    let mut app = App::new("hovered-focus-lost", true);
    let (key, left, right) = app.two_charts();
    app.draw(key);
    let focus = |app: &mut App, focused| {
        let redraw = app.windows.set_focused(&mut app.host, key, focused);
        (redraw, app.noted(key))
    };
    app.point(key, &moved(100.0, 200.0));
    let resting = focus(&mut app, false);
    assert_eq!(resting, (false, Some(left)), "the pointer rests there");
    focus(&mut app, true);
    app.point(key, &press(100.0, 200.0));
    app.point(key, &moved(600.0, 200.0));
    assert_eq!(focus(&mut app, false), (true, None));
    assert_eq!(app.draw_counting_views(key), 1);
    assert_eq!(app.asked(key).hovered, None);
    let after = app.point(key, &moved(610.0, 200.0));
    assert_eq!(after, (1, Some(right)));
}

#[test]
fn a_popover_takes_the_pointer_from_the_chart_under_it() {
    let mut app = App::new("hovered-popover", false);
    let (key, chart) = app.chart_window();
    let node = app.panel(key);
    let mut items = arranged(Vec::new(), None, None);
    let whole = rect(0.0, 0.0, 800.0, 400.0);
    items.items = vec![
        Item::Charts {
            area: whole,
            chart: None,
            legend: None,
            header_width: None,
            by_chart: Vec::new(),
        },
        Item::Panel {
            node: node_number(node),
            area: rect(100.0, 100.0, 200.0, 40.0),
            step: 1,
        },
    ];
    let window = app.windows.open.get_mut(&key).unwrap();
    window.panel_state.shell.arranged = Some(items);
    app.windows
        .focus_panel(&mut app.host, key, Some(node))
        .unwrap();
    app.draw(key);
    app.input(key, &key_press(Key::Character("m".into())));
    app.draw(key);
    let menu = app.host.panel_viewed(node).unwrap();
    let menu = menu.popover.as_ref().expect("its menu").rect;
    let (x, y) = (100.0 + menu.x + 1.0, 100.0 + menu.y + menu.height - 1.0);
    assert!(y > 140.0, "it reaches out of the panel, to {y}");
    app.input(key, &moved(x, y));
    assert_eq!(app.noted(key), None);
    app.input(key, &key_press(Key::Character("m".into())));
    app.draw(key);
    app.input(key, &moved(x, y));
    assert_eq!(app.noted(key), Some(chart), "it closed");
}

#[test]
fn a_finger_hovers_over_nothing() {
    let mut app = App::new("hovered-touch", true);
    let (key, left, _) = app.two_charts();
    app.draw(key);
    let tap = |app: &mut App, x| {
        for phase in [TouchPhase::Started, TouchPhase::Moved, TouchPhase::Ended] {
            app.point(key, &touch(phase, 1, x, 200.0));
        }
        app.asked(key).hovered
    };
    assert_eq!(tap(&mut app, 100.0), None);
    app.point(key, &moved(100.0, 200.0));
    let after = tap(&mut app, 600.0);
    assert_eq!(after, Some(left), "the pointer still rests there");
}

#[test]
fn a_chart_that_goes_is_no_longer_the_one_under_the_pointer() {
    let mut app = App::new("hovered-gone", true);
    let (key, left, right) = app.two_charts();
    let (other, first) = app.chart_window();
    app.draw(key);
    app.point(key, &moved(100.0, 200.0));
    app.windows.close_chart(&mut app.host, key, left).unwrap();
    assert_eq!(app.draw_counting_views(key), 1);
    assert_eq!(app.asked(key).hovered, None);

    app.point(key, &moved(110.0, 200.0));
    assert_eq!(app.asked(key).hovered, Some(right));
    let beside = Beside {
        next_to: first,
        direction: Direction::LeftToRight,
        place: Place::After,
    };
    let _split = app.windows.split(
        &mut app.host,
        key,
        Beside {
            next_to: right,
            ..beside
        },
        new_chart("SOL"),
    );
    app.windows
        .move_chart(&mut app.host, right, other, beside)
        .unwrap();
    for window in [key, other] {
        app.draw(window);
        assert_eq!(app.asked(window).hovered, None, "{window:?}");
    }
}

#[test]
fn the_list_of_hidden_panels_takes_the_pointer_from_the_chart_under_it() {
    let mut app = App::new("hovered-marks", true);
    let (key, chart) = app.chart_window();
    app.panel(key);
    assert!(app.windows.shell_command(&mut app.host, key, "hide-panels"));
    app.draw(key);
    let at = hidden::mark_center(&app, key, 0);
    let on_chart = moved(100.0, 200.0);
    assert_eq!(app.point(key, &on_chart).1, Some(chart));
    assert_eq!(app.point(key, &press(at.x, at.y)).1, None, "its mark");
    assert!(app.windows.hidden_panels_open(key));
    assert_eq!(app.point(key, &on_chart).1, None, "the list is open");
    app.point(key, &key_press(Key::Named(NamedKey::Escape)));
    assert!(!app.windows.hidden_panels_open(key));
    assert_eq!(app.noted(key), None, "the pointer rests");
    assert_eq!(app.point(key, &on_chart), (1, Some(chart)));
}

#[test]
fn the_shells_menu_ends_the_hover_until_the_pointer_moves_again() {
    let mut app = App::new("hovered-shells-menu", true);
    let (key, left, _) = app.two_charts();
    app.draw(key);
    let on_left = moved(100.0, 200.0);
    app.point(key, &on_left);
    app.input(key, &ctrl_shift_f12(KeyState::Pressed));
    assert!(app.windows.shells_menu_open(key));
    app.draw(key);
    assert_eq!(
        app.noted(key),
        None,
        "the plain window has no shell to tell"
    );
    app.input(key, &on_left);
    assert_eq!(app.noted(key), None);
    for _closes in ["the menu", "the plain window"] {
        app.input(key, &key_press(Key::Named(NamedKey::Escape)));
    }
    app.draw(key);
    assert_eq!(app.asked(key).hovered, None, "the pointer rests");
    assert_eq!(app.point(key, &on_left), (1, Some(left)));
}

#[test]
fn only_the_window_under_the_pointer_names_a_chart() {
    let mut app = App::new("hovered-windows", true);
    let (one, left, _) = app.two_charts();
    let (two, chart) = app.chart_window();
    for key in [one, two] {
        app.draw(key);
    }
    app.point(one, &moved(100.0, 200.0));
    assert_eq!(app.draw_counting_views(two), 0);
    assert_eq!(
        (app.asked(one).hovered, app.asked(two).hovered),
        (Some(left), None)
    );
    assert_eq!(app.point(one, &left_window()), (1, None));
    assert_eq!(app.point(two, &moved(100.0, 200.0)), (1, Some(chart)));
    assert_eq!(app.draw_counting_views(one), 0);
    assert_eq!(app.asked(one).hovered, None);
}

#[test]
fn another_shell_hears_of_the_pointer_once_it_moves() {
    let mut app = App::new("hovered-swap", true);
    let (key, left, _) = app.two_charts();
    app.draw(key);
    app.point(key, &moved(100.0, 200.0));
    app.start(None);
    app.draw(key);
    assert_eq!(app.asked(key).hovered, None);
    assert_eq!(app.point(key, &moved(110.0, 200.0)), (1, Some(left)));
}

#[test]
fn each_chart_has_its_own_header_or_the_items() {
    let mut app = App::new("header-by-chart", false);
    let (key, left, middle) = app.two_charts();
    let beside = Beside {
        next_to: middle,
        direction: Direction::LeftToRight,
        place: Place::After,
    };
    let right = app
        .windows
        .split(&mut app.host, key, beside, new_chart("SOL"))
        .unwrap();
    let charts = [left, middle, right];
    let (item, tall, wide) = (
        header(16.0, 40.0, 100.0),
        header(16.0, 64.0, 90.0),
        header(20.0, 40.0, 210.0),
    );
    let named = [(middle, tall), (left, wide)];
    app.answer(key, None, item, &named);
    app.draw(key);
    assert_eq!(app.headers(key, charts), [wide, tall, item]);
    let (exported, ..) = app.windows.export_view(key, middle).unwrap();
    assert_eq!(
        (exported.legend_origin(), exported.header_width()),
        (tall.0, None),
        "a picture has no header"
    );

    app.answer(key, None, item, &[(middle, OWN), (right, tall)]);
    app.draw(key);
    assert_eq!(
        app.headers(key, charts),
        [item, OWN, tall],
        "an entry's None counts too"
    );
    app.answer(key, Some(middle), item, &named);
    app.draw(key);
    assert_eq!(app.headers(key, [middle]), [tall], "shown alone");
    app.answer(key, Some(right), item, &named);
    app.draw(key);
    assert_eq!(app.headers(key, [right]), [item], "with entries of others");
    app.windows.close_chart(&mut app.host, key, left).unwrap();
    app.answer(key, None, item, &named);
    app.draw(key);
    let others = app.headers(key, [middle, right]);
    assert_eq!(others, [tall, item], "with an entry of one that went");
}

#[test]
fn a_header_stays_with_the_answer_and_not_with_the_chart() {
    let mut app = App::new("header-moved", false);
    let (key, moving, _) = app.two_charts();
    let (other, there) = app.chart_window();
    let (item, own) = (header(16.0, 40.0, 100.0), header(16.0, 64.0, 90.0));
    app.answer(key, None, item, &[(moving, own)]);
    app.answer(other, None, item, &[]);
    app.draw(key);
    assert_eq!(app.headers(key, [moving]), [own]);
    let beside = Beside {
        next_to: there,
        direction: Direction::LeftToRight,
        place: Place::After,
    };
    app.windows
        .move_chart(&mut app.host, moving, other, beside)
        .unwrap();
    app.draw(other);
    assert_eq!(app.headers(other, [moving]), [item], "as that window says");
    app.answer(other, None, item, &[(moving, own)]);
    app.draw(other);
    assert_eq!(app.headers(other, [there, moving]), [item, own]);
}

#[test]
fn the_plain_window_has_no_headers() {
    let mut app = App::new("header-plain", true);
    let (key, left, right) = app.two_charts();
    app.draw(key);
    let own = header(16.0, 64.0, 90.0);
    app.answer(key, None, own, &[(left, own)]);
    let legends = |app: &App| {
        let window = &app.windows.open[&key];
        [left, right].map(|chart| window.legend_place(chart))
    };
    assert_eq!(legends(&app), [own, own]);
    app.input(key, &ctrl_shift_f12(KeyState::Pressed));
    app.draw(key);
    assert_eq!(legends(&app), [OWN, OWN]);
    assert_eq!(app.headers(key, [left, right]), [OWN, OWN]);
}

thread_local! {
    /// How often a [`Counted`] series drew in this test.
    static DRAWS: Cell<usize> = const { Cell::new(0) };
}

/// A line that counts how often it draws.
struct Counted;

impl Series for Counted {
    fn settings(&self) -> StaticSettingsSchema {
        Line.settings()
    }

    fn bind(&self, settings: &Settings) -> Result<Bound, SeriesError> {
        Line.bind(settings)
    }

    fn draw(
        &self,
        settings: &Settings,
        inputs: &[&Dataset],
        frame: &SeriesFrame,
    ) -> Result<Drawn, SeriesError> {
        DRAWS.set(DRAWS.get() + 1);
        Line.draw(settings, inputs, frame)
    }
}

#[test]
fn another_header_for_one_chart_draws_the_others_as_they_were() {
    let mut app = App::new("header-redraw", false);
    let (key, left, right) = app.two_charts();
    app.host
        .add_native_series("test.line", || Box::new(Counted))
        .unwrap();
    let walk = attach_price_series(&mut app, left);
    show_close(&mut app, right, walk);
    let item = header(16.0, 40.0, 100.0);
    // Each text of the left chart and of the right one, and how often a series drew.
    let mut drawn_with = |y, width| {
        app.answer(key, None, item, &[(left, header(16.0, y, width))]);
        let before = DRAWS.get();
        let texts = labels(&app.draw(key));
        let (left, right): (Vec<_>, Vec<_>) = texts.into_iter().partition(|(_, at)| at.x < 400.0);
        (left, right, DRAWS.get() - before)
    };
    let legend = |texts: &[(String, Point)]| -> Vec<(String, f32)> {
        let rows = texts
            .iter()
            .filter(|(_, at)| at.x.to_bits() == 16.0_f32.to_bits());
        rows.map(|(text, at)| (text.clone(), at.y)).collect()
    };
    let (first, others, draws) = drawn_with(40.0, 100.0);
    assert!(draws >= 2, "both lines");
    let (moved, same, draws) = drawn_with(90.0, 100.0);
    assert_eq!(same, others);
    assert_eq!(draws, 1, "its axis makes room, the other one's doesn't");
    let (before, after) = (legend(&first), legend(&moved));
    assert!(!before.is_empty());
    let expected: Vec<_> = before
        .into_iter()
        .map(|(text, y)| (text, y + 50.0))
        .collect();
    assert_eq!(after, expected);
    let (_, same, draws) = drawn_with(90.0, 130.0);
    assert_eq!((same, draws), (others, 0), "a wider header");
}
