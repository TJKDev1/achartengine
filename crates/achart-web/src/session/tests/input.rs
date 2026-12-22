use achart_core::{SeriesId, Timestamp};
use achart_draw::Point;
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    TouchEvent, TouchPhase, WheelDelta, WheelEvent,
};

use achart_abi::Settings;

use super::{MINUTE, bars, candles_and_sma, with_rows};
use crate::session::Session;
use crate::session::input::time_range;
use crate::{
    Click, CrosshairAt, Event, Latest, LatestError, Reaction, ShownRange, TimeRange, WebError,
};

/// The event of a view that stays on `times`.
fn fixed_range_event(times: TimeRange) -> Event {
    let latest = None;
    Event::Range(Some(ShownRange { times, latest }))
}

/// `reaction` without how the view follows, for tests that check only the times it shows.
fn times_only(mut reaction: Reaction) -> Reaction {
    for event in &mut reaction.events {
        if let Event::Range(Some(range)) = event {
            range.latest = None;
        }
    }
    reaction
}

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
    session.shown_range().map(time_range)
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
            events: vec![fixed_range_event(range)],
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
        Some(&fixed_range_event(range)),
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
}

#[test]
fn home_shows_every_row_again() {
    let (mut session, _, _) = candles_and_sma();
    session.draw();
    session.input(&wheel(1.0, 184.0));
    session.input(&pointer(PointerAction::Moved, bar_x(10.0), 150.0));
    let home = Input::Key(KeyEvent {
        key: Key::Named(NamedKey::Home),
        unmodified: Key::Named(NamedKey::Home),
        state: KeyState::Pressed,
        modifiers: Modifiers::default(),
    });
    let reaction = session.input(&home);
    assert!(reaction.redraw, "Home redraws");
    assert_eq!(
        reaction.events.first(),
        Some(&Event::Range(None)),
        "Home reports a range of every row"
    );
    assert!(
        matches!(reaction.events.get(1), Some(Event::Crosshair(Some(_)))),
        "the row under the pointer changes as the view widens: {:?}",
        reaction.events
    );
    assert_eq!(reaction.events.len(), 2, "{:?}", reaction.events);
    assert_eq!(shown(&session), None, "the view follows every row");
    let again = session.input(&home);
    assert_eq!(again, Reaction::default(), "Home again changes nothing");
}

#[test]
fn arrow_plus_and_minus_keys_move_the_view_and_emit_events() {
    let (mut session, feed, _) = candles_and_sma();
    session.draw();
    let press = |key: Key, unmodified: Key, modifiers: Modifiers| {
        Input::Key(KeyEvent {
            key,
            unmodified,
            state: KeyState::Pressed,
            modifiers,
        })
    };
    let range = |from: f64, to: f64| {
        fixed_range_event(TimeRange {
            from: from * MINUTE,
            to: to * MINUTE,
        })
    };
    let moved = |events: Vec<Event>| Reaction {
        redraw: true,
        events,
    };
    let left = press(
        Key::Named(NamedKey::ArrowLeft),
        Key::Named(NamedKey::ArrowLeft),
        Modifiers::NONE,
    );
    let right = press(
        Key::Named(NamedKey::ArrowRight),
        Key::Named(NamedKey::ArrowRight),
        Modifiers::NONE,
    );
    let plus = press(
        Key::Character("+".into()),
        Key::Character("=".into()),
        Modifiers::SHIFT,
    );
    let minus = press(
        Key::Character("-".into()),
        Key::Character("-".into()),
        Modifiers::NONE,
    );
    let ctrl_minus = press(
        Key::Character("-".into()),
        Key::Character("-".into()),
        Modifiers::CONTROL,
    );
    let cases = [
        (
            left,
            moved(vec![range(-2.9, 26.1), Event::Older { feed, before: 0.0 }]),
            "Left pans earlier and asks for older rows",
        ),
        (right, moved(vec![range(0.0, 29.0)]), "Right pans back"),
        (plus, moved(vec![range(2.9, 26.1)]), "Shift++ zooms in"),
        (minus, moved(vec![range(0.0, 29.0)]), "- zooms back out"),
        (ctrl_minus, Reaction::default(), "Ctrl+- is ignored"),
    ];
    for (input, expected, case) in cases {
        // Some of these views follow the newest row, which another test checks.
        assert_eq!(times_only(session.input(&input)), expected, "{case}");
    }
}

