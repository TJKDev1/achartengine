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
