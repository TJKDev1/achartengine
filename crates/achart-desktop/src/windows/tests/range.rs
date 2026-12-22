//! Tests of setting an open chart's range, and of the range charts start on (#851).

use achart_core::Series;
use achart_view::{Latest, Viewport};

use super::*;

/// The newest rows, `bar_width` pixels apart, with four bars of room.
fn latest(bar_width: f64) -> ChartRange {
    ChartRange::Latest(Latest::new(bar_width, 4.0).unwrap())
}

fn fixed() -> ChartRange {
    ChartRange::Fixed(Viewport::new(Timestamp(20), Timestamp(40)).unwrap())
}

/// An app whose charts start on [`latest`] at 7.5 pixels.
fn starting_on_latest(test: &str) -> App {
    let mut app = App::new(test, true);
    app.windows.set_starting_range(latest(7.5));
    app
}

#[test]
fn an_open_charts_range_is_set_without_an_undo_step() {
    let mut app = App::new("range-set", true);
    let key = app.open(None);
    let chart = app.first(key);
    let revision = app.host.graph().revision();

    let changed = app.windows.set_range(key, chart, latest(7.5));
    assert!(changed.unwrap(), "it changed");
    assert_eq!(app.range(key, chart), latest(7.5));
    let changed = app.windows.set_range(key, chart, latest(7.5));
    assert!(!changed.unwrap(), "it showed that already");
    assert_eq!(app.host.graph().revision(), revision, "nothing recorded");

    assert!(matches!(
        app.windows.set_range(WindowKey(9), chart, latest(7.5)),
        Err(WindowError::NoSuchWindow(WindowKey(9)))
    ));
    assert!(matches!(
        app.windows.set_range(key, ChartId(80), latest(7.5)),
        Err(WindowError::Layout(ChartLayoutError::NoSuchChart(ChartId(
            80
        ))))
    ));
}

impl App {
    /// Rebinds the first line to 30 rows in place of 10, so its newest bar moves.
    fn show_longer_rows(&mut self) {
        let times = (0..30).map(|row| row * 10).collect();
        let rows = testing::rows(self.host.graph_mut(), times).unwrap();
        self.host.graph_mut().step(Timestamp(1)).unwrap();
        let first = self.host.graph().series_in_order().next();
        let (id, line) = first.map(|(id, line)| (id, line.clone())).unwrap();
        let rebound = Series {
            inputs: vec![rows.output(0)],
            ..line
        };
        self.host.graph_mut().set_series(id, rebound).unwrap();
    }
}

#[test]
fn new_rows_and_a_resize_leave_nothing_to_save() {
    let mut app = App::new("range-saved", true);
    let key = app.open(None);
    let chart = app.first(key);
    app.windows.set_range(key, chart, latest(20.0)).unwrap();
    let before = app.draw(key, ONE);
    let saved = app.windows.saved();
    app.show_longer_rows();
    assert_ne!(app.draw(key, ONE), before, "it follows the new rows");
    app.draw(key, TWO);
    assert_eq!(
        app.windows.saved(),
        saved,
        "an app that compares it saves nothing"
    );
}

#[test]
fn a_chart_an_undo_brings_back_starts_over() {
    let mut app = starting_on_latest("range-undo");
    let key = app.open(None);
    let chart = app.first(key);
    assert_eq!(
        app.range(key, chart),
        ChartRange::All,
        "the app gave this one its range"
    );
    app.windows.close(&mut app.host, key);
    app.undo();
    assert_eq!(app.range(key, chart), latest(7.5));
}

/// Which label a test changes.
#[derive(Clone, Copy, Debug)]
enum Relabel {
    Symbol,
    Timeframe,
}

impl App {
    /// Gives `chart` a new symbol or timeframe on the graph alone, as `Host::open_entry` does.
    fn relabel(&mut self, chart: ChartId, label: Relabel, to: &str) {
        match label {
            Relabel::Symbol => self.host.set_chart_symbol(chart, to.into()),
            Relabel::Timeframe => self.host.set_chart_timeframe(chart, to.into()),
        }
        .unwrap();
    }
}

#[test]
fn a_new_symbol_or_timeframe_moves_a_chart_off_a_range_that_doesnt_suit_it() {
    let mut app = starting_on_latest("range-relabel");
    let key = app.open(None);
    let chart = app.first(key);
    // The range before, after a new symbol, and after a new timeframe.
    let cases = [
        (fixed(), latest(7.5), latest(7.5), "a range of times"),
        (
            ChartRange::All,
            ChartRange::All,
            ChartRange::All,
            "every row",
        ),
        (latest(12.0), latest(12.0), latest(12.0), "the user's width"),
        (latest(1.0), latest(1.0), latest(1.0), "bars a pixel apart"),
        (
            latest(0.9),
            latest(0.9),
            latest(7.5),
            "bars closer than that",
        ),
    ];
    for (row, (before, after_symbol, after_timeframe, case)) in cases.into_iter().enumerate() {
        for (label, expected) in [
            (Relabel::Symbol, after_symbol),
            (Relabel::Timeframe, after_timeframe),
        ] {
            app.windows.set_range(key, chart, before).unwrap();
            app.draw(key, ONE);
            app.relabel(chart, label, &format!("{row}"));
            app.draw(key, ONE);
            assert_eq!(app.range(key, chart), expected, "{case}, a new {label:?}");
        }
    }
}

