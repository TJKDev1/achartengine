use achart_core::{SeriesId, Timestamp};
use achart_draw::Point;
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    WheelDelta, WheelEvent,
};

use super::{MINUTE, bars, candles_and_sma, with_rows};
use crate::session::Session;
use crate::{Click, CrosshairAt, Event, Reaction, TimeRange};

/// The pointer doing `action` at (`x`, `y`).
fn pointer(action: PointerAction, x: f32, y: f32) -> Input {
    Input::Pointer(PointerEvent {
        action,
        point: Point::new(x, y),
        modifiers: Modifiers::default(),
    })
}

/// The wheel turning `notches` towards the user's screen at (`x`, 150).
fn wheel(notches: f32, x: f32) -> Input {
    Input::Wheel(WheelEvent {
        point: Point::new(x, 150.0),
        delta: WheelDelta::Lines { x: 0.0, y: notches },
        modifiers: Modifiers::default(),
    })
}

/// The pixel across of bar `i` of 30 bars a minute apart, on a plot from 24 to 344.
fn bar_x(i: f32) -> f32 {
    24.0 + 320.0 * i / 29.0
}

/// The series on the chart, in draw order: the candles, then the SMA's line.
fn series(session: &Session) -> Vec<SeriesId> {
    session.graph.series_in_order().map(|(id, _)| id).collect()
}

/// The range the session's chart shows, in milliseconds.
fn shown(session: &Session) -> Option<TimeRange> {
    session.chart.viewport.map(|viewport| TimeRange {
        from: crate::time::to_millis(viewport.start()),
        to: crate::time::to_millis(viewport.end()),
    })
}

#[test]
fn the_wheel_zooms_and_returns_the_range() {
    let (mut session, _, _) = candles_and_sma();
    session.draw();
    // The middle of the plot is minute 14.5; a notch shows 0.8 of the range around it.
    let reaction = session.input(&wheel(1.0, 184.0));
    let range = TimeRange {
        from: 2.9 * MINUTE,
        to: 26.1 * MINUTE,
    };
    assert_eq!(
        reaction,
        Reaction {
            redraw: true,
            events: vec![Event::Range(Some(range))],
        },
        "zoomed in"
    );
    assert_eq!(shown(&session), Some(range), "the chart's range");
    let still = session.input(&wheel(0.0, 184.0));
    assert_eq!(still, Reaction::default(), "a wheel that doesn't turn");
}

#[test]
fn a_drag_pans_and_home_shows_every_row_again() {
    let (mut session, feed, _) = candles_and_sma();
    session.draw();
    let pressed = session.input(&pointer(
        PointerAction::Pressed(Button::Primary),
        184.0,
        150.0,
    ));
    assert_eq!(pressed.events, [], "pressing moves nothing");
    // 100 pixels to the right shows 100 / 320 of the 29 minutes earlier.
    let moved = session.input(&pointer(PointerAction::Moved, 284.0, 150.0));
    assert!(moved.redraw, "redraw");
    let range = TimeRange {
        from: -9.0625 * MINUTE,
        to: 19.9375 * MINUTE,
    };
    assert_eq!(
        moved.events.first(),
        Some(&Event::Range(Some(range))),
        "the range moved: {:?}",
        moved.events
    );
    assert_eq!(
        moved.events.get(1),
        Some(&Event::Older { feed, before: 0.0 }),
        "the view reached the feed's first row"
    );
    assert!(
        matches!(moved.events.get(2), Some(Event::Crosshair(Some(_)))),
        "the pointer is over the plot: {:?}",
        moved.events
    );
    assert_eq!(moved.events.len(), 3, "{:?}", moved.events);
    let released = session.input(&pointer(
        PointerAction::Released(Button::Primary),
        284.0,
        150.0,
    ));
    assert_eq!(released.events, [], "a drag is no click");

    let home = Input::Key(KeyEvent {
        key: Key::Named(NamedKey::Home),
        unmodified: Key::Named(NamedKey::Home),
        state: KeyState::Pressed,
        modifiers: Modifiers::default(),
    });
    let reaction = session.input(&home);
    assert!(reaction.redraw, "redraw");
    assert_eq!(
        reaction.events.first(),
        Some(&Event::Range(None)),
        "every row"
    );
    assert_eq!(
        reaction.events.len(),
        2,
        "and the crosshair: {:?}",
        reaction.events
    );
}