#[test]
fn a_range_set_by_the_page_returns_its_events() {
    let (mut session, feed, _) = candles_and_sma();
    let range = TimeRange {
        from: -10.0 * MINUTE,
        to: 20.0 * MINUTE,
    };
    assert_eq!(
        session.set_range(Some(range)),
        Ok(vec![
            fixed_range_event(range),
            Event::Older { feed, before: 0.0 }
        ]),
        "the range, and older since it starts before the first row"
    );
    assert_eq!(shown(&session), Some(range), "the chart shows it");
    assert_eq!(
        session.set_range(Some(range)),
        Ok(Vec::new()),
        "the same range again"
    );
    assert_eq!(
        session.set_range(None),
        Ok(vec![Event::Range(None)]),
        "every row"
    );
    for (from, to, case) in [
        (2.0, 1.0, "an end before the start"),
        (1.0, 1.0, "an end at the start"),
        (f64::NAN, 1.0, "a start that isn't a time"),
        (1.0, f64::INFINITY, "an end that isn't a time"),
    ] {
        let refused = session.set_range(Some(TimeRange { from, to }));
        assert!(
            matches!(refused, Err(WebError::BadRange { .. })),
            "{case}: {refused:?}"
        );
    }
    assert_eq!(shown(&session), None, "a refused range leaves the view");
}

