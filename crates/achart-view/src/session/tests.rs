use super::{Session, SessionError, Sessions, to_timestamp};
use achart_core::Timestamp;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

const HOUR: i64 = 3_600_000_000_000;
const MINUTE: i64 = HOUR / 60;

/// A session from `open` to `close` hours after the epoch.
fn session(open: i64, close: i64) -> Session {
    Session {
        open: Timestamp(open * HOUR),
        close: Timestamp(close * HOUR),
    }
}

/// Open 1 to 2 hours, 5 to 6, 6 to 8 (straight after) and 10 to 11.
fn hours() -> Sessions {
    Sessions::new(vec![
        session(1, 2),
        session(5, 6),
        session(6, 8),
        session(10, 11),
    ])
    .unwrap()
}

#[test]
fn sessions_must_have_length_and_order() {
    let cases = [
        (vec![], Ok(())),
        (vec![session(1, 2), session(2, 3)], Ok(())),
        (vec![session(1, 1)], Err(SessionError::EmptySession)),
        (vec![session(2, 1)], Err(SessionError::EmptySession)),
        (
            vec![session(1, 3), session(2, 4)],
            Err(SessionError::SessionsOutOfOrder),
        ),
        (
            vec![session(3, 4), session(1, 2)],
            Err(SessionError::SessionsOutOfOrder),
        ),
    ];
    for (sessions, expected) in cases {
        let case = alloc::format!("{sessions:?}");
        assert_eq!(Sessions::new(sessions).map(|_| ()), expected, "{case}");
    }
}

#[test]
fn iter_gives_the_sessions_in_order() {
    let listed: Vec<Session> = hours().iter().collect();
    assert_eq!(
        listed,
        [session(1, 2), session(5, 6), session(6, 8), session(10, 11)],
        "the sessions as given"
    );
}

#[test]
fn closed_time_doesnt_count() {
    // (time, session time, case), in minutes.
    let cases = [
        (-60, -60, "before the first session time counts"),
        (60, 60, "the first open"),
        (90, 90, "inside the first session"),
        (120, 120, "the first close"),
        (180, 120, "a gap stands still"),
        (300, 120, "the next open shares the gap's session time"),
        (330, 150, "inside the second session"),
        (360, 180, "where two sessions meet"),
        (420, 240, "inside the third session"),
        (540, 300, "the second gap"),
        (630, 330, "inside the last session"),
        (720, 420, "after the last session time counts"),
    ];
    let sessions = hours();
    for (time, expected, case) in cases {
        assert_eq!(
            sessions.session_time(Timestamp(time * MINUTE)),
            expected * MINUTE,
            "{case}"
        );
    }
}

#[test]
fn session_times_map_back_to_open_times() {
    // (session time, time, case), in minutes.
    let cases = [
        (-60, -60, "before the first session"),
        (90, 90, "inside the first session"),
        (120, 300, "a gap's session time gives the next open"),
        (150, 330, "inside the second session"),
        (180, 360, "where two sessions meet"),
        (330, 630, "inside the last session"),
        (420, 720, "after the last session"),
    ];
    let sessions = hours();
    for (session_time, expected, case) in cases {
        assert_eq!(
            sessions.time_at(session_time * MINUTE),
            Timestamp(expected * MINUTE),
            "{case}"
        );
    }
}

#[test]
fn the_ends_of_time_fit() {
    let sessions = hours();
    let closed = 5 * HOUR;
    assert_eq!(
        sessions.session_time(Timestamp(i64::MAX)),
        i64::MAX - closed,
        "the latest time, less the closed time"
    );
    assert_eq!(
        sessions.session_time(Timestamp(i64::MIN)),
        i64::MIN,
        "the earliest time"
    );
    assert_eq!(
        sessions.time_at(i64::MAX),
        Timestamp(i64::MAX),
        "past the latest time saturates"
    );
    assert_eq!(
        sessions.time_at(i64::MAX - closed),
        Timestamp(i64::MAX),
        "the latest session time"
    );
    let from_the_start = Sessions::new(vec![Session {
        open: Timestamp(i64::MIN),
        close: Timestamp(i64::MIN + 10),
    }])
    .unwrap();
    assert_eq!(
        from_the_start.session_time(Timestamp(i64::MIN + 5)),
        i64::MIN + 5,
        "a session that opens at the earliest time"
    );
}

