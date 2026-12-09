//! Tests of the trendline: its saved state, its parts and how it draws.

use super::{Trendline, TrendlineState};
use crate::tests::{at, frame};
use crate::{Created, Drag, Look, Part, PartShape, Tool, ToolError};
use achart_draw::{Command, Point, Rect};
use achart_view::Shape;
use alloc::vec;

/// A line from time 100, value 200 to time 300, value 400.
fn rising() -> TrendlineState {
    TrendlineState {
        start: at(100, 200.0),
        end: at(300, 400.0),
    }
}

#[test]
fn the_state_is_a_messagepack_array_of_four_items() {
    let state = TrendlineState {
        start: at(1, 0.5),
        end: at(-2, 2.0),
    };
    let mut expected = vec![0x94, 0x01, 0xcb];
    expected.extend(0.5_f64.to_be_bytes());
    expected.extend([0xfe, 0xcb]);
    expected.extend(2.0_f64.to_be_bytes());
    assert_eq!(state.encode(), expected, "the bytes a workspace saves");
    assert_eq!(
        TrendlineState::decode(&expected),
        Ok(state),
        "and they read back"
    );
}

#[test]
fn a_saved_state_reads_back_exactly() {
    let state = TrendlineState {
        start: at(1_700_000_000_000_000_123, 101.25),
        end: at(i64::MIN, f64::MAX),
    };
    assert_eq!(
        TrendlineState::decode(&state.encode()),
        Ok(state),
        "times to the nanosecond and values to the bit"
    );
}

#[test]
fn a_later_version_with_more_fields_still_reads() {
    let mut bytes = rising().encode();
    // A fifth item: an array header of 5 in place of 4, and a `true` at the end.
    *bytes.first_mut().unwrap() = 0x95;
    bytes.push(0xc3);
    assert_eq!(
        TrendlineState::decode(&bytes),
        Ok(rising()),
        "the extra field is ignored"
    );
}

#[test]
fn malformed_states_are_refused_with_where() {
    let good = rising().encode();
    let cases = [
        ("empty", vec![], "an array", 0),
        ("not an array", vec![0xc3], "an array", 0),
        ("too few items", vec![0x93], "an array of four items", 0),
        (
            "a string time",
            vec![0x94, 0xa1, b'x'],
            "an integer time",
            1,
        ),
        ("an int value", vec![0x94, 0x01, 0x02], "an f64 value", 2),
        (
            "cut short",
            good.get(..good.len() - 1).unwrap().to_vec(),
            "an f64 value",
            14,
        ),
    ];
    for (case, bytes, expected, at) in cases {
        assert_eq!(
            TrendlineState::decode(&bytes),
            Err(ToolError::Malformed { expected, at }),
            "{case}"
        );
    }
}

#[test]
fn a_new_line_starts_and_ends_where_the_user_pressed() {
    let created = Trendline::default()
        .create(Point::new(100.0, 800.0), &frame())
        .unwrap();
    let point = at(100, 200.0);
    assert_eq!(
        created,
        Created {
            state: TrendlineState {
                start: point,
                end: point
            }
            .encode(),
            dragging: Part::Handle(1),
        },
        "a point, dragging the second end"
    );
}

#[test]
fn dragging_moves_one_end_or_both() {
    let tool = Trendline::default();
    let (from, to) = (Point::new(0.0, 0.0), Point::new(10.0, -20.0));
    let cases = [
        (Part::Handle(0), at(110, 220.0), at(300, 400.0)),
        (Part::Handle(1), at(100, 200.0), at(310, 420.0)),
        (Part::Body, at(110, 220.0), at(310, 420.0)),
    ];
    for (part, start, end) in cases {
        let dragged = tool
            .drag(&rising().encode(), Drag { part, from, to }, &frame())
            .unwrap();
        assert_eq!(
            TrendlineState::decode(&dragged),
            Ok(TrendlineState { start, end }),
            "{part:?}"
        );
    }
}

#[test]
fn a_line_has_two_handles_and_a_body() {
    let tool = Trendline::default();
    let (from, to) = (Point::new(0.0, 0.0), Point::new(1.0, 1.0));
    assert_eq!(
        tool.drag(
            &rising().encode(),
            Drag {
                part: Part::Handle(2),
                from,
                to,
            },
            &frame(),
        ),
        Err(ToolError::NoSuchPart(Part::Handle(2))),
        "no third handle"
    );
    assert!(
        matches!(
            tool.drag(
                &[0xc3],
                Drag {
                    part: Part::Body,
                    from,
                    to,
                },
                &frame(),
            ),
            Err(ToolError::Malformed { .. })
        ),
        "a drag needs a trendline's state"
    );
}

#[test]
fn a_line_draws_its_segment_and_its_handles_when_selected() {
    let tool = Trendline::default();
    let state = rising().encode();
    let ends = [Point::new(100.0, 800.0), Point::new(300.0, 600.0)];
    let segment = Command::Segments {
        stroke: tool.stroke,
        segments: vec![ends],
    };
    let square = |x, y| Rect {
        x,
        y,
        width: 8.0,
        height: 8.0,
    };
    let plain = tool.draw(&state, &frame(), Look::Plain).unwrap();
    assert_eq!(plain.commands, vec![segment.clone()], "the line alone");
    let selected = tool.draw(&state, &frame(), Look::Selected).unwrap();
    assert_eq!(
        selected.commands,
        vec![
            segment,
            Command::FillRects {
                color: tool.stroke.color,
                rects: vec![square(96.0, 796.0), square(296.0, 596.0)],
            },
        ],
        "the line and a square on each end"
    );
    let disc = |center| Shape::Disc {
        center,
        radius: 4.0,
    };
    let parts = vec![
        PartShape {
            part: Part::Body,
            shape: Shape::Segment(ends),
        },
        PartShape {
            part: Part::Handle(0),
            shape: disc(ends[0]),
        },
        PartShape {
            part: Part::Handle(1),
            shape: disc(ends[1]),
        },
    ];
    assert_eq!(plain.parts, parts, "the parts to hit, selected or not");
    assert_eq!(selected.parts, parts, "the same when selected");
    assert!(
        matches!(
            tool.draw(&[], &frame(), Look::Plain),
            Err(ToolError::Malformed { .. })
        ),
        "drawing needs a trendline's state"
    );
}

#[test]
fn the_tool_is_called_trendline() {
    assert_eq!(Trendline::default().kind(), "trendline", "its kind");
}
