//! Tests of the newest rows at a fixed bar width (#851).

use achart_core::Timestamp;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

use super::{Latest, LatestError};
use crate::scale::Span;
use crate::session::{Session, Sessions};
use crate::viewport::{Viewport, YRange};

const HOUR: i64 = 60 * 60 * 1_000_000_000;

/// `count` rows `step` apart, the first at 0.
fn rows(count: i64, step: i64) -> Vec<Timestamp> {
    (0..count).map(|row| Timestamp(row * step)).collect()
}

fn latest(bar_width: f64, room: f64) -> Latest {
    Latest::new(bar_width, room).unwrap()
}

/// The range `latest` shows, in nanoseconds.
fn shown(latest: Latest, times: &[Timestamp], width: f64) -> Option<(i64, i64)> {
    let view = latest.viewport(times, width, None)?;
    Some((view.start().0, view.end().0))
}

fn viewport(start: i64, end: i64) -> Viewport {
    Viewport::new(Timestamp(start), Timestamp(end)).unwrap()
}

#[test]
fn a_latest_range_needs_a_width_and_room() {
    assert_eq!(latest(7.5, 0.0).room(), 0.0, "no room is fine");
    assert_eq!(latest(7.5, 4.0).bar_width(), 7.5);
    for width in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let error = Latest::new(width, 0.0);
        assert_eq!(error, Err(LatestError::InvalidBarWidth), "{width}");
    }
    for room in [-0.1, f64::NAN, f64::INFINITY] {
        let error = Latest::new(1.0, room);
        assert_eq!(error, Err(LatestError::InvalidRoom), "{room}");
    }
    assert_eq!(
        [
            LatestError::InvalidBarWidth.to_string(),
            LatestError::InvalidRoom.to_string()
        ],
        [
            "a bar width must be a finite number above zero",
            "the room must be a finite number, at least zero"
        ]
    );
}

#[test]
fn it_shows_as_many_of_the_newest_bars_as_fit() {
    // Bars 10 ns apart and 5 pixels wide, so 100 pixels are 20 bars, or 200 ns.
    let times = rows(100, 10);
    let cases = [
        (
            latest(5.0, 0.0),
            100.0,
            (790, 990),
            "the newest at the edge",
        ),
        (latest(5.0, 4.0), 100.0, (830, 1030), "4 bars of room"),
        (latest(5.0, 0.5), 100.0, (795, 995), "half a bar of room"),
        (
            latest(5.0, 4.0),
            200.0,
            (630, 1030),
            "a wider plot shows more",
        ),
        (
            latest(10.0, 4.0),
            100.0,
            (930, 1030),
            "wider bars show fewer",
        ),
        (
            latest(5.0, 30.0),
            100.0,
            (990, 1190),
            "with more room than plot, the newest is at the left edge",
        ),
    ];
    for (latest, width, expected, case) in cases {
        assert_eq!(shown(latest, &times, width), Some(expected), "{case}");
    }
    assert_eq!(
        shown(latest(5.0, 0.0), &rows(3, 10), 100.0),
        Some((-180, 20)),
        "three bars keep their width and leave the left empty"
    );
}

#[test]
fn a_new_bar_moves_the_range_by_one_bar_and_older_rows_dont() {
    let times = rows(100, 10);
    let range = latest(5.0, 4.0);
    assert_eq!(shown(range, &rows(101, 10), 100.0), Some((840, 1040)));
    let with_history: Vec<Timestamp> = (-500..100).map(|row| Timestamp(row * 10)).collect();
    assert_eq!(
        shown(range, &with_history, 100.0),
        shown(range, &times, 100.0)
    );
}

#[test]
fn without_a_step_or_a_plot_there_is_no_range() {
    let same_time = [Timestamp(5), Timestamp(5)];
    let cases: [(&[Timestamp], f64, &str); 6] = [
        (&[], 100.0, "no rows"),
        (&[Timestamp(5)], 100.0, "one row"),
        (&same_time, 100.0, "two rows at one time"),
        (&rows(9, 10), 0.0, "no width"),
        (&rows(9, 10), -5.0, "a negative width"),
        (&rows(9, 10), f64::NAN, "a width that isn't a number"),
    ];
    for (times, width, case) in cases {
        assert_eq!(shown(latest(5.0, 0.0), times, width), None, "{case}");
    }
    assert_eq!(
        Latest::showing(&viewport(0, 10), &[Timestamp(5)], 100.0, None),
        None,
        "one row has no width to keep"
    );
}

