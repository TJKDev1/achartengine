use super::{ChartPoint, Frame, XScale, YScale};
use crate::{
    LinearScale, Locale, LogScale, NumberFormat, Session, SessionScale, Sessions, Span, TimeScale,
};
use achart_core::Timestamp;
use achart_draw::Point;
use alloc::vec;
use alloc::vec::Vec;

const HOUR: i64 = 3_600_000_000_000;

/// A 1000-pixel square plot over times 0 to 1000 ns and values 0 to 1000, with values growing
/// upward, so time `t` is at x `t` and value `v` at y `1000 - v`.
fn frame() -> Frame {
    Frame {
        x: XScale::Time(
            TimeScale::new(Timestamp(0), Timestamp(1000), Span::new(0.0, 1000.0)).unwrap(),
        ),
        y: YScale::Linear(
            LinearScale::new(Span::new(0.0, 1000.0), Span::new(1000.0, 0.0)).unwrap(),
        ),
    }
}

/// The chart point at time `time` and value `value`.
fn at(time: i64, value: f64) -> ChartPoint {
    ChartPoint {
        time: Timestamp(time),
        value,
    }
}

/// Open from 0 to 1 hour and from 10 to 11 hours, over 200 pixels from 0 to 11 hours, so each
/// open hour is 100 pixels and the nine hours between them take none.
fn session_x() -> XScale {
    let sessions = Sessions::new(vec![
        Session {
            open: Timestamp(0),
            close: Timestamp(HOUR),
        },
        Session {
            open: Timestamp(10 * HOUR),
            close: Timestamp(11 * HOUR),
        },
    ])
    .unwrap();
    XScale::Session(
        SessionScale::new(
            sessions,
            Timestamp(0),
            Timestamp(11 * HOUR),
            Span::new(0.0, 200.0),
        )
        .unwrap(),
    )
}

#[test]
fn a_frame_maps_chart_points_to_pixels_and_back() {
    let frame = frame();
    assert_eq!(
        frame.pixel_of(at(250, 100.0)),
        Point::new(250.0, 900.0),
        "to pixels"
    );
    assert_eq!(
        frame.point_at(Point::new(250.0, 900.0)),
        at(250, 100.0),
        "from pixels"
    );
}

#[test]
fn a_frame_moves_points_by_pixels() {
    let frame = frame();
    let moved = frame.moved(
        at(250, 100.0),
        Point::new(10.0, 10.0),
        Point::new(30.0, 5.0),
    );
    assert_eq!(moved, at(270, 105.0), "20 px right and 5 px up");
}

#[test]
fn a_log_frame_moves_by_pixels_too() {
    // Values 1 to 1000 over 300 pixels: 100 pixels per factor of ten.
    let frame = Frame {
        y: YScale::Log(LogScale::new(Span::new(1.0, 1000.0), Span::new(300.0, 0.0)).unwrap()),
        ..frame()
    };
    assert_eq!(
        frame.pixel_of(at(0, 10.0)),
        Point::new(0.0, 200.0),
        "10 is a third of the way up"
    );
    let moved = frame.moved(at(0, 10.0), Point::new(0.0, 0.0), Point::new(0.0, -100.0));
    assert!(
        (moved.value - 100.0).abs() < 1e-9,
        "100 px up is ten times the value, got {}",
        moved.value
    );
    let back = frame.point_at(Point::new(0.0, 100.0)).value;
    assert!((back - 100.0).abs() < 1e-9, "the inverse, got {back}");
}

#[test]
fn a_session_frame_leaves_out_closed_time() {
    let frame = Frame {
        x: session_x(),
        ..frame()
    };
    assert_eq!(
        frame.pixel_of(at(10 * HOUR, 0.0)),
        Point::new(100.0, 1000.0),
        "the second open follows the first close"
    );
    assert_eq!(
        frame.point_at(Point::new(150.0, 1000.0)),
        at(10 * HOUR + HOUR / 2, 0.0),
        "half an hour into the second session"
    );
    let moved = frame.moved(
        at(HOUR / 2, 0.0),
        Point::new(0.0, 0.0),
        Point::new(100.0, 0.0),
    );
    assert_eq!(
        moved,
        at(10 * HOUR + HOUR / 2, 0.0),
        "an hour of open time to the right skips the gap"
    );
}