#[test]
fn session_times_far_past_sessions_before_1970_saturate() {
    // Open from 10 to 9 hours before the epoch and from 5 to 4 hours before: the first
    // session's session time is below zero, so subtracting it from a huge one overflows.
    let before_1970 = Sessions::new(vec![session(-10, -9), session(-5, -4)]).unwrap();
    assert_eq!(
        to_timestamp(before_1970.time_at_nanos(i128::MAX)),
        Timestamp(i64::MAX),
        "the latest session time"
    );
    assert_eq!(
        to_timestamp(before_1970.end_at_nanos(i128::MAX)),
        Timestamp(i64::MAX),
        "the latest session time, as an end"
    );
    assert_eq!(
        before_1970.time_at(-9 * HOUR),
        Timestamp(-5 * HOUR),
        "the gap's session time gives the next open"
    );
    assert_eq!(
        before_1970.session_time(Timestamp(-HOUR)),
        -HOUR - 4 * HOUR,
        "after them, less the closed time"
    );
}

#[test]
fn an_end_on_a_gap_stays_at_the_close() {
    // (session time, time, case), in minutes.
    let cases = [
        (-60, -60, "before the first session"),
        (60, 60, "the first open"),
        (90, 90, "inside the first session"),
        (120, 120, "a gap's session time gives the close before it"),
        (150, 330, "inside the second session"),
        (180, 360, "where two sessions meet"),
        (420, 720, "after the last session"),
    ];
    let sessions = hours();
    for (session_time, expected, case) in cases {
        assert_eq!(
            sessions.end_at_nanos(i128::from(session_time * MINUTE)),
            i128::from(expected * MINUTE),
            "{case}"
        );
    }
}

#[test]
fn no_sessions_hide_nothing() {
    let none = Sessions::new(vec![]).unwrap();
    assert_eq!(none.session_time(Timestamp(7)), 7, "forward");
    assert_eq!(none.time_at(7), Timestamp(7), "back");
}

#[test]
fn the_first_session_closing_after_a_time() {
    let sessions = hours();
    // (time in hours, position, case)
    let cases = [
        (0, 0, "before them all"),
        (2, 1, "a close is closed"),
        (3, 1, "in a gap"),
        (6, 2, "where two meet"),
        (11, 4, "after them all"),
    ];
    for (time, expected, case) in cases {
        assert_eq!(
            sessions.first_closing_after(Timestamp(time * HOUR)),
            expected,
            "{case}"
        );
    }
}

#[test]
fn errors_explain_themselves() {
    let cases = [
        (
            SessionError::EmptySession,
            "a session must close after it opens",
        ),
        (
            SessionError::SessionsOutOfOrder,
            "each session must open at or after the one before closes",
        ),
        (
            SessionError::OriginAfterOpen,
            "the origin must not be after the first session's open",
        ),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message, "message for {error:?}");
    }
}

#[test]
fn the_origin_starts_the_session_time() {
    assert_eq!(hours().origin(), Some(HOUR), "the first open by default");
    assert_eq!(Sessions::new(vec![]).unwrap().origin(), None, "no sessions");
    let later = Sessions::with_origin(vec![session(5, 6), session(10, 11)], 2 * HOUR).unwrap();
    assert_eq!(later.origin(), Some(2 * HOUR), "as given");
    // (time, session time, case), in minutes.
    let cases = [
        (300, 120, "the first open is at the origin"),
        (330, 150, "inside the first session"),
        (600, 180, "the next open"),
        (
            240,
            60,
            "before the first open time counts back from the origin",
        ),
        (720, 300, "after the last session"),
    ];
    for (time, expected, case) in cases {
        assert_eq!(
            later.session_time(Timestamp(time * MINUTE)),
            expected * MINUTE,
            "{case}"
        );
        assert_eq!(
            later.time_at(expected * MINUTE),
            Timestamp(time * MINUTE),
            "back: {case}"
        );
    }
    assert_eq!(
        later.end_at_nanos(i128::from(60 * MINUTE)),
        i128::from(240 * MINUTE),
        "an end before the first open"
    );
}

