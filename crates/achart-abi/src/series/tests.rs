use achart_core::{ColumnSpec, ColumnType, Schema, Timestamp};
use achart_draw::theme::ColorToken;
use achart_draw::{Color, Command, Rect};
use achart_series::{Bound, Drawn, LegendValue, RowShape};
use achart_view::{
    AxisFit, FitColumn, Frame, LinearScale, Session, SessionScale, Sessions, Shape, Span, XScale,
    YScale,
};
use alloc::vec;
use alloc::vec::Vec;

use crate::{DecodeError, Request, Response, encode_bind, encode_draw_series, encode_feed};

/// A session-time frame whose sessions were cut from a longer list, so their origin isn't their
/// first open.
pub(crate) fn frame() -> Frame {
    let every = (-3..10)
        .map(|n| Session {
            open: Timestamp(n * 10_000),
            close: Timestamp(n * 10_000 + 6_000),
        })
        .collect();
    let sessions = Sessions::new(every)
        .unwrap()
        .between(Timestamp(0), Timestamp(60_000));
    Frame {
        x: XScale::Session(
            SessionScale::new(
                sessions,
                Timestamp(0),
                Timestamp(60_000),
                Span::new(0.0, 640.0),
            )
            .unwrap(),
        ),
        y: YScale::Linear(LinearScale::new(Span::new(90.0, 110.0), Span::new(480.0, 0.0)).unwrap()),
    }
}

fn schema(columns: &[&str], key: Option<ColumnType>) -> Schema {
    Schema {
        columns: columns
            .iter()
            .map(|&name| ColumnSpec::new(name, ColumnType::F64))
            .collect(),
        key,
        tags: Vec::new(),
    }
}

/// What a volume profile binds: bars keyed by time and a profile keyed by price.
pub(crate) fn bound() -> Bound {
    Bound {
        inputs: vec![
            schema(&["high", "low"], Some(ColumnType::Timestamp)),
            schema(&["volume"], Some(ColumnType::F64)),
        ],
        fit: AxisFit {
            columns: vec![
                FitColumn {
                    input: 0,
                    column: "high".into(),
                },
                FitColumn {
                    input: 1,
                    column: "price".into(),
                },
            ],
            include: vec![0.0, -2.5],
        },
        legend: vec![LegendValue {
            input: 1,
            column: "volume".into(),
            label: "Vol".into(),
            paint: ColorToken::Line.into(),
        }],
    }
}

pub(crate) fn drawn() -> Drawn {
    let rect = Rect {
        x: 1.0,
        y: -2.0,
        width: 3.5,
        height: 4.0,
    };
    Drawn {
        commands: vec![Command::FillRects {
            color: Color::rgb(1, 2, 3).into(),
            rects: vec![rect],
        }],
        shapes: vec![
            RowShape {
                row: 0,
                shape: Shape::Rect(rect),
            },
            RowShape {
                row: 99_999,
                shape: Shape::Rect(rect),
            },
        ],
    }
}

/// The decode error of a Bound response that holds `bound`.
fn bound_error(bound: Bound) -> Option<DecodeError> {
    Response::decode(&Response::Bound(bound).encode().unwrap()).err()
}

#[test]
fn the_series_layouts_are_fixed() {
    assert_eq!(
        encode_bind(&[1, 2]).unwrap(),
        [0x92, 6, 0xc4, 2, 1, 2],
        "bind"
    );
    assert_eq!(
        encode_feed::<Vec<_>>(&[Vec::new()]).unwrap(),
        [0x92, 7, 0x91, 0x90],
        "a feed with no changes on one input"
    );
    let draw = encode_draw_series(&[], &frame()).unwrap();
    assert_eq!(draw.get(..4), Some(&[0x93, 8, 0xc4, 0][..]), "draw series");
    // A main input with no columns, keyed by time, and nothing to fit or show.
    let bound = Bound {
        inputs: vec![schema(&[], Some(ColumnType::Timestamp))],
        ..Bound::default()
    };
    assert_eq!(
        Response::Bound(bound).encode().unwrap(),
        [0x95, 7, 0x91, 0x93, 0x90, 2, 0x90, 0x90, 0x90, 0x90],
        "bound"
    );
    assert_eq!(Response::Fed.encode().unwrap(), [0x91, 8], "fed");
    let drawn = Drawn {
        commands: Vec::new(),
        shapes: vec![RowShape {
            row: 5,
            shape: Shape::Disc {
                center: achart_draw::Point::new(0.0, 0.0),
                radius: 0.0,
            },
        }],
    };
    let zero = [0xca, 0, 0, 0, 0];
    let mut expected = vec![0x93, 9, 0x90, 0x91, 0x92, 5, 0x93, 0, 0x92];
    expected.extend(zero);
    expected.extend(zero);
    expected.extend(zero);
    assert_eq!(
        Response::SeriesDrawn(drawn).encode().unwrap(),
        expected,
        "series drawn"
    );
}

