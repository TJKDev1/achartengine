use achart_abi::manifest::Role;
use achart_abi::{
    ErrorKind, HostError, HostResponse, Response, encode_bind, encode_draw_series, encode_feed,
};
use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Dataset, Schema, SchemaMismatch,
    SeriesId, Timestamp,
};
use achart_draw::Rect;
use achart_series::{Bound, Drawn, RowShape, Unfit};
use achart_tools::Frame;
use achart_view::{LinearScale, Shape, Span, TimeScale, XScale, YScale};
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

use super::{Binding, MAX_RESET_FEED_BYTES, NoHostCalls, PluginSeries, SeriesCallError};
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{Limits, NodeLink, Plugin, PluginError, PluginNode, Region, copy_in, copy_out};

/// Fuel for each call. A call costs three: `alloc`, `call` and `free`.
const FUEL: u64 = 3;

type TestSeries = PluginSeries<TestPlugin<NoHostCalls>>;

const SETTINGS: &[u8] = &[0x81, 0xa1, b'c', 1];

fn frame() -> Frame {
    Frame {
        x: XScale::Time(
            TimeScale::new(Timestamp(0), Timestamp(10), Span::new(0.0, 100.0)).unwrap(),
        ),
        y: YScale::Linear(LinearScale::new(Span::new(0.0, 1.0), Span::new(10.0, 0.0)).unwrap()),
    }
}

fn schema(columns: &[&str]) -> Schema {
    Schema {
        columns: columns
            .iter()
            .map(|&name| ColumnSpec::new(name, ColumnType::F64))
            .collect(),
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

/// What a line of `close` binds.
fn bound(columns: &[&str]) -> Bound {
    Bound {
        inputs: vec![schema(columns)],
        ..Bound::default()
    }
}

/// Bars from time `from`, one per value, with `open` and `close` both `values`.
fn bars(from: i64, values: &[f64]) -> Dataset {
    let times = (from..).take(values.len()).map(Timestamp).collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("open", ColumnValues::F64(values.to_vec())),
            Column::new("close", ColumnValues::F64(values.to_vec())),
        ],
        Some("time"),
    )
    .unwrap()
}

/// `bars` with only the time and `close`.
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

fn shape(row: usize) -> RowShape {
    RowShape {
        row,
        shape: Shape::Rect(Rect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        }),
    }
}

fn drawn(rows: &[usize]) -> Drawn {
    Drawn {
        commands: Vec::new(),
        shapes: rows.iter().map(|&row| shape(row)).collect(),
    }
}

/// A series whose plugin answers with `responses`, in order.
fn series_answering(responses: &[Response], fuel: u64) -> TestSeries {
    let limits = Limits {
        fuel: 100,
        memory_bytes: 1 << 17,
        deadline_ticks: None,
    };
    let mut series =
        PluginSeries::start_with_limits(&TestRuntime, &(), limits, "example.line", fuel).unwrap();
    series.plugin.responses = responses.iter().map(|r| r.encode().unwrap()).collect();
    series
}

fn requests(series: &TestSeries) -> Vec<Vec<u8>> {
    series.plugin.requests.clone()
}

/// A series bound to read `close`, whose outputs fit.
fn bound_series(responses: &[Response]) -> TestSeries {
    let mut all = vec![Response::Bound(bound(&["close"]))];
    all.extend_from_slice(responses);
    let mut series = series_answering(&all, FUEL);
    let binding = series.bind(SETTINGS, &[schema(&["open", "close"])]);
    assert_eq!(
        binding,
        Ok(Binding {
            new_inputs: true,
            outputs_fit: Ok(())
        }),
        "the first bind"
    );
    series
}

#[test]
fn the_series_is_named_by_the_kind_the_app_gave_it() {
    let series = series_answering(&[], FUEL);
    assert_eq!(series.kind(), "example.line");
    assert_eq!(series.bound(), None, "nothing is bound before Bind");
    assert!(requests(&series).is_empty(), "starting sends nothing");
}

#[test]
fn each_call_sends_its_request_and_returns_the_answer() {
    let mut series = bound_series(&[Response::Fed, Response::SeriesDrawn(drawn(&[0]))]);
    assert_eq!(
        series.bound(),
        Some(&bound(&["close"])),
        "what Bind returned"
    );
    let reset = vec![Change::Reset(closes(0, &[1.0]))];
    assert_eq!(series.feed(core::slice::from_ref(&reset)), Ok(()), "feed");
    assert_eq!(series.draw(SETTINGS, &frame()), Ok(drawn(&[0])), "draw");
    assert_eq!(
        requests(&series),
        [
            encode_bind(SETTINGS).unwrap(),
            encode_feed(&[reset]).unwrap(),
            encode_draw_series(SETTINGS, &frame()).unwrap(),
        ],
        "the requests"
    );
}

