use achart_abi::{
    Request, Response, Settings, SettingsCodec, encode_bind, encode_create, encode_draw_series,
    encode_feed, encode_init_catalog, encode_init_palette, encode_outputs_for,
};
use achart_core::settings::StaticSettingsSchema;
use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Dataset, Schema, Timestamp,
};
use achart_draw::Point;
use achart_series::{Bound, Drawn, Line, Series, SeriesError};
use achart_view::{Frame, LinearScale, Span, TimeScale, XScale, YScale};

use super::{SeriesInputs, answer_series};

fn frame() -> Frame {
    Frame {
        x: XScale::Time(TimeScale::new(Timestamp(0), Timestamp(4), Span::new(0.0, 100.0)).unwrap()),
        y: YScale::Linear(LinearScale::new(Span::new(0.0, 10.0), Span::new(50.0, 0.0)).unwrap()),
    }
}

fn closes(from: i64, values: &[f64]) -> Dataset {
    let times = (from..).take(values.len()).map(Timestamp).collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(values.to_vec())),
        ],
        Some("time"),
    )
    .unwrap()
}

fn settings() -> Vec<u8> {
    Line::SETTINGS.defaults().encode().unwrap()
}

fn answer(series: &dyn Series, inputs: &mut SeriesInputs, request: &[u8]) -> Response {
    Response::decode(&answer_series(series, inputs, request)).unwrap()
}

fn error(message: &str) -> Response {
    Response::Error(message.into())
}

/// A series that reads as many inputs as its `inputs` setting says, and draws nothing.
struct Inputs;

impl Series for Inputs {
    fn settings(&self) -> StaticSettingsSchema {
        StaticSettingsSchema::EMPTY
    }

    fn bind(&self, settings: &Settings) -> Result<Bound, SeriesError> {
        let count = usize::try_from(settings.int("inputs")?).unwrap();
        let schema = Schema {
            columns: vec![ColumnSpec::new("close", ColumnType::F64)],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        };
        Ok(Bound {
            inputs: vec![schema; count],
            ..Bound::default()
        })
    }

    fn draw(
        &self,
        _settings: &Settings,
        _inputs: &[&Dataset],
        _frame: &Frame,
    ) -> Result<Drawn, SeriesError> {
        Ok(Drawn::default())
    }
}

fn bind_inputs(inputs: &mut SeriesInputs, count: i64) {
    let settings = Settings::new().with("inputs", count).encode().unwrap();
    let response = answer(&Inputs, inputs, &encode_bind(&settings).unwrap());
    assert!(matches!(response, Response::Bound(_)), "{response:?}");
}

#[test]
fn bind_feed_and_draw_answer_as_the_series_does() {
    let mut inputs = SeriesInputs::new();
    let settings = settings();
    let decoded = Settings::decode(&settings).unwrap();
    assert_eq!(
        answer(&Line, &mut inputs, &encode_bind(&settings).unwrap()),
        Response::Bound(Line.bind(&decoded).unwrap()),
        "bind"
    );

    let changes = [
        Change::Reset(closes(0, &[1.0, 2.0])),
        Change::Append(closes(2, &[3.0, 4.0])),
        Change::UpdateLast(closes(3, &[5.0])),
    ];
    assert_eq!(
        answer(&Line, &mut inputs, &encode_feed(&[&changes]).unwrap()),
        Response::Fed,
        "feed"
    );
    let rows = closes(0, &[1.0, 2.0, 3.0, 5.0]);
    assert_eq!(inputs.get(0), Some(&rows), "the copy");

    assert_eq!(
        answer(
            &Line,
            &mut inputs,
            &encode_draw_series(&settings, &frame()).unwrap()
        ),
        Response::SeriesDrawn(Line.draw(&decoded, &[&rows], &frame()).unwrap()),
        "draw"
    );
}

#[test]
fn a_bind_keeps_a_copy_for_each_input_it_reads() {
    let mut inputs = SeriesInputs::new();
    assert_eq!(inputs.get(0), None, "nothing before a bind");
    bind_inputs(&mut inputs, 2);
    let reset = [Change::Reset(closes(0, &[1.0]))];
    let feed = encode_feed(&[&reset[..], &reset[..]]).unwrap();
    assert_eq!(answer(&Inputs, &mut inputs, &feed), Response::Fed);
    bind_inputs(&mut inputs, 3);
    assert_eq!(inputs.get(1), Some(&closes(0, &[1.0])), "kept");
    assert_eq!(inputs.get(2), None, "a new input");
    bind_inputs(&mut inputs, 1);
    assert_eq!(inputs.get(0), Some(&closes(0, &[1.0])), "kept");
    assert_eq!(inputs.get(1), None, "dropped");
    let feed = encode_feed(&[&reset[..], &reset[..]]).unwrap();
    assert_eq!(
        answer(&Inputs, &mut inputs, &feed),
        error("the series reads 1 inputs, but the Feed has changes for 2"),
        "a feed for the inputs before"
    );
}

#[test]
fn a_feed_starts_each_copy_with_a_reset() {
    let mut inputs = SeriesInputs::new();
    bind_inputs(&mut inputs, 1);
    let append = [Change::Append(closes(0, &[1.0]))];
    assert_eq!(
        answer(&Inputs, &mut inputs, &encode_feed(&[&append]).unwrap()),
        error("input 0: the first change must be a reset")
    );
}

#[test]
fn a_draw_needs_a_copy_of_every_input() {
    let mut inputs = SeriesInputs::new();
    bind_inputs(&mut inputs, 2);
    let reset = [Change::Reset(closes(0, &[1.0]))];
    let feed = encode_feed(&[&reset[..], &[]]).unwrap();
    assert_eq!(answer(&Inputs, &mut inputs, &feed), Response::Fed);
    let draw = encode_draw_series(&settings(), &frame()).unwrap();
    assert_eq!(
        answer(&Inputs, &mut inputs, &draw),
        error("input 1 has had no reset")
    );
}