#[test]
fn the_borrowing_encoders_match_the_requests() {
    let settings = [0x80];
    let bind = Request::Bind {
        settings: settings.to_vec(),
    };
    assert_eq!(encode_bind(&settings), bind.encode(), "bind");
    let changes = vec![achart_core::Change::Reset(
        achart_core::Dataset::new(Vec::new(), None).unwrap(),
    )];
    let feed = Request::Feed {
        inputs: vec![changes.clone(), Vec::new()],
    };
    assert_eq!(
        encode_feed(&[changes.as_slice(), &[]]),
        feed.encode(),
        "feed"
    );
    let draw = Request::DrawSeries {
        settings: settings.to_vec(),
        frame: frame(),
    };
    assert_eq!(
        encode_draw_series(&settings, &frame()),
        draw.encode(),
        "draw series"
    );
}

#[test]
fn a_series_reads_a_main_input_keyed_by_time() {
    let expected = Some(DecodeError::Malformed {
        expected: "a series' inputs: at least one schema, the first keyed by time",
        at: 2,
    });
    let none = Bound::default();
    assert_eq!(bound_error(none), expected, "no inputs");
    for key in [None, Some(ColumnType::F64), Some(ColumnType::I64)] {
        let mut bound = bound();
        bound.inputs.swap(0, 1);
        if let Some(main) = bound.inputs.first_mut() {
            main.key = key;
        }
        assert_eq!(
            bound_error(bound),
            expected,
            "a main input keyed by {key:?}"
        );
    }
}

#[test]
fn a_bound_names_only_the_inputs_it_reads() {
    let expected = |at| {
        Some(DecodeError::Malformed {
            expected: "an input: the position of one of the series' inputs",
            at,
        })
    };
    // Each list in `bound()` names input 1 of 2; input 2 is past the last.
    let mut fit = bound();
    if let Some(column) = fit.fit.columns.get_mut(1) {
        column.input = 2;
    }
    let mut legend = bound();
    if let Some(value) = legend.legend.first_mut() {
        value.input = 2;
    }
    let fit_at = Response::Bound(bound()).encode().unwrap();
    let column_at = find(&fit_at, &[0x92, 1, 0xa5, b'p']);
    let legend_at = find(&fit_at, &[0x94, 1, 0xa6, b'v']);
    assert_eq!(bound_error(fit), expected(column_at + 1), "the axis fit");
    assert_eq!(bound_error(legend), expected(legend_at + 1), "the legend");
}

/// Where `needle` starts in `bytes`.
fn find(bytes: &[u8], needle: &[u8]) -> usize {
    bytes
        .windows(needle.len())
        .position(|window| window == needle)
        .unwrap()
}

#[test]
fn a_legend_paint_this_host_doesnt_draw_doesnt_decode() {
    let mut bound = bound();
    if let Some(value) = bound.legend.first_mut() {
        value.paint = ColorToken::Live.into();
    }
    assert!(
        matches!(
            bound_error(bound),
            Some(DecodeError::Malformed { expected, .. }) if expected.starts_with("a paint")
        ),
        "a host-only token"
    );
}