#[test]
fn the_view_asks_for_older_rows_once_for_each_first_row() {
    let (mut session, feed, _) = candles_and_sma();
    session.draw();
    let drag = |session: &mut Session, from: f32, to: f32| -> Vec<Event> {
        session.input(&pointer(
            PointerAction::Pressed(Button::Primary),
            from,
            150.0,
        ));
        let moved = session.input(&pointer(PointerAction::Moved, to, 150.0));
        session.input(&pointer(
            PointerAction::Released(Button::Primary),
            to,
            150.0,
        ));
        moved
            .events
            .into_iter()
            .filter(|event| matches!(event, Event::Older { .. }))
            .collect()
    };
    let older = |before: f64| vec![Event::Older { feed, before }];
    assert_eq!(
        drag(&mut session, 150.0, 100.0),
        [],
        "a view moved later stays on the rows"
    );
    assert_eq!(
        drag(&mut session, 100.0, 200.0),
        older(0.0),
        "past the first row"
    );
    assert_eq!(drag(&mut session, 100.0, 120.0), [], "asked once");
    with_rows(&bars(-5, 5), |rows| session.prepend(feed, rows, 9.0)).unwrap();
    assert_eq!(
        drag(&mut session, 100.0, 300.0),
        older(-5.0 * MINUTE),
        "past the new first row"
    );
}

#[test]
fn the_crosshair_reports_each_row_and_each_series_value() {
    let (mut session, _, _) = candles_and_sma();
    let ids = series(&session);
    let moved = session.input(&pointer(PointerAction::Moved, bar_x(10.0), 150.0));
    let unbound = ids.iter().map(|&id| (id, None)).collect();
    assert_eq!(
        moved,
        Reaction {
            redraw: true,
            events: vec![Event::Crosshair(Some(CrosshairAt {
                time: 10.0 * MINUTE,
                values: unbound,
            }))],
        },
        "no values before the chart is drawn"
    );
    session.draw();
    let moved = session.input(&pointer(PointerAction::Moved, bar_x(12.0), 150.0));
    // Bar 12 closes at 22.5; the SMA averages the closes of bars 8 to 12.
    let average = (18.5 + 18.5 + 20.5 + 20.5 + 22.5) / 5.0;
    let values = vec![
        (*ids.first().unwrap(), Some(22.5)),
        (*ids.get(1).unwrap(), Some(average)),
    ];
    assert_eq!(
        moved.events,
        [Event::Crosshair(Some(CrosshairAt {
            time: 12.0 * MINUTE,
            values,
        }))],
        "the close and the average at bar 12"
    );
    let same_row = session.input(&pointer(PointerAction::Moved, bar_x(12.0) + 1.0, 150.0));
    assert_eq!(same_row.events, [], "the same row");
    let off = session.input(&pointer(PointerAction::Moved, 10.0, 150.0));
    assert_eq!(off.events, [Event::Crosshair(None)], "over the margin");
    let back = session.input(&pointer(PointerAction::Moved, bar_x(12.0), 150.0));
    assert_eq!(back.events.len(), 1, "back on the plot");
    let left = session.input(&pointer(PointerAction::Left, bar_x(12.0), 150.0));
    assert_eq!(left.events, [Event::Crosshair(None)], "left the canvas");
}

/// Where the tests click: bar 10, halfway down the plot.
fn click_point() -> (f32, f32) {
    (bar_x(10.0), 150.0)
}