#[test]
fn a_bind_says_whether_the_inputs_changed() {
    let mut series = bound_series(&[
        Response::Bound(bound(&["close"])),
        Response::Bound(bound(&["open"])),
    ]);
    let outputs = [schema(&["open", "close"])];
    assert_eq!(
        series.bind(SETTINGS, &outputs),
        Ok(Binding {
            new_inputs: false,
            outputs_fit: Ok(())
        }),
        "the same inputs"
    );
    assert_eq!(
        series.bind(SETTINGS, &outputs),
        Ok(Binding {
            new_inputs: true,
            outputs_fit: Ok(())
        }),
        "another column"
    );
}

#[test]
fn a_series_whose_outputs_dont_fit_isnt_drawn_until_they_do() {
    let mut series = series_answering(
        &[
            Response::Bound(bound(&["close"])),
            Response::SeriesDrawn(drawn(&[])),
        ],
        FUEL,
    );
    let unfit = Unfit::Input {
        input: 0,
        mismatch: SchemaMismatch::MissingColumn {
            column: "close".into(),
        },
    };
    let binding = series.bind(SETTINGS, &[schema(&["open"])]);
    assert_eq!(
        binding.map(|binding| binding.outputs_fit),
        Ok(Err(unfit.clone())),
        "Bind checks the outputs"
    );
    assert_eq!(
        series.draw(SETTINGS, &frame()),
        Err(SeriesCallError::Unfit(unfit.clone())),
        "no draw"
    );
    assert_eq!(
        requests(&series).len(),
        1,
        "the plugin wasn't asked to draw"
    );
    assert_eq!(
        series.check(&[schema(&["open"]), schema(&["close"])]),
        Err(Unfit::Inputs {
            reads: 1,
            outputs: 2
        }),
        "an edit binds two outputs"
    );
    assert_eq!(series.check(&[schema(&["close"])]), Ok(()), "an edit");
    assert_eq!(series.draw(SETTINGS, &frame()), Ok(drawn(&[])), "drawn");
}

#[test]
fn every_output_fits_a_series_with_nothing_bound() {
    let mut series = series_answering(&[], FUEL);
    assert_eq!(series.check(&[]), Ok(()));
    assert_eq!(
        series.draw(SETTINGS, &frame()),
        Err(SeriesCallError::Unbound),
        "but it can't draw"
    );
    assert_eq!(
        series.feed(&[Vec::new()]),
        Err(SeriesCallError::Unbound),
        "or be fed"
    );
    assert!(requests(&series).is_empty(), "the plugin wasn't asked");
}

#[test]
fn a_failed_bind_leaves_nothing_bound() {
    let mut series = bound_series(&[Response::Error("no such column".into())]);
    assert_eq!(
        series.bind(SETTINGS, &[schema(&["close"])]),
        Err(SeriesCallError::Plugin("no such column".into()))
    );
    assert_eq!(series.bound(), None, "nothing bound");
    assert_eq!(
        series.draw(SETTINGS, &frame()),
        Err(SeriesCallError::Unbound),
        "nothing to draw"
    );
}

#[test]
fn a_feed_carries_the_key_and_the_columns_bind_declared() {
    let mut series = bound_series(&[Response::Fed, Response::Fed]);
    let changes = vec![
        Change::Reset(bars(0, &[1.0, 2.0])),
        Change::Append(bars(2, &[3.0])),
        Change::UpdateLast(bars(2, &[4.0])),
        Change::Revise {
            rows: 0..1,
            with: bars(0, &[5.0]),
        },
    ];
    let reset = vec![Change::Reset(closes(0, &[1.0, 2.0]))];
    let trailing = vec![
        Change::Append(closes(2, &[3.0])),
        Change::UpdateLast(closes(2, &[4.0])),
        Change::Revise {
            rows: 0..1,
            with: closes(0, &[5.0]),
        },
    ];
    assert_eq!(series.feed(&[changes]), Ok(()));
    assert_eq!(
        &requests(&series)[1..],
        [
            encode_feed(&[reset]).unwrap(),
            encode_feed(&[trailing]).unwrap(),
        ],
        "only time and close cross"
    );
}

#[test]
fn a_feed_without_changes_sends_nothing() {
    let mut series = bound_series(&[]);
    assert_eq!(series.feed(&[Vec::new()]), Ok(()));
    assert_eq!(requests(&series).len(), 1, "only the bind");
}