#[test]
fn an_origin_after_the_first_open_is_refused() {
    let cases = [
        (5 * HOUR, Ok(())),
        (5 * HOUR + 1, Err(SessionError::OriginAfterOpen)),
        (i64::MIN, Ok(())),
    ];
    for (origin, expected) in cases {
        assert_eq!(
            Sessions::with_origin(vec![session(5, 6)], origin).map(|_| ()),
            expected,
            "origin {origin}"
        );
    }
    assert!(
        Sessions::with_origin(vec![], i64::MAX).is_ok(),
        "no sessions have no open to be after"
    );
    assert_eq!(
        Sessions::with_origin(vec![session(2, 1)], 0),
        Err(SessionError::EmptySession),
        "the sessions are checked too"
    );
}

#[test]
fn sessions_between_two_times_map_them_as_the_whole_list() {
    let all = hours();
    // (from, to, sessions kept, case), in hours.
    let cases: [(i64, i64, &[Session], &str); 7] = [
        (
            0,
            12,
            &[session(1, 2), session(5, 6), session(6, 8), session(10, 11)],
            "all",
        ),
        (
            3,
            4,
            &[session(1, 2), session(5, 6)],
            "a gap: the session before and after",
        ),
        (
            5,
            5,
            &[session(5, 6), session(6, 8)],
            "an open: from it to the next",
        ),
        (7, 9, &[session(6, 8), session(10, 11)], "into a gap"),
        (11, 12, &[session(10, 11)], "after the last"),
        (-2, 0, &[session(1, 2)], "before the first"),
        (
            9,
            3,
            &[session(1, 2), session(5, 6), session(6, 8), session(10, 11)],
            "reversed",
        ),
    ];
    for (from, to, kept, case) in cases {
        let between = all.between(Timestamp(from * HOUR), Timestamp(to * HOUR));
        let listed: Vec<Session> = between.iter().collect();
        assert_eq!(listed, kept, "{case}");
        let first = kept.first().map(|session| session.open);
        assert_eq!(
            between.origin(),
            first.map(|open| all.session_time(open)),
            "origin: {case}"
        );
        assert_maps_as(&between, &all, from.min(to) * 60..=from.max(to) * 60, case);
    }
}

#[test]
fn no_sessions_cut_to_no_sessions() {
    let none = Sessions::new(vec![]).unwrap();
    assert_eq!(none.between(Timestamp(0), Timestamp(9)), none);
}

/// Asserts that `part` maps every tenth minute of `minutes` to and from session time as `all`
/// does.
fn assert_maps_as(
    part: &Sessions,
    all: &Sessions,
    minutes: core::ops::RangeInclusive<i64>,
    case: &str,
) {
    for minute in minutes.step_by(10) {
        let time = Timestamp(minute * MINUTE);
        let session_time = all.session_time(time);
        assert_eq!(
            part.session_time(time),
            session_time,
            "minute {minute}: {case}"
        );
        assert_eq!(
            part.time_at(session_time),
            all.time_at(session_time),
            "back from minute {minute}: {case}"
        );
    }
}

#[test]
fn a_time_is_in_the_last_session_that_opened_by_it() {
    let sessions = Sessions::new(vec![session(10, 20), session(30, 40), session(50, 60)]).unwrap();
    for (time, expected, case) in [
        (9, None, "before the first open"),
        (10, Some((session(10, 20), None)), "at the first open"),
        (
            25,
            Some((session(10, 20), None)),
            "in the gap after the first",
        ),
        (
            30,
            Some((session(30, 40), Some(session(10, 20)))),
            "at the second open",
        ),
        (
            70,
            Some((session(50, 60), Some(session(30, 40)))),
            "after the last close",
        ),
    ] {
        assert_eq!(
            sessions.opened_by(Timestamp(time * HOUR)),
            expected,
            "{case}"
        );
    }
    assert_eq!(sessions.last(), Some(session(50, 60)));
    assert_eq!(Sessions::new(Vec::new()).unwrap().last(), None);
}
