use achart_core::Timestamp;
use achart_draw::theme::{ColorToken, DashToken, FontToken, LengthToken, WeightToken};
use achart_draw::{Color, Command, Dash, DashPattern, Length, Paint, Point, Rect, Stroke, Weight};
use achart_tools::{Created, Drag, Drawn, Look, Part, PartShape};
use achart_view::{
    Frame, LinearScale, LogScale, Session, SessionScale, Sessions, Shape, Span, TimeScale, XScale,
    YScale,
};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::{
    DecodeError, MAX_CLIP_DEPTH, Request, Response, encode_create, encode_drag, encode_draw,
};

fn frame(y: YScale) -> Frame {
    Frame {
        x: XScale::Time(
            TimeScale::new(Timestamp(-1_000), Timestamp(9_000), Span::new(0.0, 400.0)).unwrap(),
        ),
        y,
    }
}

/// A frame on a session-time scale from -1000 to 9000 ns, over sessions cut from a longer list:
/// their origin, 100, is less than the first one's open, 500.
fn session_frame(y: YScale) -> Frame {
    let sessions = Sessions::with_origin(
        vec![
            Session {
                open: Timestamp(500),
                close: Timestamp(2_000),
            },
            Session {
                open: Timestamp(5_000),
                close: Timestamp(8_000),
            },
        ],
        100,
    )
    .unwrap();
    Frame {
        x: XScale::Session(
            SessionScale::new(
                sessions,
                Timestamp(-1_000),
                Timestamp(9_000),
                Span::new(0.0, 400.0),
            )
            .unwrap(),
        ),
        y,
    }
}

fn linear() -> YScale {
    YScale::Linear(LinearScale::new(Span::new(10.0, 20.0), Span::new(300.0, 0.0)).unwrap())
}

fn log() -> YScale {
    YScale::Log(LogScale::new(Span::new(1.0, 1000.0), Span::new(300.0, 0.0)).unwrap())
}

/// A draw list with every command, paint, length, font, weight and dash.
fn every_command() -> Vec<Command> {
    let mut commands = shapes();
    commands.push(outlines());
    commands.extend(texts());
    commands.extend(shadows());
    commands
}

/// A shadow in theme tokens and one in pixels and a colour.
fn shadows() -> [Command; 2] {
    let rect = Rect {
        x: 1.0,
        y: 2.0,
        width: 30.0,
        height: 40.0,
    };
    [
        Command::Shadow {
            rect,
            radius: LengthToken::LargeRadius.into(),
            color: ColorToken::Shadow.into(),
            offset: LengthToken::ShadowOffset.into(),
            blur: LengthToken::ShadowBlur.into(),
        },
        Command::Shadow {
            rect,
            radius: Length::Pixels(0.0),
            color: Color::rgb(1, 2, 3).into(),
            offset: Length::Pixels(-2.5),
            blur: Length::Pixels(8.0),
        },
    ]
}

/// Rectangle outlines, one of them reaching up from its corner.
fn outlines() -> Command {
    let rect = |height| Rect {
        x: 1.0,
        y: 2.0,
        width: 3.0,
        height,
    };
    Command::StrokeRects {
        stroke: Stroke {
            color: ColorToken::CandleUpBorder.into(),
            width: LengthToken::ThinLineWidth.into(),
            dash: DashToken::Series2.into(),
        },
        rects: vec![rect(4.5), rect(-4.0)],
    }
}

/// Text in every form of font and weight.
fn texts() -> Vec<Command> {
    let a = Point::new(1.5, -2.0);
    let b = Point::new(f32::MAX, f32::MIN_POSITIVE);
    let c = Point::new(-0.0, 7.25);
    let mut texts = vec![
        Command::Text {
            origin: c,
            content: "1.25 ↑".into(),
            size: LengthToken::TextXs.into(),
            color: ColorToken::Text.into(),
            font: FontToken::Ui.into(),
            weight: WeightToken::Text.into(),
        },
        Command::Text {
            origin: a,
            content: String::new(),
            size: Length::Pixels(11.0),
            color: Color::rgb(0, 0, 0).into(),
            font: FontToken::Mono.into(),
            weight: Weight::Number(u16::MAX),
        },
        Command::Text {
            origin: b,
            content: "x".into(),
            size: Length::Pixels(11.0),
            color: Color::rgb(0, 0, 0).into(),
            font: FontToken::Axis.into(),
            weight: Weight::Number(0),
        },
    ];
    texts.extend(WeightToken::ALL.map(|weight| Command::Text {
        origin: a,
        content: "x".into(),
        size: Length::Pixels(11.0),
        color: ColorToken::Text.into(),
        font: FontToken::Ui.into(),
        weight: weight.into(),
    }));
    texts
}

