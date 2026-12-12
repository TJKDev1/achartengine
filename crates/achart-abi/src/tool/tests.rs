use achart_core::Timestamp;
use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Color, Command, Length, Paint, Point, Rect, Stroke};
use achart_tools::{Created, Drag, Drawn, Frame, Look, Part, PartShape, YScale};
use achart_view::{LinearScale, LogScale, Shape, Span, TimeScale};
use alloc::vec;
use alloc::vec::Vec;

use crate::{
    DecodeError, MAX_CLIP_DEPTH, Request, Response, encode_create, encode_drag, encode_draw,
};

fn frame(value: YScale) -> Frame {
    Frame {
        time: TimeScale::new(Timestamp(-1_000), Timestamp(9_000), Span::new(0.0, 400.0)).unwrap(),
        value,
    }
}

fn linear() -> YScale {
    YScale::Linear(LinearScale::new(Span::new(10.0, 20.0), Span::new(300.0, 0.0)).unwrap())
}

fn log() -> YScale {
    YScale::Log(LogScale::new(Span::new(1.0, 1000.0), Span::new(300.0, 0.0)).unwrap())
}

/// A draw list with every command, paint and length.
fn every_command() -> Vec<Command> {
    let a = Point::new(1.5, -2.0);
    let b = Point::new(f32::MAX, f32::MIN_POSITIVE);
    let c = Point::new(-0.0, 7.25);
    vec![
        Command::FillRects {
            color: Paint::Color(Color {
                r: 1,
                g: 2,
                b: 3,
                a: 4,
            }),
            rects: vec![Rect {
                x: 1.0,
                y: 2.0,
                width: -3.0,
                height: 4.5,
            }],
        },
        Command::FillTriangles {
            color: ColorToken::HandleFill.into(),
            triangles: vec![[a, b, c], [c, b, a]],
        },
        Command::Segments {
            stroke: Stroke {
                color: ColorToken::Drawing.into(),
                width: LengthToken::DrawingWidth.into(),
            },
            segments: vec![[a, b]],
        },
        Command::Polyline {
            stroke: Stroke {
                color: Color::rgb(255, 0, 128).into(),
                width: Length::Pixels(1.5),
            },
            points: Vec::new(),
        },
        Command::Text {
            origin: c,
            content: "1.25 ↑".into(),
            size: LengthToken::SmallTextSize.into(),
            color: ColorToken::Text.into(),
        },
        nested_clip(a, c),
    ]
}

/// A clip holding an empty clip and a command, with odd rectangles.
fn nested_clip(a: Point, c: Point) -> Command {
    Command::Clip {
        offset: a,
        rect: Rect {
            x: -1.0,
            y: 0.5,
            width: 30.0,
            height: -4.0,
        },
        commands: vec![
            Command::Clip {
                offset: c,
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 0.0,
                    height: f32::INFINITY,
                },
                commands: Vec::new(),
            },
            Command::FillRects {
                color: ColorToken::Up.into(),
                rects: Vec::new(),
            },
        ],
    }
}

fn every_shape() -> Vec<PartShape> {
    vec![
        PartShape {
            part: Part::Body,
            shape: Shape::Segment([Point::new(0.0, 1.0), Point::new(2.0, 3.0)]),
        },
        PartShape {
            part: Part::Handle(0),
            shape: Shape::Disc {
                center: Point::new(4.0, 5.0),
                radius: 4.0,
            },
        },
        PartShape {
            part: Part::Handle(usize::MAX),
            shape: Shape::Rect(Rect {
                x: 0.0,
                y: 0.0,
                width: 8.0,
                height: -8.0,
            }),
        },
    ]
}

fn requests() -> [Request; 4] {
    let drag = Drag {
        part: Part::Handle(1),
        from: Point::new(10.0, 20.0),
        to: Point::new(-5.0, 30.5),
    };
    [
        Request::Create {
            at: Point::new(100.0, 50.0),
            frame: frame(linear()),
        },
        Request::Drag {
            state: vec![0x94, 1, 2, 3, 4],
            drag,
            frame: frame(log()),
        },
        Request::Draw {
            state: Vec::new(),
            frame: frame(linear()),
            look: Look::Plain,
        },
        Request::Draw {
            state: vec![0xc0],
            frame: frame(log()),
            look: Look::Selected,
        },
    ]
}

fn responses() -> [Response; 4] {
    [
        Response::Created(Created {
            state: vec![1, 2],
            dragging: Part::Handle(1),
        }),
        Response::Dragged(vec![0x90]),
        Response::Drawn(Drawn {
            commands: every_command(),
            parts: every_shape(),
        }),
        Response::Drawn(Drawn::default()),
    ]
}