#[test]
fn a_feed_has_one_list_per_input() {
    let mut series = bound_series(&[]);
    assert_eq!(
        series.feed(&[Vec::new(), Vec::new()]),
        Err(SeriesCallError::Lists { reads: 1, fed: 2 })
    );
    assert_eq!(
        series.feed(&[]),
        Err(SeriesCallError::Lists { reads: 1, fed: 0 })
    );
}

#[test]
fn shapes_past_the_main_inputs_rows_are_dropped() {
    let every = [0, 2, 3, 4, 5, 9];
    let mut series = bound_series(&[
        Response::SeriesDrawn(drawn(&every)),
        Response::Fed,
        Response::SeriesDrawn(drawn(&every)),
        Response::Fed,
        Response::SeriesDrawn(drawn(&every)),
        Response::Error("the first change must be a reset".into()),
        Response::SeriesDrawn(drawn(&every)),
    ]);
    let draw = |series: &mut TestSeries| series.draw(SETTINGS, &frame()).map(|d| d.shapes);
    assert_eq!(draw(&mut series), Ok(Vec::new()), "nothing fed");

    let reset = Change::Reset(closes(0, &[1.0, 2.0, 3.0]));
    assert_eq!(series.feed(&[vec![reset]]), Ok(()));
    assert_eq!(draw(&mut series), Ok(vec![shape(0), shape(2)]), "3 rows");

    // 3 rows, 2 appended, the last updated, rows 1 and 2 revised into 1: 4 rows.
    let more = vec![
        Change::Append(closes(3, &[4.0, 5.0])),
        Change::UpdateLast(closes(4, &[6.0])),
        Change::Revise {
            rows: 1..3,
            with: closes(1, &[7.0]),
        },
    ];
    assert_eq!(series.feed(&[more]), Ok(()));
    assert_eq!(
        draw(&mut series),
        Ok(vec![shape(0), shape(2), shape(3)]),
        "4 rows"
    );

    let more = vec![Change::Append(closes(9, &[8.0]))];
    assert_eq!(
        series.feed(&[more]),
        Err(SeriesCallError::Plugin(
            "the first change must be a reset".into()
        ))
    );
    assert_eq!(
        draw(&mut series),
        Ok(Vec::new()),
        "after a failed feed, the copies are unknown"
    );
}

#[test]
fn a_plugins_error_and_an_answer_that_doesnt_decode_fail_only_that_call() {
    let mut series = bound_series(&[
        Response::Error("bad frame".into()),
        Response::Fed,
        Response::Bound(bound(&["close"])),
        Response::SeriesDrawn(drawn(&[])),
    ]);
    series.plugin.responses.insert(1, vec![0x91, 0xff]);
    assert_eq!(
        series.draw(SETTINGS, &frame()),
        Err(SeriesCallError::Plugin("bad frame".into())),
        "the plugin's error"
    );
    assert!(
        matches!(
            series.draw(SETTINGS, &frame()),
            Err(SeriesCallError::Answer(message))
                if message.starts_with("couldn't decode the plugin's answer: ")
        ),
        "bytes that don't decode"
    );
    assert_eq!(
        series.draw(SETTINGS, &frame()),
        Err(SeriesCallError::Answer(
            "the plugin answered Draw series with fed".into()
        )),
        "the wrong answer to a draw"
    );
    assert_eq!(
        series.feed(&[vec![Change::Reset(closes(0, &[1.0]))]]),
        Err(SeriesCallError::Answer(
            "the plugin answered Feed with what a series binds".into()
        )),
        "the wrong answer to a feed"
    );
    assert_eq!(
        series.bind(SETTINGS, &[schema(&["close"])]),
        Err(SeriesCallError::Answer(
            "the plugin answered Bind with a series' draw commands".into()
        )),
        "the wrong answer to a bind"
    );
}

#[test]
fn a_failed_call_fails_every_later_one() {
    // No answer left: the test plugin traps.
    let mut series = bound_series(&[]);
    let trapped = SeriesCallError::Failed(PluginError::Trap("no response left".into()));
    assert_eq!(series.draw(SETTINGS, &frame()), Err(trapped.clone()));
    series.plugin.responses = vec![Response::Fed.encode().unwrap()].into();
    let reset = vec![Change::Reset(closes(0, &[1.0]))];
    assert_eq!(series.feed(&[reset]), Err(trapped.clone()), "feed");
    assert_eq!(
        series.bind(SETTINGS, &[schema(&["close"])]),
        Err(trapped),
        "bind"
    );
    assert_eq!(requests(&series).len(), 2, "the plugin wasn't asked again");
}