/// Rows with `gaps` between them, the first at 0.
fn spaced(gaps: impl IntoIterator<Item = i64>) -> Vec<Timestamp> {
    let mut time = 0;
    let mut times = vec![Timestamp(0)];
    for gap in gaps {
        time += gap;
        times.push(Timestamp(time));
    }
    times
}

#[test]
fn rows_without_a_regular_step_arent_followed() {
    // Trades: 60 gaps, no two alike.
    let times = spaced((1..=60).map(|trade| 1_000 + trade * trade));
    assert_eq!(shown(latest(5.0, 4.0), &times, 100.0), None);
    let newest = times.last().unwrap().0;
    assert_eq!(
        Latest::showing(&viewport(0, newest), &times, 100.0, None),
        None,
        "so a chart the user moved stays on its times"
    );
}

#[test]
fn a_bar_is_the_usual_step_of_the_recent_rows() {
    // One bar of 1 pixel on a 1-pixel plot shows exactly one step.
    let step = |times: &[Timestamp]| {
        let (start, end) = shown(latest(1.0, 0.0), times, 1.0).unwrap();
        end - start
    };
    assert_eq!(step(&spaced([30, 10, 20])), 10, "the smallest of a few");
    assert_eq!(
        step(&spaced([24; 40].into_iter().chain([23]).chain([24; 9]))),
        24,
        "one short day among 50"
    );
    let mostly_missing = (0..50).map(|row| if row % 5 == 0 { 10 } else { 30 });
    assert_eq!(
        step(&spaced(mostly_missing)),
        10,
        "one gap in five is whole"
    );
    assert_eq!(
        step(&spaced([5; 200].into_iter().chain([60; 50]))),
        60,
        "only the newest 50 gaps count"
    );
    assert_eq!(
        step(&spaced([5; 200].into_iter().chain([60; 44]))),
        5,
        "6 of the newest 50 are enough"
    );
    assert_eq!(
        step(&spaced([5; 200].into_iter().chain([60; 45]))),
        60,
        "and 5 aren't"
    );
    assert_eq!(step(&spaced([0, 0, 10, 0])), 10, "rows at one time");
    let at_one_time = [10; 9].into_iter().chain([0; 200]);
    assert_eq!(step(&spaced(at_one_time)), 10, "many rows at one time");
}

#[test]
fn a_moved_range_keeps_following_while_the_newest_row_is_in_view() {
    let times = rows(100, 10);
    let cases = [
        ((790, 990), Some((5.0, 0.0)), "the newest at the right edge"),
        ((830, 1030), Some((5.0, 4.0)), "with room"),
        ((890, 990), Some((10.0, 0.0)), "zoomed in"),
        (
            (990, 1190),
            Some((5.0, 20.0)),
            "the newest at the left edge",
        ),
        ((789, 989), None, "just out of view on the right"),
        ((991, 1191), None, "just out of view on the left"),
    ];
    for ((start, end), expected, case) in cases {
        let kept = Latest::showing(&viewport(start, end), &times, 100.0, None);
        assert_eq!(
            kept.map(|kept| (kept.bar_width(), kept.room())),
            expected,
            "{case}"
        );
        if let Some(kept) = kept {
            assert_eq!(shown(kept, &times, 100.0), Some((start, end)), "{case}");
        }
    }
}

#[test]
fn a_fixed_y_range_isnt_dropped() {
    let mut view = viewport(790, 990);
    view.y = YRange::Fixed(Span::new(1.0, 2.0));
    assert_eq!(Latest::showing(&view, &rows(100, 10), 100.0, None), None);
}