/// Commands exercising every [`Command`], [`Paint`], [`Length`], [`Dash`], [`Font`] and [`Weight`]
/// variant for exact wire-size testing.
fn all_command_variants() -> Vec<Command> {
    use achart_draw::theme::{DashToken, LengthToken};
    use achart_draw::{Dash, DashPattern, Length, Paint, Point, Stroke};

    let pt = Point::new(1.5, -2.5);
    let rect = Rect {
        x: 1.0,
        y: 2.0,
        width: 3.0,
        height: 4.0,
    };
    let solid = Stroke {
        color: Paint::Color(Color::rgb(0x10, 0x20, 0x30)),
        width: Length::Pixels(2.0),
        dash: Dash::SOLID,
    };
    let dashed = Stroke {
        color: Paint::Token(ColorToken::Line),
        width: Length::Token(LengthToken::LineWidth),
        dash: Dash::Pattern(DashPattern::new(&[4.0, 2.0]).unwrap()),
    };
    let token_dash = Stroke {
        color: Paint::Raised(ColorToken::CandleUpBody, 2),
        width: Length::Pixels(1.0),
        dash: Dash::Token(DashToken::Series1),
    };
    let zero = Color {
        r: 0,
        g: 0,
        b: 0,
        a: 0,
    };
    let mut commands = vec![
        Command::FillRects {
            color: Paint::Surface(1),
            rects: vec![rect; 16],
        },
        Command::FillTriangles {
            color: Paint::Color(zero),
            triangles: vec![[pt, pt, pt]; 2],
        },
        Command::Segments {
            stroke: solid,
            segments: vec![[pt, Point::new(4.0, 5.0)]; 3],
        },
        Command::Polyline {
            stroke: dashed,
            points: vec![pt; 17],
        },
        Command::StrokeRects {
            stroke: token_dash,
            rects: vec![rect; 2],
        },
    ];
    commands.extend(text_and_clip_commands(pt, rect));
    commands
}

fn text_and_clip_commands(pt: achart_draw::Point, rect: Rect) -> Vec<Command> {
    use achart_draw::theme::{FontToken, LengthToken, WeightToken};
    use achart_draw::{Font, Length, Paint, Weight};

    let tiny = Color {
        r: 0,
        g: 0,
        b: 1,
        a: 0,
    };
    vec![
        Command::Text {
            origin: pt,
            content: "short".into(),
            size: Length::Pixels(12.0),
            color: Paint::Token(ColorToken::AxisText),
            font: Font::Token(FontToken::Ui),
            weight: Weight::Number(400),
        },
        Command::Text {
            origin: pt,
            content: "x".repeat(300),
            size: Length::Token(LengthToken::TextXs),
            color: Paint::Color(tiny),
            font: Font::Token(FontToken::Mono),
            weight: Weight::Token(WeightToken::Text),
        },
        Command::Shadow {
            rect,
            radius: Length::Token(LengthToken::LargeRadius),
            color: Paint::Token(ColorToken::Shadow),
            offset: Length::Pixels(12.0),
            blur: Length::Token(LengthToken::ShadowBlur),
        },
        Command::Clip {
            offset: pt,
            rect,
            commands: vec![Command::FillRects {
                color: Paint::Token(ColorToken::CandleDownBody),
                rects: vec![rect],
            }],
        },
    ]
}

#[test]
fn resolved_fonts_write_only_the_original_token() {
    let theme = achart_draw::theme::Theme::default();
    let mut drawn = Drawn {
        commands: all_command_variants(),
        shapes: Vec::new(),
    };
    let expected = Response::SeriesDrawn(drawn.clone()).encode().unwrap();
    for command in &mut drawn.commands {
        if let Command::Text { font, .. } = command {
            *font = theme.font(font.token());
        }
    }
    assert_eq!(super::series_drawn_bytes(&drawn), expected.len());
    assert_eq!(Response::SeriesDrawn(drawn).encode().unwrap(), expected);
}

#[test]
fn series_drawn_bytes_matches_encoded_length_for_every_variant() {
    use achart_draw::Point;

    let pt = Point::new(1.5, -2.5);
    let rect = Rect {
        x: 1.0,
        y: 2.0,
        width: 3.0,
        height: 4.0,
    };
    let drawn = Drawn {
        commands: all_command_variants(),
        shapes: vec![
            RowShape {
                row: 0,
                shape: Shape::Disc {
                    center: pt,
                    radius: 3.0,
                },
            },
            RowShape {
                row: 127,
                shape: Shape::Segment([pt, Point::new(9.0, 8.0)]),
            },
            RowShape {
                row: 128,
                shape: Shape::Rect(rect),
            },
            RowShape {
                row: 255,
                shape: Shape::Rect(rect),
            },
            RowShape {
                row: 256,
                shape: Shape::Rect(rect),
            },
            RowShape {
                row: 65_535,
                shape: Shape::Rect(rect),
            },
            RowShape {
                row: 65_536,
                shape: Shape::Segment([pt, pt]),
            },
        ],
    };
    let encoded = Response::SeriesDrawn(drawn.clone()).encode().unwrap();
    assert_eq!(
        super::series_drawn_bytes(&drawn),
        encoded.len(),
        "predicted byte count matches exact encoded length"
    );
    assert_eq!(
        encoded.capacity(),
        encoded.len(),
        "SeriesDrawn encoder allocates exact capacity with zero reallocation"
    );
    assert_eq!(
        Response::decode(&encoded),
        Ok(Response::SeriesDrawn(drawn)),
        "encoded SeriesDrawn round-trips"
    );
}