#[test]
fn each_call_starts_with_the_same_fuel() {
    let mut series = series_answering(
        &[
            Response::Bound(bound(&["close"])),
            Response::SeriesDrawn(drawn(&[])),
            Response::SeriesDrawn(drawn(&[])),
        ],
        FUEL,
    );
    let outputs = [schema(&["close"])];
    assert!(series.bind(SETTINGS, &outputs).is_ok(), "the bind");
    assert!(series.draw(SETTINGS, &frame()).is_ok(), "a draw");
    assert!(series.draw(SETTINGS, &frame()).is_ok(), "another draw");
    assert_eq!(series.plugin.fuel(), Ok(0), "each used the whole tank");

    let mut starved = series_answering(&[Response::Bound(bound(&["close"]))], FUEL - 1);
    assert_eq!(
        starved.bind(SETTINGS, &outputs),
        Err(SeriesCallError::Failed(PluginError::OutOfFuel)),
        "a call that needs more"
    );
}

#[test]
fn the_host_refuses_every_call_a_series_makes() {
    let mut series = series_answering(&[], FUEL);
    let plugin: &mut dyn Plugin = &mut series.plugin;
    let request = copy_in(plugin, b"any call").unwrap();
    let answer = plugin
        .call("ask_host", &[request.ptr.into(), request.len.into()])
        .unwrap();
    let answer = copy_out(plugin, Region::unpack(answer[0])).unwrap();
    let refusal = HostResponse::Error(HostError {
        kind: ErrorKind::Denied,
        message: "a series makes no host calls".into(),
    });
    assert_eq!(answer, refusal.encode().unwrap(), "a refusal");
    assert!(
        series.plugin.freed.contains(&request),
        "the host freed the request"
    );

    // An empty request, and one outside memory, have nothing to free.
    let freed = series.plugin.freed.len();
    let plugin: &mut dyn Plugin = &mut series.plugin;
    for (ptr, len) in [(8_u32, 0_u32), (u32::MAX - 1, 4)] {
        let answer = plugin.call("ask_host", &[ptr.into(), len.into()]).unwrap();
        let answer = copy_out(plugin, Region::unpack(answer[0])).unwrap();
        assert_eq!(answer, refusal.encode().unwrap(), "{len} bytes at {ptr}");
    }
    // `copy_out` freed each answer.
    assert_eq!(series.plugin.freed.len(), freed + 2, "only the answers");
}

#[test]
fn errors_read_as_sentences() {
    let cases = [
        (SeriesCallError::Plugin("bad".into()), "bad"),
        (SeriesCallError::Answer("odd".into()), "odd"),
        (
            SeriesCallError::Failed(PluginError::OutOfFuel),
            "plugin ran out of fuel",
        ),
        (
            SeriesCallError::TooLarge,
            "the request is too large for the ABI",
        ),
        (
            SeriesCallError::ResetTooLarge(MAX_RESET_FEED_BYTES + 1),
            "a reset chunk takes 1048577 bytes, more than the 1048576 a Feed may carry",
        ),
        (
            SeriesCallError::ReloadLimit,
            "the series failed again after 3 reloads; reload it to try again",
        ),
        (
            SeriesCallError::NoSuchSeries(SeriesId(7)),
            "the graph has no series 7",
        ),
        (SeriesCallError::Unbound, "the series isn't bound"),
        (
            SeriesCallError::Unfit(Unfit::Inputs {
                reads: 1,
                outputs: 0,
            }),
            "the series reads 1 input, but 0 outputs are bound to it",
        ),
        (
            SeriesCallError::Lists { reads: 2, fed: 1 },
            "the series reads 2 inputs, but the Feed had changes for 1",
        ),
        (
            SeriesCallError::Lists { reads: 1, fed: 2 },
            "the series reads 1 input, but the Feed had changes for 2",
        ),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message, "{error:?}");
    }
}

#[test]
fn a_series_plugin_isnt_a_node() {
    let plugin = TestPlugin::new();
    let error = PluginNode::new(plugin, Role::Series, b"", FUEL, NodeLink::default()).unwrap_err();
    assert_eq!(
        error.message,
        "a series plugin isn't a node; run it as a series"
    );
}

#[test]
fn a_feed_with_changes_on_any_input_is_sent() {
    let two = Bound {
        inputs: vec![schema(&["close"]), schema(&["close"])],
        ..Bound::default()
    };
    let mut series = series_answering(&[Response::Bound(two), Response::Fed], FUEL);
    let outputs = [schema(&["close"]), schema(&["close"])];
    assert!(series.bind(SETTINGS, &outputs).is_ok(), "the bind");
    let changes = [vec![Change::Reset(closes(0, &[1.0]))], Vec::new()];
    assert_eq!(series.feed(&changes), Ok(()));
    assert_eq!(
        requests(&series).last(),
        Some(&encode_feed(&changes).unwrap()),
        "the reset on the first input crosses"
    );
}