#[test]
fn x_scales_answer_as_their_scales() {
    let time = TimeScale::new(Timestamp(10), Timestamp(20), Span::new(5.0, 105.0)).unwrap();
    let x = XScale::from(time);
    assert_eq!(x, XScale::Time(time), "from a time scale");
    assert_eq!(
        (x.start(), x.end(), x.pixels()),
        (Timestamp(10), Timestamp(20), Span::new(5.0, 105.0)),
        "a time scale's domain and pixels"
    );
    assert_eq!(x.pixel_of(Timestamp(15)), 55.0, "a time scale's pixel");
    assert_eq!(x.time_at(55.0), Timestamp(15), "a time scale's time");

    let x = session_x();
    let XScale::Session(scale) = &x else {
        panic!("a session-time scale, got {x:?}");
    };
    assert_eq!(XScale::from(scale.clone()), x, "from a session-time scale");
    assert_eq!(
        (x.start(), x.end(), x.pixels()),
        (Timestamp(0), Timestamp(11 * HOUR), Span::new(0.0, 200.0)),
        "a session-time scale's domain and pixels"
    );
    assert_eq!(x.pixel_of(Timestamp(5 * HOUR)), 100.0, "a gap's pixel");
    assert_eq!(x.time_at(100.0), Timestamp(10 * HOUR), "the next open");
}

#[test]
fn y_scales_answer_as_their_scales() {
    let linear = LinearScale::new(Span::new(0.0, 10.0), Span::new(100.0, 0.0)).unwrap();
    let log = LogScale::new(Span::new(1.0, 100.0), Span::new(100.0, 0.0)).unwrap();
    assert_eq!(YScale::from(linear), YScale::Linear(linear), "from linear");
    assert_eq!(YScale::from(log), YScale::Log(log), "from log");
    assert_eq!(YScale::from(linear).pixel_of(2.5), 75.0, "linear pixel");
    assert_eq!(YScale::from(linear).value_at(75.0), 2.5, "linear value");
    assert_eq!(
        YScale::from(log).pixel_of(10.0),
        log.pixel_of(10.0),
        "log pixel"
    );
    assert_eq!(
        YScale::from(log).value_at(50.0),
        log.value_at(50.0),
        "log value"
    );
    assert_eq!(
        (YScale::from(linear).domain(), YScale::from(log).domain()),
        (Span::new(0.0, 10.0), Span::new(1.0, 100.0)),
        "the domains"
    );
    assert_eq!(
        (YScale::from(linear).pixels(), YScale::from(log).pixels()),
        (Span::new(100.0, 0.0), Span::new(100.0, 0.0)),
        "the pixels"
    );
}

#[test]
fn y_scales_tick_as_their_scales() {
    let values = |scale: YScale| -> Vec<f64> {
        let ticks = scale.ticks(5, &Locale::default(), &NumberFormat::default());
        ticks.iter().map(|tick| tick.value).collect()
    };
    let linear = LinearScale::new(Span::new(0.0, 100.0), Span::new(100.0, 0.0)).unwrap();
    let log = LogScale::new(Span::new(1.0, 100.0), Span::new(100.0, 0.0)).unwrap();
    assert_eq!(
        values(linear.into()),
        [0.0, 20.0, 40.0, 60.0, 80.0, 100.0],
        "linear"
    );
    assert_eq!(values(log.into()), [1.0, 10.0, 100.0], "log");
}

#[test]
fn a_y_scale_gives_its_scales_tick_decimals() {
    let pixels = Span::new(100.0, 0.0);
    let format = NumberFormat::default();
    let cases = [
        // Linear ticks 0.2 apart, and log ticks 0.05 apart inside one power of ten.
        (
            YScale::Linear(LinearScale::new(Span::new(100.0, 101.0), pixels).unwrap()),
            1,
        ),
        (
            YScale::Log(LogScale::new(Span::new(0.1, 0.3), pixels).unwrap()),
            2,
        ),
    ];
    for (scale, decimals) in cases {
        assert_eq!(scale.tick_decimals(5, &format), decimals, "{scale:?}");
    }
}