#[test]
fn closed_time_takes_no_room() {
    // Open 2 hours a day, with bars every half hour.
    let sessions = Sessions::new(
        (0..3)
            .map(|day| Session {
                open: Timestamp(day * 24 * HOUR),
                close: Timestamp((day * 24 + 2) * HOUR),
            })
            .collect(),
    )
    .unwrap();
    let times: Vec<Timestamp> = (0..3)
        .flat_map(|day| (0..4).map(move |bar| Timestamp(day * 24 * HOUR + bar * HOUR / 2)))
        .collect();
    // Six bars of 10 pixels: the newest bar at 01:30 on day 2 with one bar of room reaches the
    // close, and the five before it reach back into day 1.
    let view = latest(10.0, 1.0)
        .viewport(&times, 60.0, Some(&sessions))
        .unwrap();
    assert_eq!(
        (view.start(), view.end()),
        (Timestamp(25 * HOUR), Timestamp(50 * HOUR))
    );
    assert_eq!(
        Latest::showing(&view, &times, 60.0, Some(&sessions)),
        Some(latest(10.0, 1.0)),
        "and it reads back"
    );
}

/// Sessions of `minutes` each day for `days` days, and bars of `bar` minutes from each open.
fn trading_days(days: i64, minutes: i64, bar: i64) -> (Sessions, Vec<Timestamp>) {
    const MINUTE: i64 = HOUR / 60;
    let sessions = (0..days)
        .map(|day| Session {
            open: Timestamp(day * 24 * HOUR),
            close: Timestamp(day * 24 * HOUR + minutes * MINUTE),
        })
        .collect();
    let times = (0..days)
        .flat_map(|day| {
            (0..minutes)
                .step_by(usize::try_from(bar).unwrap())
                .map(move |minute| Timestamp(day * 24 * HOUR + minute * MINUTE))
        })
        .collect();
    (Sessions::new(sessions).unwrap(), times)
}

#[test]
fn a_short_last_bar_of_the_day_doesnt_change_the_scale() {
    let cases = [
        (390, 60, "hourly bars in 6.5 hours"),
        (390, 240, "4-hour bars in 6.5 hours"),
        (510, 60, "hourly bars in 8.5 hours"),
        (390, 45, "45-minute bars in 6.5 hours"),
        (390, 390, "daily bars"),
    ];
    for (minutes, bar, case) in cases {
        let (sessions, times) = trading_days(12, minutes, bar);
        // From the second row on, whichever bar of the day is the newest.
        for count in 2..=times.len() {
            let step = super::bar_step(&times[..count], Some(&sessions));
            assert_eq!(
                step,
                Some(super::to_f64(bar * HOUR / 60)),
                "{case}, {count} rows"
            );
        }
    }
}

#[test]
fn rows_in_closed_time_dont_hide_the_step() {
    let (sessions, mut times) = trading_days(3, 390, 5);
    let close = times.last().unwrap().0;
    times.extend((1..=200).map(|row| Timestamp(close + row * HOUR / 12)));
    // A session after them, so the time they are in is closed.
    let sessions = Sessions::new(
        sessions
            .iter()
            .chain([Session {
                open: Timestamp(72 * HOUR),
                close: Timestamp(78 * HOUR),
            }])
            .collect(),
    )
    .unwrap();
    assert_eq!(
        super::bar_step(&times, Some(&sessions)),
        Some(super::to_f64(HOUR / 12))
    );
}

#[test]
fn a_newest_bar_at_the_open_is_in_the_range() {
    let (sessions, times) = trading_days(3, 390, 30);
    // Up to the first bar of the third day.
    let times = &times[..27];
    let view = latest(5.0, 0.0)
        .viewport(times, 100.0, Some(&sessions))
        .unwrap();
    assert_eq!(view.end(), Timestamp(48 * HOUR));
    assert_eq!(
        view.visible_rows(times),
        6..27,
        "20 bars back and the newest"
    );
    assert_eq!(
        Latest::showing(&view, times, 100.0, Some(&sessions)),
        Some(latest(5.0, 0.0)),
        "and it reads back"
    );
}

#[test]
fn a_range_stays_inside_the_times_there_are() {
    let end = i64::MAX;
    let times = [Timestamp(end - 10), Timestamp(end)];
    assert_eq!(
        shown(latest(1.0, 5.0), &times, 100.0),
        Some((end - 1_000, end)),
        "no room past the latest time"
    );
    assert_eq!(
        shown(latest(1e-300, 0.0), &rows(3, 10), 100.0),
        Some((20 - i64::MAX, 20)),
        "bars too thin to count"
    );
    assert_eq!(
        shown(latest(1e300, 0.0), &rows(3, 10), 100.0),
        Some((19, 20)),
        "a bar wider than any plot still shows 1 ns"
    );
}