#[test]
fn wire_length_helpers_match_messagepack_header_boundaries() {
    use crate::write::{array_len_bytes, str_bytes, uint_bytes};

    for (len, expected) in [(0, 1), (15, 1), (16, 3), (65_535, 3), (65_536, 5)] {
        assert_eq!(array_len_bytes(len), expected, "array len {len}");
    }
    for (val, expected) in [
        (0, 1),
        (127, 1),
        (128, 2),
        (255, 2),
        (256, 3),
        (65_535, 3),
        (65_536, 5),
        (u64::from(u32::MAX), 5),
        (u64::from(u32::MAX) + 1, 9),
    ] {
        assert_eq!(uint_bytes(val), expected, "uint {val}");
    }
    for (len, expected) in [
        (0, 1),
        (31, 1),
        (32, 2),
        (255, 2),
        (256, 3),
        (65_535, 3),
        (65_536, 5),
    ] {
        let s = "a".repeat(len);
        assert_eq!(str_bytes(&s), expected + len, "str len {len}");
    }
}

fn check_row_shape(bytes: &[u8]) {
    let mut fast = super::Reader::new(bytes);
    let mut general = super::Reader::new(bytes);
    assert_eq!(
        super::read_row_shape(&mut fast),
        super::read_other_row_shape(&mut general),
        "{bytes:x?}"
    );
    assert_eq!(fast.at(), general.at(), "{bytes:x?}");
}

#[test]
fn row_rect_headers_match_the_field_readers_at_each_integer_width() {
    check_row_shape(&[0x92, 0x80, 0x92, 2]);
    for row in [0, 127, 128, 255, 256, 65_535, 65_536, u32::MAX] {
        let mut writer = super::Writer::new();
        writer.array(2);
        writer.uint(u64::from(row));
        writer.raw(&[0x92, 2]);
        let header = writer.finish().unwrap();
        let mut reader = super::Reader::new(&header);
        assert_eq!(reader.row_rect_header(2), usize::try_from(row).ok());
        reader.end().unwrap();

        let mut bytes = header.clone();
        bytes.push(0x94);
        bytes.extend([0xca, 0x3f, 0x80, 0, 0].repeat(4));
        for end in 0..=bytes.len() {
            check_row_shape(&bytes[..end]);
        }
        for i in 0..header.len() {
            let mut malformed = bytes.clone();
            malformed[i] = 0xc1;
            check_row_shape(&malformed);
        }
        let mut wrong_tag = super::Reader::new(&bytes);
        assert_eq!(wrong_tag.row_rect_header(1), None);
        assert_eq!(wrong_tag.at(), 0);
    }
}

#[test]
fn alternate_row_rect_encodings_keep_their_values_and_nan_bits() {
    for header in [
        &[0x92, 7, 0x92, 2][..],
        &[0xdc, 0, 2, 0xd0, 7, 0x92, 2],
        &[0x92, 0xcf, 0, 0, 0, 0, 0, 0, 0, 7, 0x92, 2],
        &[0x92, 7, 0xdd, 0, 0, 0, 2, 0xcc, 2],
    ] {
        let mut bytes = header.to_vec();
        bytes.extend([0x94, 0xca, 0x7f, 0x80, 0, 1]);
        bytes.extend([0xca, 0, 0, 0, 0].repeat(3));
        let mut reader = super::Reader::new(&bytes);
        let shape = super::read_row_shape(&mut reader).unwrap();
        assert_eq!(shape.row, 7);
        let Shape::Rect(rect) = shape.shape else {
            panic!("expected a rectangle for {header:x?}");
        };
        assert_eq!(rect.x.to_bits(), f32::NAN.to_bits());
        reader.end().unwrap();
    }
}