#[test]
fn errors_answer_with_their_message() {
    let mut inputs = SeriesInputs::new();
    let no_column = Settings::new().encode().unwrap();
    assert_eq!(
        answer(&Line, &mut inputs, &encode_bind(&no_column).unwrap()),
        error("the setting `column` is missing"),
        "a series' error"
    );
    assert!(
        matches!(
            answer(&Line, &mut inputs, &encode_bind(&[0xc1]).unwrap()),
            Response::Error(message) if message.starts_with("couldn't decode the settings: ")
        ),
        "settings that don't decode"
    );
    assert!(
        matches!(
            answer(&Line, &mut inputs, &[0xc1]),
            Response::Error(message) if message.starts_with("couldn't decode the request: ")
        ),
        "a request that doesn't decode"
    );
    let rows = [Change::Reset(closes(0, &[1.0]))];
    bind_inputs(&mut inputs, 1);
    assert_eq!(
        answer(&Line, &mut inputs, &encode_feed(&[&rows]).unwrap()),
        Response::Fed
    );
    let draw = encode_draw_series(&no_column, &frame()).unwrap();
    assert_eq!(
        answer(&Line, &mut inputs, &draw),
        error("the setting `column` is missing"),
        "a draw's error"
    );
}

#[test]
fn a_series_answers_no_other_request() {
    let refused = error("a series plugin answers only Bind, Feed and Draw series");
    let mut inputs = SeriesInputs::new();
    for request in [
        encode_create(Point::new(1.0, 2.0), &frame()).unwrap(),
        encode_outputs_for(&[]).unwrap(),
        encode_init_catalog(&[]).unwrap(),
        encode_init_palette(&[]).unwrap(),
        Request::Init {
            abi_version: 11,
            settings: Vec::new(),
            orders: None,
        }
        .encode()
        .unwrap(),
    ] {
        assert_eq!(answer(&Line, &mut inputs, &request), refused);
    }
}

fn synthetic_closes(from: i64, count: usize, bias: f64) -> Dataset {
    let vals: Vec<f64> = (0..count)
        .map(|i| bias + f64::from(u32::try_from((i * 11) % 23 + 1).unwrap()))
        .collect();
    closes(from, &vals)
}

fn multi_block_edits() -> (Dataset, Vec<Change>) {
    use achart_core::BLOCK_SIZE;

    let initial = synthetic_closes(1_000, BLOCK_SIZE * 2 + 5, 10.0);
    let mut native = initial.clone();
    let append_at = 1_000 + i64::try_from(initial.row_count()).unwrap();
    let append_rows = synthetic_closes(append_at, BLOCK_SIZE + 3, 20.0);
    let last_t = append_at + i64::try_from(append_rows.row_count() - 1).unwrap();
    let changes = vec![
        Change::Reset(initial.clone()),
        Change::Append(append_rows),
        Change::UpdateLast(synthetic_closes(last_t, 1, 85.0)),
        Change::Revise {
            rows: BLOCK_SIZE - 2..BLOCK_SIZE + 3,
            with: synthetic_closes(1_000 + i64::try_from(BLOCK_SIZE - 2).unwrap(), 5, 40.0),
        },
        Change::Revise {
            rows: 0..0,
            with: synthetic_closes(500, 40, 5.0),
        },
        Change::Revise {
            rows: 20..80,
            with: initial.copy_rows(0..0).unwrap(),
        },
    ];
    for change in &changes {
        change.apply(&mut native).unwrap();
    }
    (native, changes)
}

#[test]
fn multi_block_plugin_series_stays_bit_identical_through_feed_edits() {
    use achart_view::LogScale;

    let mut inputs = SeriesInputs::new();
    let encoded_settings = settings();
    let decoded = Settings::decode(&encoded_settings).unwrap();
    assert!(
        matches!(
            answer(&Line, &mut inputs, &encode_bind(&encoded_settings).unwrap()),
            Response::Bound(_)
        ),
        "bind line plugin"
    );
    let (native, changes) = multi_block_edits();
    assert_eq!(
        answer(&Line, &mut inputs, &encode_feed(&[&changes]).unwrap()),
        Response::Fed,
        "feed all edits into plugin copy"
    );
    assert_eq!(
        inputs.get(0),
        Some(&native),
        "plugin copy equals native dataset"
    );

    let x = XScale::Time(
        TimeScale::new(Timestamp(500), Timestamp(1_300), Span::new(0.0, 5.0)).unwrap(),
    );
    let frames = [
        (
            "linear",
            Frame {
                x: x.clone(),
                y: YScale::Linear(
                    LinearScale::new(Span::new(0.0, 120.0), Span::new(100.0, 0.0)).unwrap(),
                ),
            },
        ),
        (
            "log",
            Frame {
                x,
                y: YScale::Log(
                    LogScale::new(Span::new(1.0, 120.0), Span::new(100.0, 0.0)).unwrap(),
                ),
            },
        ),
    ];
    for (name, f) in &frames {
        let plugin_bytes = answer_series(
            &Line,
            &mut inputs,
            &encode_draw_series(&encoded_settings, f).unwrap(),
        );
        let native_bytes = Response::SeriesDrawn(Line.draw(&decoded, &[&native], f).unwrap())
            .encode()
            .unwrap();
        assert_eq!(
            plugin_bytes, native_bytes,
            "{name}: plugin Drawn bytes match native"
        );
    }
}