#[test]
fn tool_requests_and_responses_round_trip() {
    for request in requests() {
        let bytes = request.encode().unwrap();
        assert_eq!(Request::decode(&bytes).unwrap(), request, "{request:?}");
    }
    for response in responses() {
        let bytes = response.encode().unwrap();
        assert_eq!(Response::decode(&bytes).unwrap(), response, "{response:?}");
    }
}

#[test]
fn the_borrowing_encoders_match_the_requests() {
    let [create, dragging, drawing, _] = requests();
    let Request::Create { at, frame } = &create else {
        panic!("the first request is a create");
    };
    assert_eq!(encode_create(*at, frame), create.encode(), "create");
    let Request::Drag {
        state,
        drag: by,
        frame,
    } = &dragging
    else {
        panic!("the second request is a drag");
    };
    assert_eq!(encode_drag(state, by, frame), dragging.encode(), "drag");
    let Request::Draw { state, frame, look } = &drawing else {
        panic!("the third request is a draw");
    };
    assert_eq!(encode_draw(state, frame, *look), drawing.encode(), "draw");
}

#[test]
fn the_create_layout_is_fixed() {
    let frame = frame(linear());
    let bytes = encode_create(Point::new(1.0, 2.0), &frame).unwrap();
    let mut expected = vec![0x93, 3];
    // The point: [1.0f32, 2.0f32].
    expected.extend_from_slice(&[0x92, 0xca, 0x3f, 0x80, 0, 0, 0xca, 0x40, 0, 0, 0]);
    // The frame: [[-1000, 9000, [0.0, 400.0]], [0, [10.0, 20.0], [300.0, 0.0]]].
    expected.extend_from_slice(&[0x92, 0x93, 0xd1, 0xfc, 0x18, 0xcd, 0x23, 0x28]);
    for value in [0.0, 400.0] {
        span_value(&mut expected, value, value == 0.0);
    }
    expected.extend_from_slice(&[0x93, 0]);
    for (value, first) in [(10.0, true), (20.0, false), (300.0, true), (0.0, false)] {
        span_value(&mut expected, value, first);
    }
    assert_eq!(bytes, expected);
}

/// Appends one `f64` of a span, after the span's array marker if it is the first.
fn span_value(bytes: &mut Vec<u8>, value: f64, first: bool) {
    if first {
        bytes.push(0x92);
    }
    bytes.push(0xcb);
    bytes.extend_from_slice(&value.to_be_bytes());
}

#[test]
fn the_drawn_layout_is_fixed() {
    let drawn = Response::Drawn(Drawn {
        commands: vec![
            Command::Segments {
                stroke: Stroke {
                    color: ColorToken::Drawing.into(),
                    width: LengthToken::DrawingWidth.into(),
                },
                segments: Vec::new(),
            },
            Command::FillRects {
                color: Color::rgb(1, 2, 3).into(),
                rects: Vec::new(),
            },
        ],
        parts: vec![PartShape {
            part: Part::Handle(1),
            shape: Shape::Disc {
                center: Point::new(0.0, 0.0),
                radius: 0.0,
            },
        }],
    });
    let mut expected = vec![0x93, 6, 0x92];
    // [2, [[1, "color.drawing"], [1, "width.drawing"]], []]
    expected.extend_from_slice(&[0x93, 2, 0x92, 0x92, 1, 0xad]);
    expected.extend_from_slice(b"color.drawing");
    expected.extend_from_slice(&[0x92, 1, 0xad]);
    expected.extend_from_slice(b"width.drawing");
    expected.push(0x90);
    // [0, [0, 0x010203ff], []]
    expected.extend_from_slice(&[0x93, 0, 0x92, 0, 0xce, 1, 2, 3, 0xff, 0x90]);
    // [[[1, 1], [0, [0.0f32, 0.0f32], 0.0f32]]]
    expected.extend_from_slice(&[0x91, 0x92, 0x92, 1, 1, 0x93, 0, 0x92]);
    for _ in 0..3 {
        expected.extend_from_slice(&[0xca, 0, 0, 0, 0]);
    }
    assert_eq!(drawn.encode().unwrap(), expected);
}

#[test]
fn the_drag_and_created_layouts_are_fixed() {
    let created = Response::Created(Created {
        state: vec![7],
        dragging: Part::Body,
    });
    assert_eq!(
        created.encode().unwrap(),
        [0x93, 4, 0xc4, 1, 7, 0x91, 0],
        "[4, bin, [0]]"
    );
    assert_eq!(
        Response::Dragged(vec![7]).encode().unwrap(),
        [0x92, 5, 0xc4, 1, 7],
        "[5, bin]"
    );
    let draw = encode_draw(&[], &frame(log()), Look::Selected).unwrap();
    assert_eq!(draw.get(..4), Some(&[0x94, 5, 0xc4, 0][..]), "[5, bin, ...");
    assert_eq!(draw.last(), Some(&1), "selected is 1");
    // The y scale's tag is the byte after its array marker, at the frame's second element.
    let log_scale = draw.windows(2).any(|pair| pair == [0x93, 1]);
    assert!(log_scale, "a log scale is tag 1: {draw:x?}");
}