#[test]
fn rows_that_leave_the_view_before_the_first_row_ask_for_older_ones() {
    let (mut session, feed, _) = candles_and_sma();
    let range = TimeRange {
        from: -10.0 * MINUTE,
        to: 20.0 * MINUTE,
    };
    session.set_range(Some(range)).unwrap();
    let appended = with_rows(&bars(30, 1), |rows| session.append(feed, rows, 3.0)).unwrap();
    assert_eq!(
        appended,
        [],
        "an append keeps the first row, which was asked for"
    );
    let replaced = with_rows(&bars(-5, 40), |rows| session.set_data(feed, rows, 4.0)).unwrap();
    assert_eq!(
        replaced,
        [Event::Older {
            feed,
            before: -5.0 * MINUTE
        }],
        "setData brings a new first row, still inside the view"
    );
    let (second, events) = with_rows(&bars(0, 3), |rows| {
        session.add_feed(super::FeedSchema::Bars, rows, 5.0)
    })
    .unwrap();
    assert_eq!(
        events,
        [Event::Older {
            feed: second,
            before: 0.0
        }],
        "a new feed whose first row is inside the view"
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
    // The view still starts before the rows the prepend brings, so it asks for more at once.
    let prepended = with_rows(&bars(-5, 5), |rows| session.prepend(feed, rows, 9.0)).unwrap();
    assert_eq!(prepended, older(-5.0 * MINUTE), "past the new first row");
    assert_eq!(
        drag(&mut session, 100.0, 300.0),
        [],
        "asked once for it too"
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
fn only_a_move_past_the_slop_or_leaving_stops_a_click() {
    let (mut session, _, _) = candles_and_sma();
    session.draw();
    let (x, y) = click_point();
    let cases = [
        (
            pointer(PointerAction::Moved, x, y),
            1,
            "a move to the same point",
        ),
        (
            pointer(PointerAction::Moved, x + 4.0, y),
            1,
            "a move of 4 pixels, the slop",
        ),
        (
            pointer(PointerAction::Moved, x + 3.0, y + 3.0),
            0,
            "a move of 4.2 pixels on a slant",
        ),
        (
            pointer(PointerAction::Moved, x, f32::NAN),
            0,
            "a move to no point",
        ),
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
    let line = Settings::new().with("column", "value");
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

/// `finger` doing `phase` at (`x`, `y`).
fn touch(phase: TouchPhase, finger: u64, x: f32, y: f32) -> Input {
    Input::Touch(TouchEvent {
        phase,
        finger,
        point: Point::new(x, y),
    })
}

/// The clicks `touches` make, in order.
fn taps(session: &mut Session, touches: &[Input]) -> Vec<Event> {
    touches
        .iter()
        .flat_map(|input| session.input(input).events)
        .filter(|event| matches!(event, Event::Click(_)))
        .collect()
}

#[test]
#[expect(clippy::float_cmp, reason = "the minutes are exact")]
fn a_lone_finger_lifted_in_place_is_a_click() {
    let (mut session, _, _) = candles_and_sma();
    session.draw();
    let (x, y) = click_point();
    let tap = [
        touch(TouchPhase::Started, 1, x, y),
        touch(TouchPhase::Moved, 1, x + 2.0, y),
        touch(TouchPhase::Ended, 1, x + 2.0, y),
    ];
    let clicks = taps(&mut session, &tap);
    let [Event::Click(found)] = clicks.as_slice() else {
        panic!("{clicks:?}");
    };
    assert_eq!(found.time, 10.0 * MINUTE, "where the finger touched");
    let cases = [
        (
            vec![
                touch(TouchPhase::Started, 1, x, y),
                touch(TouchPhase::Moved, 1, x + 5.0, y),
                touch(TouchPhase::Ended, 1, x + 5.0, y),
            ],
            "a finger that pans",
        ),
        (
            vec![
                touch(TouchPhase::Started, 1, x, y),
                touch(TouchPhase::Started, 2, x + 50.0, y),
                touch(TouchPhase::Ended, 2, x + 50.0, y),
                touch(TouchPhase::Ended, 1, x, y),
            ],
            "two fingers, a pinch",
        ),
        (
            vec![
                touch(TouchPhase::Started, 1, x, y),
                touch(TouchPhase::Started, 2, x + 50.0, y),
                touch(TouchPhase::Ended, 1, x, y),
                touch(TouchPhase::Ended, 2, x + 50.0, y),
            ],
            "two fingers, the first lifted first",
        ),
        (
            vec![
                touch(TouchPhase::Started, 1, x, y),
                touch(TouchPhase::Cancelled, 1, x, y),
                touch(TouchPhase::Ended, 1, x, y),
            ],
            "a touch the platform took away",
        ),
    ];
    for (touches, case) in cases {
        assert_eq!(taps(&mut session, &touches), [], "{case}");
    }
    assert_eq!(taps(&mut session, &tap).len(), 1, "a tap again after them");
}

#[test]
fn only_the_tapping_finger_ends_a_tap() {
    let (mut session, _, _) = candles_and_sma();
    session.draw();
    let (x, y) = click_point();
    let other_lifts = [
        touch(TouchPhase::Started, 1, x, y),
        touch(TouchPhase::Ended, 2, x, y),
    ];
    assert_eq!(
        taps(&mut session, &other_lifts),
        [],
        "another finger lifting, which never touched the chart, isn't the tap"
    );
    let first_lifts = [touch(TouchPhase::Ended, 1, x, y)];
    assert_eq!(
        taps(&mut session, &first_lifts).len(),
        1,
        "the tapping finger lifting still is"
    );
}

#[test]
fn a_finger_doesnt_end_a_button_press() {
    let (mut session, _, _) = candles_and_sma();
    session.draw();
    let (x, y) = click_point();
    let mixed = [
        pointer(PointerAction::Pressed(Button::Primary), x, y),
        touch(TouchPhase::Ended, 1, x, y),
        pointer(PointerAction::Released(Button::Primary), x, y),
    ];
    assert_eq!(taps(&mut session, &mixed).len(), 1, "the button's click");
    let finger_then_button = [
        touch(TouchPhase::Started, 1, x, y),
        pointer(PointerAction::Released(Button::Primary), x, y),
        touch(TouchPhase::Ended, 1, x, y),
    ];
    assert_eq!(
        taps(&mut session, &finger_then_button),
        [],
        "a release that no press began ends the tap"
    );
}

/// The one range event among `events`.
fn range_in(events: &[Event]) -> ShownRange {
    let ranges: Vec<ShownRange> = events
        .iter()
        .filter_map(|event| {
            if let Event::Range(range) = event {
                *range
            } else {
                None
            }
        })
        .collect();
    let [range] = ranges[..] else {
        panic!("one range: {events:?}");
    };
    range
}

#[test]
fn a_view_that_follows_its_newest_rows_says_how() {
    let (mut session, feed, _) = candles_and_sma();
    let latest = Latest::new(20.0, 2.0).unwrap();
    let events = session.follow(20.0, 2.0).unwrap();
    // The newest of the 30 rows is at 29 minutes, with two bars of room after it.
    let to = Some(31.0 * MINUTE);
    assert_eq!(shown(&session).map(|times| times.to), to);
    let range = range_in(&events);
    assert_eq!(Some(range.times), shown(&session));
    assert_eq!(range.latest, Some(latest));
    assert_eq!(session.follow(20.0, 2.0), Ok(Vec::new()), "it does already");

    let appended = with_rows(&bars(30, 1), |rows| session.append(feed, rows, 3.0)).unwrap();
    assert_eq!(appended, [], "a new row sends no event");
    let to = Some(32.0 * MINUTE);
    assert_eq!(shown(&session).map(|times| times.to), to, "but moves it");
}

#[test]
fn a_bar_width_or_room_that_doesnt_fit_is_refused() {
    let (mut session, ..) = candles_and_sma();
    for (bar_width, room, error) in [
        (0.0, 2.0, LatestError::InvalidBarWidth),
        (f64::NAN, 2.0, LatestError::InvalidBarWidth),
        (20.0, -1.0, LatestError::InvalidRoom),
    ] {
        let refused = session.follow(bar_width, room);
        assert_eq!(
            refused,
            Err(WebError::BadLatest(error)),
            "{bar_width}, {room}"
        );
    }
    assert_eq!(shown(&session), None, "the view stays on every row");
}

#[test]
fn a_draw_asks_for_the_older_rows_a_resize_reaches() {
    let (mut session, feed, _) = candles_and_sma();
    session.follow(20.0, 2.0).unwrap();
    assert_eq!(session.draw().events, [], "inside the rows");
    session.set_size(1_000.0, 300.0).unwrap();
    let older = Event::Older { feed, before: 0.0 };
    assert_eq!(session.draw().events, [older], "past the first row");
    assert_eq!(session.draw().events, [], "asked once");
}

#[test]
fn a_view_that_follows_before_it_can_tell_its_times_sends_them_with_a_draw() {
    let mut session = super::session();
    session.set_size(0.0, 0.0).unwrap();
    assert_eq!(session.follow(20.0, 2.0), Ok(Vec::new()), "no rows");
    let feed = super::add_bars(&mut session, &bars(0, 30), 1.0);
    let candles = Settings::new().with("body_fraction", 0.7);
    session
        .add_series(super::CANDLES, feed, Session::TOP_PANE, &candles)
        .unwrap();
    assert_eq!(session.draw().events, [], "no size");
    session.set_size(1_000.0, 300.0).unwrap();
    let events = session.draw().events;
    let range = range_in(&events);
    assert_eq!(Some(range.times), shown(&session));
    assert_eq!(range.times.to.to_bits(), (31.0 * MINUTE).to_bits());
    assert!(
        events.contains(&Event::Older { feed, before: 0.0 }),
        "and asks for the rows before the first: {events:?}"
    );
    assert_eq!(session.draw().events, [], "once");
}
