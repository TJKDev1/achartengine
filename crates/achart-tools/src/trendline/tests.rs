//! Tests of the trendline: its saved state, its parts and how it draws.

use super::{Trendline, TrendlineState};
use crate::tests::{at, frame};
use crate::{Created, Drag, Drawn, Look, Part, PartShape, Tool, ToolError};
use achart_core::Timestamp;
use achart_draw::theme::{ColorToken, DashToken, LengthToken};
use achart_draw::{Color, Command, Paint, Point, Rect, Stroke};
use achart_view::{Frame, LogScale, Session, SessionScale, Sessions, Shape, Span, XScale, YScale};
use alloc::vec;
use alloc::vec::Vec;

/// A line from time 100, value 200 to time 300, value 400.
fn rising() -> TrendlineState {
    TrendlineState {
        start: at(100, 200.0),
        end: at(300, 400.0),
        color: None,
    }
}

#[test]
fn the_state_is_a_messagepack_array_of_four_items() {
    let state = TrendlineState {
        start: at(1, 0.5),
        end: at(-2, 2.0),
        color: None,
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
        color: None,
    };
    assert_eq!(
        TrendlineState::decode(&state.encode()),
        Ok(state),
        "times to the nanosecond and values to the bit"
    );
}

/// Red, a little see-through.
const RED: Color = Color {
    r: 0xff,
    g: 0x00,
    b: 0x00,
    a: 0xc0,
};

#[test]
fn a_colour_is_a_fifth_item_written_only_when_set() {
    let colored = TrendlineState {
        color: Some(RED),
        ..rising()
    };
    let mut expected = rising().encode();
    *expected.first_mut().unwrap() = 0x95;
    expected.extend([0xce, 0xff, 0x00, 0x00, 0xc0]);
    assert_eq!(colored.encode(), expected, "0xRRGGBBAA after the ends");
    assert_eq!(
        TrendlineState::decode(&expected),
        Ok(colored),
        "and it reads back"
    );
    assert_eq!(
        rising().encode().first(),
        Some(&0x94),
        "four items without a colour"
    );
}

/// The bytes the trendline saved before lines had colours, for a line from time 100, value 200
/// to time 300, value 400.
#[test]
fn states_saved_before_colours_still_read() {
    let mut saved = vec![0x94, 0x64, 0xcb];
    saved.extend(200.0_f64.to_be_bytes());
    saved.extend([0xcd, 0x01, 0x2c, 0xcb]);
    saved.extend(400.0_f64.to_be_bytes());
    assert_eq!(
        TrendlineState::decode(&saved),
        Ok(rising()),
        "no colour, so the theme's"
    );
    assert_eq!(
        rising().encode(),
        saved,
        "and a line without one saves the same"
    );
}

#[test]
fn a_later_version_with_more_fields_still_reads() {
    let colored = TrendlineState {
        color: Some(RED),
        ..rising()
    };
    let mut bytes = colored.encode();
    // A sixth item: an array header of 6 in place of 5, and a `true` at the end.
    *bytes.first_mut().unwrap() = 0x96;
    bytes.push(0xc3);
    assert_eq!(
        TrendlineState::decode(&bytes),
        Ok(colored),
        "the extra field is ignored"
    );

    // Without a colour, a later version writes nil in its place.
    let mut bytes = rising().encode();
    *bytes.first_mut().unwrap() = 0x96;
    bytes.extend([0xc0, 0xc3]);
    assert_eq!(
        TrendlineState::decode(&bytes),
        Ok(rising()),
        "nil is no colour"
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
            "a string colour",
            with_fifth(&[0xa1, b'r']),
            "a colour as 0xRRGGBBAA",
            23,
        ),
        (
            "a colour too big",
            with_fifth(&[0xcf, 0, 0, 0, 1, 0, 0, 0, 0]),
            "a colour as 0xRRGGBBAA",
            23,
        ),
        (
            "no colour after the header",
            with_fifth(&[]),
            "a colour as 0xRRGGBBAA",
            23,
        ),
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

/// The bytes of [`rising`] with an array header of five and `fifth` at the end.
fn with_fifth(fifth: &[u8]) -> Vec<u8> {
    let mut bytes = rising().encode();
    *bytes.first_mut().unwrap() = 0x95;
    bytes.extend(fifth);
    bytes
}

#[test]
fn a_new_line_starts_and_ends_where_the_user_pressed() {
    let created = Trendline
        .create(Point::new(100.0, 800.0), &frame())
        .unwrap();
    let point = at(100, 200.0);
    assert_eq!(
        created,
        Created {
            state: TrendlineState {
                start: point,
                end: point,
                color: None,
            }
            .encode(),
            dragging: Part::Handle(1),
        },
        "a point, dragging the second end"
    );
}

#[test]
fn dragging_moves_one_end_or_both() {
    let tool = Trendline;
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
            Ok(TrendlineState {
                start,
                end,
                color: None
            }),
            "{part:?}"
        );
    }
}