#[test]
fn a_token_this_build_doesnt_know_is_refused() {
    let drawn = Response::Drawn(Drawn {
        commands: vec![Command::FillRects {
            color: ColorToken::Up.into(),
            rects: Vec::new(),
        }],
        parts: Vec::new(),
    });
    let bytes = drawn.encode().unwrap();
    let renamed = replace(&bytes, b"color.up", b"color.xx");
    assert!(
        matches!(
            Response::decode(&renamed),
            Err(DecodeError::Malformed { expected, .. }) if expected.starts_with("a paint")
        ),
        "an unknown colour token"
    );

    let text = Response::Drawn(Drawn {
        commands: vec![Command::Text {
            origin: Point::new(0.0, 0.0),
            content: "a".into(),
            size: LengthToken::TextSize.into(),
            color: ColorToken::Text.into(),
        }],
        parts: Vec::new(),
    });
    let bytes = text.encode().unwrap();
    let renamed = replace(&bytes, b"size.text", b"size.xxxx");
    assert!(
        matches!(
            Response::decode(&renamed),
            Err(DecodeError::Malformed { expected, .. }) if expected.starts_with("a length")
        ),
        "an unknown length token"
    );
}

/// `bytes` with the first `from` replaced by `to`, of the same length.
fn replace(bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let at = bytes
        .windows(from.len())
        .position(|window| window == from)
        .unwrap();
    let mut replaced = bytes.to_vec();
    replaced
        .get_mut(at..at + to.len())
        .unwrap()
        .copy_from_slice(to);
    replaced
}

#[test]
fn values_outside_the_layout_are_refused() {
    let cases: [(&[u8], &str); 9] = [
        // A paint with tag 2.
        (&[0x93, 6, 0x91, 0x93, 0, 0x92, 2, 0, 0x90, 0x90], "a paint"),
        // A colour past u32.
        (
            &[
                0x93, 6, 0x91, 0x93, 0, 0x92, 0, 0xcf, 0, 0, 0, 1, 0, 0, 0, 0, 0x90, 0x90,
            ],
            "a paint",
        ),
        // A length with tag 2.
        (
            &[
                0x93, 6, 0x91, 0x93, 3, 0x92, 0x92, 0, 0, 0x92, 2, 0, 0x90, 0x90,
            ],
            "a length",
        ),
        // A command with tag 6.
        (&[0x93, 6, 0x91, 0x93, 6, 0, 0, 0x90], "a draw command"),
        // A clip with three fields.
        (&[0x93, 6, 0x91, 0x93, 5, 0, 0, 0x90], "a draw command"),
        // A shape with tag 3.
        (
            &[0x93, 6, 0x90, 0x91, 0x92, 0x91, 0, 0x92, 3, 0],
            "a hit shape",
        ),
        // A part with tag 2.
        (&[0x93, 6, 0x90, 0x91, 0x92, 0x91, 2, 0x92, 3, 0], "a part"),
        // A body with a handle number.
        (
            &[0x93, 6, 0x90, 0x91, 0x92, 0x92, 0, 1, 0x92, 3, 0],
            "a part",
        ),
        // A segment of three points.
        (
            &[0x93, 6, 0x90, 0x91, 0x92, 0x91, 0, 0x92, 1, 0x93],
            "points",
        ),
    ];
    for (bytes, expected_start) in cases {
        assert!(
            matches!(
                Response::decode(bytes),
                Err(DecodeError::Malformed { expected, .. }) if expected.starts_with(expected_start)
            ),
            "{bytes:x?}: {:?}",
            Response::decode(bytes)
        );
    }
}

/// A drawn response holding `depth` clips, each inside the one before, around a text command.
fn clips(depth: usize) -> Response {
    let mut command = Command::Text {
        origin: Point::new(0.0, 0.0),
        content: "a".into(),
        size: LengthToken::TextSize.into(),
        color: ColorToken::Text.into(),
    };
    for _ in 0..depth {
        command = Command::Clip {
            offset: Point::new(1.0, 2.0),
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            commands: vec![command],
        };
    }
    Response::Drawn(Drawn {
        commands: vec![command],
        parts: Vec::new(),
    })
}