/// The clicks of a press and release of the primary button at [`click_point`], with `between` in
/// between.
fn click(session: &mut Session, between: Option<Input>) -> Vec<Event> {
    let (x, y) = click_point();
    session.input(&pointer(PointerAction::Pressed(Button::Primary), x, y));
    if let Some(input) = between {
        session.input(&input);
    }
    let released = session.input(&pointer(PointerAction::Released(Button::Primary), x, y));
    released
        .events
        .into_iter()
        .filter(|event| matches!(event, Event::Click(_)))
        .collect()
}

#[test]
fn a_press_and_release_in_place_is_a_click() {
    let (mut session, _, _) = candles_and_sma();
    session.draw();
    let clicks = click(&mut session, None);
    let [Event::Click(found)] = clicks.as_slice() else {
        panic!("{clicks:?}");
    };
    // The plot's middle, between the lowest low, 9, and the highest high, 40.
    let value = found.value.unwrap();
    assert!((value - 24.5).abs() < 1e-9, "{value}");
    assert_eq!(
        *found,
        Click {
            time: 10.0 * MINUTE,
            value: Some(value),
            pane: Session::TOP_PANE,
        },
        "the row and the pane"
    );
}

#[test]
fn only_a_move_away_or_leaving_stops_a_click() {
    let (mut session, _, _) = candles_and_sma();
    session.draw();
    let (x, y) = click_point();
    let cases = [
        (
            pointer(PointerAction::Moved, x, y),
            1,
            "a move to the same point",
        ),
        (pointer(PointerAction::Moved, x + 1.0, y), 0, "a move away"),
        (pointer(PointerAction::Left, x, y), 0, "leaving the canvas"),
        (
            pointer(PointerAction::Pressed(Button::Secondary), x, y),
            1,
            "another button",
        ),
        (
            pointer(PointerAction::Released(Button::Secondary), x, y),
            1,
            "another button's release",
        ),
        (wheel(0.0, x), 1, "a wheel that doesn't turn"),
    ];
    for (between, count, case) in cases {
        assert_eq!(click(&mut session, Some(between)).len(), count, "{case}");
    }
    let released = session.input(&pointer(PointerAction::Released(Button::Primary), x, y));
    assert_eq!(released.events, [], "a release without a press");
}

#[test]
fn a_click_off_the_plot_is_no_click() {
    let (mut session, _, _) = candles_and_sma();
    session.draw();
    session.input(&pointer(
        PointerAction::Pressed(Button::Primary),
        10.0,
        150.0,
    ));
    let released = session.input(&pointer(
        PointerAction::Released(Button::Primary),
        10.0,
        150.0,
    ));
    assert_eq!(released.events, [], "over the margin");
    assert_eq!(
        session.last_step,
        Some(Timestamp(2_000_000)),
        "input doesn't step"
    );
}

#[test]
fn a_missing_value_reads_as_none_at_the_crosshair() {
    let mut session = super::session();
    let rows = crate::Rows {
        time: &[0.0, MINUTE, 2.0 * MINUTE],
        columns: &[&[1.0, f64::NAN, 3.0]],
    };
    let (feed, _) = session
        .add_feed(crate::FeedSchema::Points, &rows, 1.0)
        .unwrap();
    let line = achart_core::Settings::new().with("column", "value");
    let id = session
        .add_series(super::LINE, feed, Session::TOP_PANE, &line)
        .unwrap();
    session.draw();
    // Two minutes across 320 pixels: a minute is 160 pixels.
    let values_at = |session: &mut Session, x: f32| {
        let moved = session.input(&pointer(PointerAction::Moved, x, 150.0));
        match moved.events.as_slice() {
            [Event::Crosshair(Some(at))] => at.values.clone(),
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(
        values_at(&mut session, 184.0),
        [(id, None)],
        "the missing row"
    );
    assert_eq!(
        values_at(&mut session, 344.0),
        [(id, Some(3.0))],
        "the row after it"
    );
}