#[test]
fn a_line_has_two_handles_and_a_body() {
    let tool = Trendline;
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

/// The line of [`rising`] drawn in `color`.
fn segment(color: Paint) -> Command {
    Command::Segments {
        stroke: Stroke {
            color,
            width: LengthToken::DrawingWidth.into(),
            dash: DashToken::Drawing.into(),
        },
        segments: vec![ENDS],
    }
}

/// Where [`rising`]'s ends are on the test frame.
const ENDS: [Point; 2] = [Point::new(100.0, 800.0), Point::new(300.0, 600.0)];

#[test]
fn a_line_draws_in_the_theme_colour_and_the_selected_one_with_handles() {
    let tool = Trendline;
    let state = rising().encode();
    let square = |x, y, size| Rect {
        x,
        y,
        width: size,
        height: size,
    };
    let plain = tool.draw(&state, &frame(), Look::Plain).unwrap();
    assert_eq!(
        plain.commands,
        vec![segment(ColorToken::Drawing.into())],
        "the line alone, in the theme's drawing colour"
    );
    let selected = tool.draw(&state, &frame(), Look::Selected).unwrap();
    assert_eq!(
        selected.commands,
        vec![
            segment(ColorToken::DrawingSelected.into()),
            Command::FillRects {
                color: ColorToken::HandleOutline.into(),
                rects: vec![square(96.0, 796.0, 8.0), square(296.0, 596.0, 8.0)],
            },
            Command::FillRects {
                color: ColorToken::HandleFill.into(),
                rects: vec![square(97.0, 797.0, 6.0), square(297.0, 597.0, 6.0)],
            },
        ],
        "the line in the selected colour, and an outlined square on each end"
    );
    let disc = |center| Shape::Disc {
        center,
        radius: 4.0,
    };
    let [start, end] = ENDS;
    let parts = vec![
        PartShape {
            part: Part::Body,
            shape: Shape::Segment(ENDS),
        },
        PartShape {
            part: Part::Handle(0),
            shape: disc(start),
        },
        PartShape {
            part: Part::Handle(1),
            shape: disc(end),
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
fn a_line_with_its_own_colour_keeps_it_until_selected() {
    let state = TrendlineState {
        color: Some(RED),
        ..rising()
    }
    .encode();
    let plain = Trendline.draw(&state, &frame(), Look::Plain).unwrap();
    assert_eq!(
        plain.commands,
        vec![segment(RED.into())],
        "the user's colour, which no theme changes"
    );
    let selected = Trendline.draw(&state, &frame(), Look::Selected).unwrap();
    assert_eq!(
        selected.commands.first(),
        Some(&segment(ColorToken::DrawingSelected.into())),
        "selection shows whatever the line's colour"
    );
}

#[test]
fn a_line_with_an_end_a_log_scale_cant_place_draws_nothing() {
    let log = Frame {
        y: YScale::Log(LogScale::new(Span::new(1.0, 1000.0), Span::new(1000.0, 0.0)).unwrap()),
        ..frame()
    };
    let cases = [
        (at(100, 0.0), at(300, 400.0), "the start at zero"),
        (at(100, 200.0), at(300, -5.0), "the end below zero"),
    ];
    for (start, end, case) in cases {
        let state = TrendlineState {
            start,
            end,
            color: None,
        }
        .encode();
        for look in [Look::Plain, Look::Selected] {
            assert_eq!(
                Trendline.draw(&state, &log, look),
                Ok(Drawn::default()),
                "{case}, {look:?}"
            );
        }
    }
    let drawn = Trendline
        .draw(&rising().encode(), &log, Look::Plain)
        .unwrap();
    assert_eq!(
        (drawn.commands.len(), drawn.parts.len()),
        (1, 3),
        "both ends above zero: the line, its body and two handles"
    );
}

/// The test frame on a session-time scale: open from 0 to 200 ns and from 600 to 1400 ns, so
/// the 400 ns between them take no room and time 600 is at x 200.
fn session_frame() -> Frame {
    let sessions = Sessions::new(vec![
        Session {
            open: Timestamp(0),
            close: Timestamp(200),
        },
        Session {
            open: Timestamp(600),
            close: Timestamp(1400),
        },
    ])
    .unwrap();
    Frame {
        x: XScale::Session(
            SessionScale::new(
                sessions,
                Timestamp(0),
                Timestamp(1400),
                Span::new(0.0, 1000.0),
            )
            .unwrap(),
        ),
        ..frame()
    }
}

#[test]
fn a_line_on_a_session_time_scale_leaves_out_closed_time() {
    let frame = session_frame();
    let drawn = Trendline
        .draw(&rising().encode(), &frame, Look::Plain)
        .unwrap();
    assert_eq!(
        drawn.parts.first().map(|part| part.shape),
        Some(Shape::Segment([
            Point::new(100.0, 800.0),
            Point::new(200.0, 600.0)
        ])),
        "time 300 is in the gap, so it sits on the next open at x 200"
    );
    let dragged = Trendline
        .drag(
            &rising().encode(),
            Drag {
                part: Part::Handle(0),
                from: Point::new(100.0, 800.0),
                to: Point::new(250.0, 800.0),
            },
            &frame,
        )
        .unwrap();
    assert_eq!(
        TrendlineState::decode(&dragged).map(|line| line.start),
        Ok(at(650, 200.0)),
        "150 px of open time from time 100 skips the gap"
    );
    let created = Trendline.create(Point::new(200.0, 500.0), &frame).unwrap();
    assert_eq!(
        TrendlineState::decode(&created.state).map(|line| line.end),
        Ok(at(600, 500.0)),
        "a press on the gap's pixel lands on the next open"
    );
}

#[test]
fn the_tool_is_called_trendline() {
    assert_eq!(Trendline.kind(), "trendline", "its kind");
}