/// Every command but outlines and text, in every form of paint, length and dash.
fn shapes() -> Vec<Command> {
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
        Command::FillTriangles {
            color: Paint::Raised(ColorToken::Grid, u8::MAX),
            triangles: Vec::new(),
        },
        Command::FillRects {
            color: Paint::Surface(0),
            rects: Vec::new(),
        },
        Command::FillRects {
            color: Paint::Surface(4),
            rects: Vec::new(),
        },
        Command::Segments {
            stroke: Stroke {
                color: ColorToken::Drawing.into(),
                width: LengthToken::DrawingWidth.into(),
                dash: Dash::SOLID,
            },
            segments: vec![[a, b]],
        },
        Command::Polyline {
            stroke: Stroke {
                color: Color::rgb(255, 0, 128).into(),
                width: Length::Pixels(1.5),
                dash: DashPattern::new(&[6.0, 2.0, 0.0, 2.5]).unwrap().into(),
            },
            points: Vec::new(),
        },
        Command::Polyline {
            stroke: Stroke {
                color: ColorToken::Line.into(),
                width: LengthToken::LineWidth.into(),
                dash: DashToken::Series8.into(),
            },
            points: vec![a, c],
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

fn requests() -> [Request; 6] {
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
        Request::Draw {
            state: Vec::new(),
            frame: session_frame(log()),
            look: Look::Plain,
        },
        Request::Drag {
            state: Vec::new(),
            drag,
            frame: session_frame(linear()),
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
    let [create, dragging, drawing, ..] = requests();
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
    // The frame: [[0, -1000, 9000, [0.0, 400.0]], [0, [10.0, 20.0], [300.0, 0.0]]].
    expected.extend_from_slice(&[0x92, 0x94, 0, 0xd1, 0xfc, 0x18, 0xcd, 0x23, 0x28]);
    for value in [0.0, 400.0] {
        span_value(&mut expected, value, value == 0.0);
    }
    expected.extend_from_slice(&[0x93, 0]);
    for (value, first) in [(10.0, true), (20.0, false), (300.0, true), (0.0, false)] {
        span_value(&mut expected, value, first);
    }
    assert_eq!(bytes, expected);
}

#[test]
fn the_session_time_layout_is_fixed() {
    let bytes = encode_create(Point::new(1.0, 2.0), &session_frame(linear())).unwrap();
    let mut expected = vec![0x93, 3];
    expected.extend_from_slice(&[0x92, 0xca, 0x3f, 0x80, 0, 0, 0xca, 0x40, 0, 0, 0]);
    // The x scale: [1, -1000, 9000, [0.0, 400.0], 100, [[500, 2000], [5000, 8000]]].
    expected.extend_from_slice(&[0x92, 0x96, 1, 0xd1, 0xfc, 0x18, 0xcd, 0x23, 0x28]);
    for value in [0.0, 400.0] {
        span_value(&mut expected, value, value == 0.0);
    }
    expected.extend_from_slice(&[100, 0x92]);
    expected.extend_from_slice(&[0x92, 0xcd, 0x01, 0xf4, 0xcd, 0x07, 0xd0]);
    expected.extend_from_slice(&[0x92, 0xcd, 0x13, 0x88, 0xcd, 0x1f, 0x40]);
    expected.extend_from_slice(&[0x93, 0]);
    for (value, first) in [(10.0, true), (20.0, false), (300.0, true), (0.0, false)] {
        span_value(&mut expected, value, first);
    }
    assert_eq!(bytes, expected);
}

#[test]
fn a_session_time_scale_without_sessions_writes_origin_0() {
    let scale = SessionScale::new(
        Sessions::new(Vec::new()).unwrap(),
        Timestamp(-1_000),
        Timestamp(9_000),
        Span::new(0.0, 400.0),
    )
    .unwrap();
    let frame = Frame {
        x: XScale::Session(scale),
        y: linear(),
    };
    let bytes = encode_create(Point::new(0.0, 0.0), &frame).unwrap();
    let mut tail = Vec::new();
    span_value(&mut tail, 400.0, false);
    tail.extend_from_slice(&[0, 0x90]);
    assert!(
        bytes.windows(tail.len()).any(|window| window == tail),
        "the pixels, origin 0 and no sessions: {bytes:x?}"
    );
    let request = Request::decode(&bytes).unwrap();
    assert_eq!(
        request,
        Request::Create {
            at: Point::new(0.0, 0.0),
            frame
        },
        "it round-trips"
    );
    let origin_1 = replace(&bytes, &tail, &{
        let mut other = tail.clone();
        let at = other.len() - 2;
        other[at] = 1;
        other
    });
    assert!(
        matches!(
            Request::decode(&origin_1),
            Err(DecodeError::Malformed { expected, .. }) if expected.starts_with("sessions")
        ),
        "origin 1 without sessions: {:?}",
        Request::decode(&origin_1)
    );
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
                    dash: Dash::SOLID,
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
    // [2, [[1, "color.drawing"], [1, "width.drawing"], [0, []]], []]
    expected.extend_from_slice(&[0x93, 2, 0x93, 0x92, 1, 0xad]);
    expected.extend_from_slice(b"color.drawing");
    expected.extend_from_slice(&[0x92, 1, 0xad]);
    expected.extend_from_slice(b"width.drawing");
    expected.extend_from_slice(&[0x92, 0, 0x90]);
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
            size: LengthToken::TextMd.into(),
            color: ColorToken::Text.into(),
            font: FontToken::Ui.into(),
            weight: WeightToken::Text.into(),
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

#[test]
fn a_host_only_token_is_refused() {
    let scrim = ColorToken::Scrim;
    for paint in [Paint::Token(scrim), Paint::Raised(scrim, 1)] {
        let drawn = Response::Drawn(Drawn {
            commands: vec![Command::FillRects {
                color: paint,
                rects: Vec::new(),
            }],
            parts: Vec::new(),
        });
        let bytes = drawn.encode().unwrap();
        for host_only in ["color.live", "color.paper"] {
            let named = replace_name(&bytes, scrim.name(), host_only);
            assert!(
                matches!(
                    Response::decode(&named),
                    Err(DecodeError::Malformed { expected, .. }) if expected.starts_with("a paint")
                ),
                "{host_only} in {paint:?}"
            );
        }
    }
}

/// `bytes` with the first string `from` replaced by `to`. MessagePack writes a string under 32
/// bytes as `0xa0` plus its length, then the bytes, so the length byte changes too.
fn replace_name(bytes: &[u8], from: &str, to: &str) -> Vec<u8> {
    let length = |name: &str| u8::try_from(0xa0 + name.len()).unwrap();
    let mut written = vec![length(from)];
    written.extend_from_slice(from.as_bytes());
    let at = bytes
        .windows(written.len())
        .position(|window| window == written)
        .unwrap();
    let mut replaced = bytes.to_vec();
    replaced.splice(
        at..at + written.len(),
        [length(to)].into_iter().chain(to.bytes()),
    );
    replaced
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
    let cases: [(&[u8], &str); 14] = [
        // A paint with tag 4.
        (&[0x93, 6, 0x91, 0x93, 0, 0x92, 4, 0, 0x90, 0x90], "a paint"),
        // A colour with a third field.
        (
            &[0x93, 6, 0x91, 0x93, 0, 0x93, 0, 0, 0, 0x90, 0x90],
            "a paint",
        ),
        // A raised token without its steps.
        (&[0x93, 6, 0x91, 0x93, 0, 0x92, 2, 0, 0x90, 0x90], "a paint"),
        // A surface 256 steps up.
        (
            &[0x93, 6, 0x91, 0x93, 0, 0x92, 3, 0xcd, 1, 0, 0x90, 0x90],
            "a paint",
        ),
        // A surface with a third field.
        (
            &[0x93, 6, 0x91, 0x93, 0, 0x93, 3, 0, 0, 0x90, 0x90],
            "a paint",
        ),
        // A token with a third field.
        (
            &[
                0x93, 6, 0x91, 0x93, 0, 0x93, 1, 0xa8, b'c', b'o', b'l', b'o', b'r', b'.', b'u',
                b'p', 0, 0x90, 0x90,
            ],
            "a paint",
        ),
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
                0x93, 6, 0x91, 0x93, 3, 0x93, 0x92, 0, 0, 0x92, 2, 0, 0x92, 0, 0x90, 0x90, 0x90,
            ],
            "a length",
        ),
        // A command with tag 7.
        (&[0x93, 6, 0x91, 0x93, 7, 0, 0, 0x90], "a draw command"),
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
        size: LengthToken::TextMd.into(),
        color: ColorToken::Text.into(),
        font: FontToken::Ui.into(),
        weight: WeightToken::Text.into(),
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
fn the_shadow_layout_is_fixed() {
    let [shadow, _] = shadows();
    let drawn = Response::Drawn(Drawn {
        commands: vec![shadow],
        parts: Vec::new(),
    });
    // [7, [1.0, 2.0, 30.0, 40.0], [1, "radius.large"], [1, "color.shadow"],
    //  [1, "shadow.offset"], [1, "shadow.blur"]]
    let mut command = vec![0x96, 7, 0x94];
    for field in [1.0_f32, 2.0, 30.0, 40.0] {
        command.push(0xca);
        command.extend_from_slice(&field.to_be_bytes());
    }
    for name in [
        "radius.large",
        "color.shadow",
        "shadow.offset",
        "shadow.blur",
    ] {
        command.extend_from_slice(&[0x92, 1, 0xa0 | u8::try_from(name.len()).unwrap()]);
        command.extend_from_slice(name.as_bytes());
    }
    assert_eq!(drawn.encode().unwrap(), drawn_with(&command));
    // A shadow with a field missing is refused.
    let mut short = command.clone();
    short[0] = 0x95;
    short.truncate(short.len() - "shadow.blur".len() - 3);
    assert!(Response::decode(&drawn_with(&short)).is_err());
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
    let not_an_x_scale = replace(&good, &[0x94, 0, 0xd1], &[0x94, 2, 0xd1]);
    let time_with_sessions = replace(&good, &[0x94, 0, 0xd1], &[0x94, 1, 0xd1]);
    let session_good = encode_create(Point::new(0.0, 0.0), &session_frame(log())).unwrap();
    let session_fields = replace(&session_good, &[0x96, 1, 0xd1], &[0x94, 1, 0xd1]);
    // Both ends in the gap from 2000 to 5000: no open time between them.
    let no_open_time = replace(
        &session_good,
        &[0xd1, 0xfc, 0x18, 0xcd, 0x23, 0x28],
        &[0xcd, 0x0b, 0xb8, 0xcd, 0x0f, 0xa0],
    );
    // The first open moves to 50, before the origin of 100.
    let origin_after_open = replace(
        &session_good,
        &[0xcd, 0x01, 0xf4, 0xcd, 0x07, 0xd0],
        &[0xcd, 0x00, 0x32, 0xcd, 0x07, 0xd0],
    );
    let out_of_order = replace(
        &session_good,
        &[0xcd, 0x13, 0x88, 0xcd, 0x1f, 0x40],
        &[0xcd, 0x01, 0xf4, 0xcd, 0x1f, 0x40],
    );
    let empty_session = replace(
        &session_good,
        &[0xcd, 0x01, 0xf4, 0xcd, 0x07, 0xd0],
        &[0xcd, 0x07, 0xd0, 0xcd, 0x07, 0xd0],
    );
    let session_pair = replace(
        &session_good,
        &[0x92, 0xcd, 0x01, 0xf4],
        &[0x93, 0xcd, 0x01, 0xf4],
    );
    let cases = [
        (empty_time, "an x scale"),
        (not_an_x_scale, "an x scale"),
        (time_with_sessions, "an x scale"),
        (session_fields, "an x scale"),
        (no_open_time, "an x scale"),
        (origin_after_open, "sessions"),
        (out_of_order, "sessions"),
        (empty_session, "sessions"),
        (session_pair, "sessions"),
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
                dash: Dash::SOLID,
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

/// A drawn response holding `command`, as bytes, after `[6, [`.
fn drawn_with(command: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0x93, 6, 0x91];
    bytes.extend_from_slice(command);
    bytes.push(0x90);
    bytes
}

#[test]
fn fonts_weights_and_dashes_have_a_fixed_layout() {
    let text = Command::Text {
        origin: Point::new(0.0, 0.0),
        content: String::new(),
        size: Length::Pixels(0.0),
        color: Color::rgb(0, 0, 0).into(),
        font: FontToken::Mono.into(),
        weight: Weight::Number(700),
    };
    let bytes = Response::Drawn(Drawn {
        commands: vec![text],
        parts: Vec::new(),
    })
    .encode()
    .unwrap();
    // ..., [1, "font.mono"], [0, 700]]
    let mut end = vec![0x92, 1, 0xa9];
    end.extend_from_slice(b"font.mono");
    end.extend_from_slice(&[0x92, 0, 0xcd, 0x02, 0xbc, 0x90]);
    assert!(bytes.ends_with(&end), "{bytes:x?}");
    assert_eq!(bytes.get(3..5), Some(&[0x97, 4][..]), "seven fields");

    let dashed = Command::Segments {
        stroke: Stroke {
            color: Color::rgb(0, 0, 0).into(),
            width: Length::Pixels(0.0),
            dash: DashPattern::new(&[2.0]).unwrap().into(),
        },
        segments: Vec::new(),
    };
    let bytes = Response::Drawn(Drawn {
        commands: vec![dashed],
        parts: Vec::new(),
    })
    .encode()
    .unwrap();
    // ..., [0, [2.0f32, 2.0f32]]], []]
    let end = [
        0x92, 0, 0x92, 0xca, 0x40, 0, 0, 0, 0xca, 0x40, 0, 0, 0, 0x90, 0x90,
    ];
    assert!(bytes.ends_with(&end), "{bytes:x?}");
}

#[test]
fn text_and_strokes_of_abi_version_10_are_refused() {
    // [4, [0.0, 0.0], "", [0, 0.0], [0, 0x000000ff]], without a font and a weight
    let mut text = vec![0x95, 4, 0x92, 0xca, 0, 0, 0, 0, 0xca, 0, 0, 0, 0, 0xa0];
    text.extend_from_slice(&[0x92, 0, 0xca, 0, 0, 0, 0, 0x92, 0, 0xce, 0, 0, 0, 0xff]);
    // [2, [[0, 0x000000ff], [0, 0.0]], []], a stroke without a dash
    let segments = [
        0x93, 2, 0x92, 0x92, 0, 0xce, 0, 0, 0, 0xff, 0x92, 0, 0xca, 0, 0, 0, 0, 0x90,
    ];
    for (command, expected_start) in [(&text[..], "a draw command"), (&segments[..], "a stroke")] {
        let decoded = Response::decode(&drawn_with(command));
        assert!(
            matches!(
                &decoded,
                Err(DecodeError::Malformed { expected, .. }) if expected.starts_with(expected_start)
            ),
            "{expected_start}: {decoded:?}"
        );
    }
}

/// Drawn responses each with a font, a weight, a dash or a stroke that breaks the layout, and the
/// start of the error each should give.
fn bad_fonts_weights_and_dashes() -> Vec<(Vec<u8>, &'static str)> {
    let stroke = |dash: &[u8]| {
        // [2, [[0, 0], [0, 0.0], dash], []]
        let mut command = vec![0x93, 2, 0x93, 0x92, 0, 0, 0x92, 0, 0xca, 0, 0, 0, 0];
        command.extend_from_slice(dash);
        command.push(0x90);
        drawn_with(&command)
    };
    let text = |font: &[u8], weight: &[u8]| {
        // [4, [0.0, 0.0], "", [0, 0.0], [0, 0], font, weight]
        let mut command = vec![0x97, 4, 0x92, 0xca, 0, 0, 0, 0, 0xca, 0, 0, 0, 0, 0xa0];
        command.extend_from_slice(&[0x92, 0, 0xca, 0, 0, 0, 0, 0x92, 0, 0]);
        command.extend_from_slice(font);
        command.extend_from_slice(weight);
        drawn_with(&command)
    };
    let mut nine = vec![0x92, 0, 0x99];
    nine.extend_from_slice(&[0xca, 0x3f, 0x80, 0, 0].repeat(9));
    let mut unknown_dash = vec![0x92, 1, 0xa9];
    unknown_dash.extend_from_slice(b"dash.nope");
    let mut unknown_font = vec![0x92, 1, 0xa9];
    unknown_font.extend_from_slice(b"font.nope");
    let mut unknown_weight = vec![0x92, 1, 0xab];
    unknown_weight.extend_from_slice(b"weight.nope");
    let mono = {
        let mut font = vec![0x92, 1, 0xa9];
        font.extend_from_slice(b"font.mono");
        font
    };
    let regular = [0x92, 0, 0];
    vec![
        (stroke(&[0x92, 2, 0]), "a dash"),
        (stroke(&nine), "a dash"),
        (
            stroke(&[0x92, 0, 0x92, 0xca, 0xbf, 0x80, 0, 0, 0]),
            "a dash",
        ),
        (stroke(&[0x92, 0, 0x92, 0, 0]), "a dash"),
        (stroke(&unknown_dash), "a dash"),
        (
            drawn_with(&[
                0x93, 2, 0x94, 0x92, 0, 0, 0x92, 0, 0, 0x92, 0, 0x90, 0, 0x90,
            ]),
            "a stroke",
        ),
        (drawn_with(&[0x93, 2, 0x91, 0x92, 0, 0, 0x90]), "a stroke"),
        (text(&[0x92, 0, 0], &regular), "a font"),
        (text(&unknown_font, &regular), "a font"),
        (text(&mono, &[0x92, 2, 0]), "a weight"),
        (text(&mono, &[0x92, 0, 0xce, 0, 1, 0, 0]), "a weight"),
        (text(&mono, &unknown_weight), "a weight"),
    ]
}

#[test]
fn fonts_weights_and_dashes_outside_the_layout_are_refused() {
    let cases = bad_fonts_weights_and_dashes();
    for (bytes, expected_start) in cases {
        assert!(
            matches!(
                Response::decode(&bytes),
                Err(DecodeError::Malformed { expected, .. }) if expected.starts_with(expected_start)
            ),
            "{expected_start}: {bytes:x?}: {:?}",
            Response::decode(&bytes)
        );
    }
    let six = drawn_with(&[0x96, 4]);
    assert!(
        matches!(
            Response::decode(&six),
            Err(DecodeError::Malformed { expected, .. }) if expected.starts_with("a draw command")
        ),
        "text of six fields"
    );
}

#[test]
fn a_draw_list_holds_at_most_32_shadows_clips_included() {
    let [shadow, _] = shadows();
    let drawn = |count: usize, clipped: usize| {
        let mut commands = vec![shadow.clone(); count];
        commands.push(Command::Clip {
            offset: Point::new(0.0, 0.0),
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            commands: vec![shadow.clone(); clipped],
        });
        Response::Drawn(Drawn {
            commands,
            parts: Vec::new(),
        })
        .encode()
        .unwrap()
    };
    assert!(Response::decode(&drawn(32, 0)).is_ok(), "32 at the top");
    assert!(Response::decode(&drawn(20, 12)).is_ok(), "32 with a clip's");
    assert!(Response::decode(&drawn(33, 0)).is_err(), "33 at the top");
    assert!(
        Response::decode(&drawn(20, 13)).is_err(),
        "33 with a clip's"
    );
}