#[test]
fn the_clip_layout_is_fixed() {
    let drawn = Response::Drawn(Drawn {
        commands: vec![Command::Clip {
            offset: Point::new(0.0, 0.0),
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            },
            commands: Vec::new(),
        }],
        parts: Vec::new(),
    });
    let mut expected = vec![0x93, 6, 0x91];
    // [5, [0.0f32, 0.0f32], [0.0f32, 0.0f32, 0.0f32, 0.0f32], []]
    expected.extend_from_slice(&[0x94, 5, 0x92]);
    for field in 0..6 {
        if field == 2 {
            expected.push(0x94);
        }
        expected.extend_from_slice(&[0xca, 0, 0, 0, 0]);
    }
    expected.extend_from_slice(&[0x90, 0x90]);
    assert_eq!(drawn.encode().unwrap(), expected);
}

#[test]
fn clips_nest_at_most_32_deep() {
    assert_eq!(MAX_CLIP_DEPTH, 32, "the limit the decoder's message names");
    let deepest = clips(MAX_CLIP_DEPTH);
    let bytes = deepest.encode().unwrap();
    assert_eq!(Response::decode(&bytes).unwrap(), deepest, "32 clips");

    let bytes = clips(MAX_CLIP_DEPTH + 1).encode().unwrap();
    assert!(
        matches!(
            Response::decode(&bytes),
            Err(DecodeError::Malformed { expected, .. }) if expected.starts_with("a clip")
        ),
        "33 clips: {:?}",
        Response::decode(&bytes)
    );
}

#[test]
fn a_frame_whose_scale_wouldnt_build_is_refused() {
    let good = encode_create(Point::new(0.0, 0.0), &frame(log())).unwrap();
    // Each case swaps one part of the frame for one its scale's constructor refuses.
    let empty_time = replace(
        &good,
        &[0xd1, 0xfc, 0x18, 0xcd, 0x23, 0x28],
        &[0xd1, 0x23, 0x28, 0xcd, 0x23, 0x28],
    );
    let not_a_scale = replace(&good, &[0x93, 1, 0x92], &[0x93, 2, 0x92]);
    let non_positive_log = replace(&good, &1.0_f64.to_be_bytes(), &(-1.0_f64).to_be_bytes());
    let cases = [
        (empty_time, "a time scale"),
        (not_a_scale, "a y scale"),
        (non_positive_log, "a y scale"),
    ];
    for (bytes, expected_start) in cases {
        assert!(
            matches!(
                Request::decode(&bytes),
                Err(DecodeError::Malformed { expected, .. }) if expected.starts_with(expected_start)
            ),
            "{expected_start}: {:?}",
            Request::decode(&bytes)
        );
    }
}

#[test]
fn a_look_past_selected_is_refused() {
    let mut bytes = encode_draw(&[], &frame(linear()), Look::Selected).unwrap();
    *bytes.last_mut().unwrap() = 2;
    assert!(
        matches!(
            Request::decode(&bytes),
            Err(DecodeError::Malformed { expected, .. }) if expected == "a look: 0 or 1"
        ),
        "look 2"
    );
}

#[test]
fn nan_pixels_decode_as_the_one_nan() {
    let odd_nan = f32::from_bits(0x7fc0_0001);
    let drawn = Response::Drawn(Drawn {
        commands: vec![Command::Polyline {
            stroke: Stroke {
                color: ColorToken::Line.into(),
                width: Length::Pixels(-f32::NAN),
            },
            points: vec![Point::new(odd_nan, 0.0)],
        }],
        parts: Vec::new(),
    });
    let Ok(Response::Drawn(decoded)) = Response::decode(&drawn.encode().unwrap()) else {
        panic!("a drawn response decodes");
    };
    let Some(Command::Polyline { stroke, points }) = decoded.commands.first() else {
        panic!("one polyline");
    };
    let Length::Pixels(width) = stroke.width else {
        panic!("a width in pixels");
    };
    assert_eq!(width.to_bits(), f32::NAN.to_bits(), "the width's NaN");
    let x = points.first().unwrap().x;
    assert_eq!(x.to_bits(), f32::NAN.to_bits(), "the point's NaN");
}

#[test]
fn every_truncated_tool_message_is_an_error() {
    for request in requests() {
        let bytes = request.encode().unwrap();
        for len in 0..bytes.len() {
            assert!(
                Request::decode(bytes.get(..len).unwrap()).is_err(),
                "{request:?}, {len} bytes"
            );
        }
    }
    for response in responses() {
        let bytes = response.encode().unwrap();
        for len in 0..bytes.len() {
            assert!(
                Response::decode(bytes.get(..len).unwrap()).is_err(),
                "{response:?}, {len} bytes"
            );
        }
    }
}