#[test]
fn an_input_before_the_next_draw_starts_from_the_starting_range() {
    let mut app = starting_on_latest("range-relabel-input");
    let key = app.open(None);
    let chart = app.first(key);
    app.windows.set_range(key, chart, fixed()).unwrap();
    app.draw(key, ONE);
    app.relabel(chart, Relabel::Symbol, "ETH");
    app.input(key, &pointer(PointerAction::Moved, 100.0, 50.0), ONE);
    assert_eq!(app.range(key, chart), latest(7.5));
}

#[test]
fn a_window_that_isnt_drawn_starts_over_too() {
    let mut app = starting_on_latest("range-relabel-hidden");
    let (shown, hidden) = (app.open(None), app.open(None));
    let chart = app.first(hidden);
    app.windows.set_range(hidden, chart, fixed()).unwrap();
    app.draw(shown, ONE);
    app.relabel(chart, Relabel::Symbol, "ETH");
    app.draw(shown, ONE);
    assert_eq!(app.range(hidden, chart), latest(7.5));
}

#[test]
fn a_chart_that_moves_right_after_its_new_symbol_starts_over() {
    let mut app = starting_on_latest("range-relabel-move");
    let (from, to) = (app.open(None), app.open(None));
    let chart = app.first(from);
    app.windows.set_range(from, chart, fixed()).unwrap();
    app.draw(from, ONE);
    app.relabel(chart, Relabel::Symbol, "ETH");
    let beside = right_of(app.first(to));
    app.move_chart(chart, to, beside).unwrap();
    assert_eq!(app.range(to, chart), fixed(), "moved as it was");
    app.draw(to, TWO);
    assert_eq!(app.range(to, chart), latest(7.5));
}

#[test]
fn a_restored_chart_keeps_its_range_whatever_its_id_showed_before() {
    let mut app = starting_on_latest("range-restore");
    let key = app.open(None);
    let chart = app.first(key);
    app.windows.set_range(key, chart, fixed()).unwrap();
    app.draw(key, ONE);
    let saved = app.windows.saved();
    app.relabel(chart, Relabel::Symbol, "ETH");
    app.windows
        .restore(app.host.graph(), &saved, |_, _, _| ChartView::new())
        .unwrap();
    app.draw(key, ONE);
    assert_eq!(app.range(key, chart), fixed());
}

#[test]
fn a_range_set_for_the_new_symbol_stays() {
    let mut app = starting_on_latest("range-relabel-set");
    let key = app.open(None);
    let chart = app.first(key);
    app.draw(key, ONE);
    app.relabel(chart, Relabel::Symbol, "ETH");
    app.windows.set_range(key, chart, fixed()).unwrap();
    app.draw(key, ONE);
    assert_eq!(app.range(key, chart), fixed());
}

/// A chart that went to `1m` and then to a fixed range, in an app drawn since.
fn fixed_after_a_new_timeframe(test: &str) -> (App, WindowKey, ChartId) {
    let mut app = starting_on_latest(test);
    let key = app.open(None);
    let chart = app.first(key);
    app.windows
        .set_timeframe(&mut app.host, key, chart, "1m")
        .unwrap();
    app.windows.set_range(key, chart, fixed()).unwrap();
    app.draw(key, ONE);
    (app, key, chart)
}

#[test]
fn undoing_a_new_timeframe_starts_over() {
    let (mut app, key, chart) = fixed_after_a_new_timeframe("range-relabel-undo");
    app.undo();
    app.draw(key, ONE);
    assert_eq!(app.range(key, chart), latest(7.5));
}

#[test]
fn an_abandoned_timeframe_change_keeps_the_range() {
    let (mut app, key, chart) = fixed_after_a_new_timeframe("range-relabel-abandon");
    app.host.graph_mut().begin_group();
    app.relabel(chart, Relabel::Timeframe, "1d");
    let abandoned = app
        .host
        .with_factory(|graph, factory| graph.abandon_group(factory));
    assert!(abandoned.is_ok(), "taken back");
    app.draw(key, ONE);
    assert_eq!(app.range(key, chart), fixed());
}

#[test]
fn a_linked_symbol_moves_every_chart_it_reaches_off_a_fixed_range() {
    let mut app = starting_on_latest("range-linked");
    let linked = [app.open(Some(1)), app.open(Some(1))];
    let other = app.open(None);
    let all = [linked[0], linked[1], other];
    for key in all {
        let chart = app.first(key);
        app.windows.set_range(key, chart, fixed()).unwrap();
        app.draw(key, ONE);
    }
    let first = app.first(linked[0]);
    app.windows
        .set_symbol(&mut app.host, linked[0], first, "BTC")
        .unwrap();
    for key in all {
        app.draw(key, ONE);
    }
    for key in linked {
        assert_eq!(app.range(key, app.first(key)), latest(7.5), "{key:?}");
    }
    assert_eq!(app.range(other, app.first(other)), fixed(), "not linked");
}
