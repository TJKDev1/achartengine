//! Tests of the frame and the errors, and the frame the other tests use.

use super::{ChartPoint, Frame, Part, ToolError, YScale};
use achart_core::Timestamp;
use achart_draw::Point;
use achart_view::{LinearScale, LogScale, Span, TimeScale};
use alloc::string::{String, ToString};

/// A 1000-pixel square plot over times 0 to 1000 ns and values 0 to 1000, with values growing
/// upward, so time `t` is at x `t` and value `v` at y `1000 - v`.
pub(crate) fn frame() -> Frame {
    Frame {
        time: TimeScale::new(Timestamp(0), Timestamp(1000), Span::new(0.0, 1000.0)).unwrap(),
        value: YScale::Linear(
            LinearScale::new(Span::new(0.0, 1000.0), Span::new(1000.0, 0.0)).unwrap(),
        ),
    }
}

/// The chart point at time `time` and value `value`.
pub(crate) fn at(time: i64, value: f64) -> ChartPoint {
    ChartPoint {
        time: Timestamp(time),
        value,
    }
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
        time: frame().time,
        value: YScale::Log(LogScale::new(Span::new(1.0, 1000.0), Span::new(300.0, 0.0)).unwrap()),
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
fn errors_explain_themselves() {
    let cases = [
        (
            ToolError::Malformed {
                expected: "an f64 value",
                at: 3,
            },
            "expected an f64 value at byte 3 of the drawing's state",
        ),
        (ToolError::NoSuchPart(Part::Body), "the drawing has no body"),
        (
            ToolError::NoSuchPart(Part::Handle(2)),
            "the drawing has no handle 2",
        ),
        (
            ToolError::UnknownTool(String::from("fibonacci")),
            "there is no fibonacci tool",
        ),
        (
            ToolError::Plugin(String::from("plugin ran out of fuel")),
            "the tool plugin failed: plugin ran out of fuel",
        ),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message, "message for {error:?}");
    }
}
