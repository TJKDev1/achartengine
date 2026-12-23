use achart_abi::{Request, Response, encode_feed};
use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Graph, Input, Node,
    NodeDescription, NodeError, OutputPort, Schema, Series, SeriesId, StrValues, Timestamp,
};
use achart_draw::Rect;
use achart_series::{Bound, Drawn, RowShape, Unfit};
use achart_tools::Frame;
use achart_view::{LinearScale, Shape, Span, TimeScale, XScale, YScale};
use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::{
    DEFAULT_SERIES_MEMORY_BYTES, MAX_RESET_FEED_BYTES, MAX_SERIES_RELOADS, NoHostCalls,
    PluginSeries, SeriesCallError,
};
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{HostCall, Limits, Logs, PluginError, Runtime};

/// Fuel for one call (`alloc`, `call`, `free`).
const FUEL: u64 = 3;

const SETTINGS: &[u8] = &[0x81, 0xa1, b'c', 1];

type TestSeries = PluginSeries<TestPlugin<NoHostCalls>>;

fn frame() -> Frame {
    Frame {
        x: XScale::Time(
            TimeScale::new(Timestamp(0), Timestamp(10), Span::new(0.0, 100.0)).unwrap(),
        ),
        y: YScale::Linear(LinearScale::new(Span::new(0.0, 1.0), Span::new(10.0, 0.0)).unwrap()),
    }
}

fn f64_schema(columns: &[&str]) -> Schema {
    Schema {
        columns: columns
            .iter()
            .map(|&name| ColumnSpec::new(name, ColumnType::F64))
            .collect(),
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

fn str_schema(column: &str) -> Schema {
    Schema {
        columns: vec![ColumnSpec::new(column, ColumnType::Str)],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

fn bound_of(inputs: Vec<Schema>) -> Bound {
    Bound {
        inputs,
        ..Bound::default()
    }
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

fn str_dataset(items: &[String]) -> Dataset {
    let times = (0..items.len())
        .map(|row| Timestamp(i64::try_from(row).unwrap()))
        .collect();
    let refs: Vec<&str> = items.iter().map(String::as_str).collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new(
                "label",
                ColumnValues::Str(StrValues::from_strs(refs).unwrap()),
            ),
        ],
        Some("time"),
    )
    .unwrap()
}

/// Dataset of `count` rows keyed by timestamp, with a `Str` column of distinct `bytes_each`-byte
/// strings.
fn str_rows(count: usize, bytes_each: usize) -> Dataset {
    let entries: Vec<String> = (0..count)
        .map(|row| {
            let prefix = format!("r{row:06}-");
            let pad = bytes_each.saturating_sub(prefix.len());
            format!("{prefix}{}", "x".repeat(pad))
        })
        .collect();
    str_dataset(&entries)
}

/// Dataset of `count` numeric rows with `time` and `close`.
fn numeric_rows(from: i64, count: usize) -> Dataset {
    let end = from + i64::try_from(count).unwrap();
    let times = (from..end).map(Timestamp).collect();
    let closes = (from..end)
        .map(|time| f64::from(i32::try_from(time).unwrap()))
        .collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(closes)),
        ],
        Some("time"),
    )
    .unwrap()
}

/// Decodes every `Request::Feed` from `requests`, returning its encoded length and changes.
fn decoded_feeds(requests: &[Vec<u8>]) -> Vec<(usize, Vec<Vec<Change>>)> {
    requests
        .iter()
        .filter_map(|bytes| match Request::decode(bytes).unwrap() {
            Request::Feed { inputs } => Some((bytes.len(), inputs)),
            Request::Bind { .. }
            | Request::DrawSeries { .. }
            | Request::Init { .. }
            | Request::Update { .. }
            | Request::OutputsFor { .. }
            | Request::Create { .. }
            | Request::Drag { .. }
            | Request::Draw { .. }
            | Request::InitCatalog { .. }
            | Request::InitPalette { .. }
            | Request::InitQuotes { .. } => None,
        })
        .collect()
}

/// Applies every change in `feeds` for `input` to rebuild the plugin's copy of that input.
fn apply_feeds(feeds: &[(usize, Vec<Vec<Change>>)], input: usize) -> Dataset {
    let mut copy: Option<Dataset> = None;
    for (_, inputs) in feeds {
        for change in &inputs[input] {
            match (&mut copy, change) {
                (_, Change::Reset(dataset)) => copy = Some(dataset.clone()),
                (Some(dataset), other) => other.apply(dataset).unwrap(),
                (None, other) => panic!("non-reset before reset: {other:?}"),
            }
        }
    }
    copy.expect("at least one reset crossed")
}

/// Verifies every chunk of a single-input chunked reset: first is `Reset`, rest are `Revise`s of
/// no rows at the end, each `<= MAX_RESET_FEED_BYTES`, and together they equal `expected`.
fn assert_valid_chunked_reset(feeds: &[(usize, Vec<Vec<Change>>)], expected: &Dataset) {
    let mut expected_start = 0usize;
    for (chunk_index, (byte_len, inputs)) in feeds.iter().enumerate() {
        assert!(
            *byte_len <= MAX_RESET_FEED_BYTES,
            "chunk {chunk_index} is {byte_len} bytes, over {MAX_RESET_FEED_BYTES}"
        );
        assert_eq!(inputs.len(), 1, "one input");
        assert_eq!(inputs[0].len(), 1, "one change per chunk");
        match &inputs[0][0] {
            Change::Reset(rows) => {
                assert_eq!(chunk_index, 0, "only the first chunk is a Reset");
                assert!(rows.row_count() > 0, "first chunk is non-empty");
                expected_start = rows.row_count();
            }
            Change::Revise { rows, with } => {
                assert!(chunk_index > 0, "later chunks are Revises");
                assert_eq!(
                    *rows,
                    expected_start..expected_start,
                    "chunk {chunk_index} revises no rows at the end"
                );
                assert!(with.row_count() > 0, "later chunk is non-empty");
                expected_start += with.row_count();
            }
            other @ (Change::Append(_) | Change::UpdateLast(_)) => {
                panic!("unexpected change in chunked reset: {other:?}");
            }
        }
    }
    assert_eq!(expected_start, expected.row_count(), "every row crossed");
    assert_eq!(
        apply_feeds(feeds, 0),
        *expected,
        "reconstructed dataset matches bit-for-bit"
    );
}

#[derive(Debug)]
struct ScriptedSource {
    schema: Schema,
    batches: VecDeque<Vec<Change>>,
}

impl ScriptedSource {
    fn new(schema: Schema, batches: Vec<Vec<Change>>) -> Self {
        Self {
            schema,
            batches: batches.into(),
        }
    }
}

impl Node for ScriptedSource {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![self.schema.clone()]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![self.batches.pop_front().unwrap_or_default()])
    }
}

fn add_source(graph: &mut Graph, schema: Schema, batches: Vec<Vec<Change>>) -> OutputPort {
    let node = graph.add_node(
        Box::new(ScriptedSource::new(schema, batches)),
        NodeDescription {
            kind: "test.source".into(),
            settings: Vec::new(),
            settings_version: 1,
        },
    );
    node.output(0)
}

fn add_series(graph: &mut Graph, inputs: Vec<OutputPort>) -> SeriesId {
    graph
        .add_series(Series {
            kind: "example.line".into(),
            settings_version: None,
            settings: SETTINGS.to_vec(),
            inputs,
            owner: None,
            placements: Vec::new(),
        })
        .unwrap()
}

enum ScriptedInstance {
    Ok(Vec<Vec<u8>>),
    Err(PluginError),
}

#[derive(Default)]
struct ScriptedRuntime {
    instances: RefCell<VecDeque<ScriptedInstance>>,
    limits_seen: RefCell<Vec<Limits>>,
}

impl ScriptedRuntime {
    fn push_responses(&self, responses: &[Response]) {
        let encoded = responses.iter().map(|r| r.encode().unwrap()).collect();
        self.instances
            .borrow_mut()
            .push_back(ScriptedInstance::Ok(encoded));
    }

    fn push_raw_responses(&self, responses: Vec<Vec<u8>>) {
        self.instances
            .borrow_mut()
            .push_back(ScriptedInstance::Ok(responses));
    }

    fn push_error(&self, error: PluginError) {
        self.instances
            .borrow_mut()
            .push_back(ScriptedInstance::Err(error));
    }

    fn instantiations(&self) -> usize {
        self.limits_seen.borrow().len()
    }
}

impl Runtime for ScriptedRuntime {
    type Module = ();
    type Plugin<H: HostCall + 'static> = TestPlugin<H>;

    fn load(&self, _wasm: &[u8]) -> Result<(), PluginError> {
        Ok(())
    }

    fn instantiate<H: HostCall + 'static>(
        &self,
        module: &(),
        limits: Limits,
        host: H,
    ) -> Result<TestPlugin<H>, PluginError> {
        self.limits_seen.borrow_mut().push(limits);
        let next = self
            .instances
            .borrow_mut()
            .pop_front()
            .expect("scripted runtime ran out of instances");
        match next {
            ScriptedInstance::Ok(responses) => {
                let mut plugin = TestRuntime.instantiate(module, limits, host)?;
                plugin.responses = responses.into();
                Ok(plugin)
            }
            ScriptedInstance::Err(error) => Err(error),
        }
    }
}

fn bound_series(inputs: &[Schema], responses: &[Response], fuel: u64) -> TestSeries {
    let mut series = PluginSeries::start(&TestRuntime, &(), "example.line", fuel).unwrap();
    let mut all = vec![Response::Bound(bound_of(inputs.to_vec()))];
    all.extend_from_slice(responses);
    series.plugin.responses = all.iter().map(|r| r.encode().unwrap()).collect();
    let binding = series.bind(SETTINGS, inputs).unwrap();
    assert_eq!(binding.outputs_fit, Ok(()));
    series
}

// --- Chunked resets ---

#[test]
fn large_reset_crosses_in_chunks_of_at_most_one_mib() {
    // 25 rows × ~110 KiB ≈ 2.75 MiB: splits into 3 chunks of <= 1 MiB.
    let dataset = str_rows(25, 110 * 1024);
    let mut series = bound_series(
        &[str_schema("label")],
        &[
            Response::Fed,
            Response::Fed,
            Response::Fed,
            Response::SeriesDrawn(drawn(&[0, 24, 25])),
        ],
        FUEL,
    );
    assert_eq!(series.feed(&[vec![Change::Reset(dataset.clone())]]), Ok(()));
    let feeds = decoded_feeds(&series.plugin.requests);
    assert_eq!(feeds.len(), 3, "2.75 MiB splits into three chunks");
    assert_valid_chunked_reset(&feeds, &dataset);
    // `FUEL` is 3 (the exact budget of one call), so passing proves each chunk got fresh fuel.
    assert_eq!(
        series.draw(SETTINGS, &frame()).map(|d| d.shapes),
        Ok(vec![shape(0), shape(24)]),
        "main_rows tracks all 25 rows after chunked reset"
    );
}

#[test]
fn reset_chunking_handles_power_of_two_and_non_power_of_two_counts() {
    for count in [8_usize, 6] {
        let dataset = numeric_rows(0, count);
        let mut series = bound_series(&[f64_schema(&["close"])], &[Response::Fed], FUEL);
        assert_eq!(series.feed(&[vec![Change::Reset(dataset.clone())]]), Ok(()));
        let feeds = decoded_feeds(&series.plugin.requests);
        assert_eq!(feeds.len(), 1, "{count} rows fit in one Feed");
        assert_eq!(apply_feeds(&feeds, 0), dataset);
    }
}

#[test]
fn reset_chunking_packs_exact_one_mib_chunks_in_both_search_phases() {
    // Phase 1 exact boundary: 1 row encoding to exactly MAX_RESET_FEED_BYTES.
    // Start above 65,535 bytes so the MessagePack `str32` header length stays fixed when padded.
    let base_len = 70_000;
    let probe_len = encode_feed(&[vec![Change::Reset(str_rows(1, base_len))]])
        .unwrap()
        .len();
    let exact_one = str_rows(1, base_len + (MAX_RESET_FEED_BYTES - probe_len));
    assert_eq!(
        encode_feed(&[vec![Change::Reset(exact_one.clone())]])
            .unwrap()
            .len(),
        MAX_RESET_FEED_BYTES
    );
    let mut series = bound_series(&[str_schema("label")], &[Response::Fed], FUEL);
    assert_eq!(
        series.feed(&[vec![Change::Reset(exact_one.clone())]]),
        Ok(())
    );
    let feeds = decoded_feeds(&series.plugin.requests);
    assert_eq!(feeds.len(), 1, "exact-cap single row crosses in one Feed");
    assert_eq!(feeds[0].0, MAX_RESET_FEED_BYTES);
    assert_eq!(apply_feeds(&feeds, 0), exact_one);

    // Phase 2 exact boundary: 8 rows whose first 6 rows (non-power-of-two) encode to exactly 1 MiB.
    let mut entries: Vec<String> = (0..8)
        .map(|row| format!("r{row:06}-{}", "a".repeat(160 * 1024 - 8)))
        .collect();
    let six_len = encode_feed(&[vec![Change::Reset(str_dataset(&entries[..6]))]])
        .unwrap()
        .len();
    entries[5].push_str(&"b".repeat(MAX_RESET_FEED_BYTES - six_len));
    let exact_six_prefix = str_dataset(&entries);
    assert_eq!(
        encode_feed(&[vec![Change::Reset(
            exact_six_prefix.copy_rows(0..6).unwrap()
        )]])
        .unwrap()
        .len(),
        MAX_RESET_FEED_BYTES
    );
    let mut series = bound_series(
        &[str_schema("label")],
        &[Response::Fed, Response::Fed],
        FUEL,
    );
    assert_eq!(
        series.feed(&[vec![Change::Reset(exact_six_prefix.clone())]]),
        Ok(())
    );
    let feeds = decoded_feeds(&series.plugin.requests);
    assert_eq!(feeds.len(), 2, "6 rows in chunk 0, 2 rows in chunk 1");
    assert_eq!(feeds[0].0, MAX_RESET_FEED_BYTES, "chunk 0 hits exact cap");
    assert_valid_chunked_reset(&feeds, &exact_six_prefix);
}

#[test]
fn single_row_over_one_mib_fails_cleanly_without_looping() {
    let huge = str_rows(1, MAX_RESET_FEED_BYTES + 64);
    let expected_bytes = encode_feed(&[vec![Change::Reset(huge.clone())]])
        .unwrap()
        .len();
    assert!(expected_bytes > MAX_RESET_FEED_BYTES);
    let mut series = bound_series(&[str_schema("label")], &[], FUEL);
    assert_eq!(
        series.feed(&[vec![Change::Reset(huge)]]),
        Err(SeriesCallError::ResetTooLarge(expected_bytes))
    );
    assert!(
        decoded_feeds(&series.plugin.requests).is_empty(),
        "no Feed sent when row 0 doesn't fit"
    );

    // Mid-dataset oversized row: rows 0..2 fit, row 2 alone exceeds 1 MiB.
    let mid_huge = str_dataset(&[
        "a".repeat(100),
        "b".repeat(100),
        "c".repeat(MAX_RESET_FEED_BYTES),
    ]);
    let expected_row2 = encode_feed(&[vec![Change::Revise {
        rows: 2..2,
        with: mid_huge.copy_rows(2..3).unwrap(),
    }]])
    .unwrap()
    .len();
    let mut series = bound_series(
        &[str_schema("label")],
        &[Response::Fed, Response::SeriesDrawn(drawn(&[0, 1]))],
        FUEL,
    );
    assert_eq!(
        series.feed(&[vec![Change::Reset(mid_huge)]]),
        Err(SeriesCallError::ResetTooLarge(expected_row2))
    );
    assert_eq!(
        series.draw(SETTINGS, &frame()).map(|d| d.shapes),
        Ok(Vec::new()),
        "failed chunk leaves main_rows at 0"
    );
}

#[test]
fn empty_dataset_reset_sends_one_empty_reset_and_checks_cap() {
    let empty = numeric_rows(0, 0);
    let mut series = bound_series(&[f64_schema(&["close"])], &[Response::Fed], FUEL);
    assert_eq!(series.feed(&[vec![Change::Reset(empty.clone())]]), Ok(()));
    let feeds = decoded_feeds(&series.plugin.requests);
    assert_eq!(feeds.len(), 1, "one empty reset Feed");
    assert_eq!(feeds[0].1, vec![vec![Change::Reset(empty)]]);

    // Empty dataset whose column name hits exact cap, and 1 byte over.
    let empty_with_col = |name: String| {
        Dataset::new(
            vec![
                Column::new("time", ColumnValues::Timestamp(Vec::new())),
                Column::new(name, ColumnValues::F64(Vec::new())),
            ],
            Some("time"),
        )
        .unwrap()
    };
    let base_name = 70_000;
    let probe_len = encode_feed(&[vec![Change::Reset(empty_with_col("a".repeat(base_name)))]])
        .unwrap()
        .len();
    let exact_name = "a".repeat(base_name + (MAX_RESET_FEED_BYTES - probe_len));
    let exact_empty = empty_with_col(exact_name.clone());
    assert_eq!(
        encode_feed(&[vec![Change::Reset(exact_empty.clone())]])
            .unwrap()
            .len(),
        MAX_RESET_FEED_BYTES
    );
    let mut series = bound_series(&[f64_schema(&[&exact_name])], &[Response::Fed], FUEL);
    assert_eq!(series.feed(&[vec![Change::Reset(exact_empty)]]), Ok(()));

    let too_long_name = format!("{exact_name}x");
    let over_empty = empty_with_col(too_long_name.clone());
    let mut series = bound_series(&[f64_schema(&[&too_long_name])], &[], FUEL);
    assert_eq!(
        series.feed(&[vec![Change::Reset(over_empty)]]),
        Err(SeriesCallError::ResetTooLarge(MAX_RESET_FEED_BYTES + 1))
    );
}

#[test]
fn projection_runs_before_chunking_and_multiple_inputs_chunk_independently() {
    let times = (0..10).map(Timestamp).collect();
    let closes = (0..10_u32).map(f64::from).collect();
    let big_extras: Vec<String> = (0..10)
        .map(|i| format!("e{i}-{}", "z".repeat(160 * 1024)))
        .collect();
    let extra_refs: Vec<&str> = big_extras.iter().map(String::as_str).collect();
    let wide = Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(closes)),
            Column::new(
                "extra",
                ColumnValues::Str(StrValues::from_strs(extra_refs).unwrap()),
            ),
        ],
        Some("time"),
    )
    .unwrap();
    let mut series = bound_series(&[f64_schema(&["close"])], &[Response::Fed], FUEL);
    assert_eq!(series.feed(&[vec![Change::Reset(wide)]]), Ok(()));
    assert_eq!(
        decoded_feeds(&series.plugin.requests).len(),
        1,
        "dropped column doesn't force chunking"
    );

    let first = str_rows(12, 120 * 1024);
    let second = str_rows(12, 120 * 1024);
    let mut series = bound_series(
        &[str_schema("label"), str_schema("label")],
        &[Response::Fed, Response::Fed, Response::Fed, Response::Fed],
        FUEL,
    );
    assert_eq!(
        series.feed(&[
            vec![Change::Reset(first.clone())],
            vec![Change::Reset(second.clone())],
        ]),
        Ok(())
    );
    let feeds = decoded_feeds(&series.plugin.requests);
    assert_eq!(feeds.len(), 4, "two chunks per input");
    for (byte_len, _) in &feeds {
        assert!(*byte_len <= MAX_RESET_FEED_BYTES, "chunk under cap");
    }
    assert_eq!(apply_feeds(&feeds, 0), first, "first input reconstructed");
    assert_eq!(apply_feeds(&feeds, 1), second, "second input reconstructed");
}

#[test]
fn non_reset_changes_before_and_after_a_reset_cross_in_order() {
    let mut series = bound_series(
        &[f64_schema(&["close"])],
        &[Response::Fed, Response::Fed, Response::Fed],
        FUEL,
    );
    let before = Change::Append(numeric_rows(0, 1));
    let reset = Change::Reset(numeric_rows(10, 2));
    let after = Change::Append(numeric_rows(12, 1));
    assert_eq!(
        series.feed(&[vec![before.clone(), reset.clone(), after.clone()]]),
        Ok(())
    );
    let feeds = decoded_feeds(&series.plugin.requests);
    assert_eq!(feeds.len(), 3, "before, reset, after");
    assert_eq!(feeds[0].1, vec![vec![before]]);
    assert_eq!(feeds[1].1, vec![vec![reset]]);
    assert_eq!(feeds[2].1, vec![vec![after]]);
}

#[test]
fn non_reset_changes_across_multiple_inputs_cross_in_one_feed() {
    let schema = f64_schema(&["close"]);
    let mut series = bound_series(&[schema.clone(), schema], &[Response::Fed], FUEL);
    let changes = [
        vec![Change::Append(numeric_rows(0, 1))],
        vec![Change::Append(numeric_rows(10, 1))],
    ];
    assert_eq!(series.feed(&changes), Ok(()));
    let feeds = decoded_feeds(&series.plugin.requests);
    assert_eq!(
        feeds.len(),
        1,
        "incremental changes across inputs stay in one Feed"
    );
    assert_eq!(feeds[0].1, changes);
}

// --- Failed Feed resets Graph series state ---

fn assert_failed_feed_resets_graph(name: &str, failing_response: Option<Vec<u8>>, fail_fuel: u64) {
    let schema = f64_schema(&["close"]);
    let mut graph = Graph::new();
    let out0 = add_source(
        &mut graph,
        schema.clone(),
        vec![
            vec![Change::Reset(numeric_rows(0, 2))],
            vec![Change::Append(numeric_rows(2, 1))],
        ],
    );
    let out1 = add_source(
        &mut graph,
        schema.clone(),
        vec![vec![Change::Reset(numeric_rows(10, 2))], Vec::new()],
    );
    graph.step(Timestamp(0)).unwrap();
    let id = add_series(&mut graph, vec![out0, out1]);

    let mut series = bound_series(
        &[schema.clone(), schema],
        &[Response::Fed, Response::Fed],
        FUEL,
    );
    assert_eq!(
        series.feed_series(&mut graph, id),
        Ok(()),
        "{name}: initial"
    );
    assert_eq!(series.feed_series(&mut graph, id), Ok(()), "{name}: empty");

    graph.wake(out0.node);
    graph.step(Timestamp(1)).unwrap();

    series.fuel = fail_fuel;
    series.plugin.responses.clear();
    if let Some(raw) = failing_response {
        series.plugin.responses.push_back(raw);
    }
    assert!(
        series.feed_series(&mut graph, id).is_err(),
        "{name}: feed must fail"
    );
    let next = graph.take_series_changes(id).unwrap();
    assert_eq!(
        next,
        vec![
            vec![Change::Reset(numeric_rows(0, 3))],
            vec![Change::Reset(numeric_rows(10, 2))],
        ],
        "{name}: failed Feed called Graph::reset_series for every input"
    );
}

#[test]
fn failed_feed_of_any_kind_resets_every_input_in_graph() {
    let schema = f64_schema(&["close"]);
    let cases = [
        (
            "plugin error",
            Some(Response::Error("bad rows".into()).encode().unwrap()),
            FUEL,
        ),
        ("undecodable answer", Some(vec![0x91, 0xff]), FUEL),
        (
            "wrong response variant",
            Some(
                Response::Bound(bound_of(vec![schema.clone()]))
                    .encode()
                    .unwrap(),
            ),
            FUEL,
        ),
        ("trap", None, FUEL),
        (
            "out of fuel",
            Some(Response::Fed.encode().unwrap()),
            FUEL - 1,
        ),
    ];
    for (name, response, fuel) in cases {
        assert_failed_feed_resets_graph(name, response, fuel);
    }

    let mut graph = Graph::new();
    let mut series = bound_series(&[schema], &[], FUEL);
    assert_eq!(
        series.feed_series(&mut graph, SeriesId(99)),
        Err(SeriesCallError::NoSuchSeries(SeriesId(99)))
    );
}

// --- Reload limit (3 per session) & explicit user reload ---

fn reload_fixture() -> (Graph, SeriesId, ScriptedRuntime, TestSeries) {
    let schema = f64_schema(&["close"]);
    let mut graph = Graph::new();
    let out = add_source(
        &mut graph,
        schema.clone(),
        vec![vec![Change::Reset(numeric_rows(0, 3))]],
    );
    graph.step(Timestamp(0)).unwrap();
    let id = add_series(&mut graph, vec![out]);

    let runtime = ScriptedRuntime::default();
    let ok_bound = Response::Bound(bound_of(vec![schema.clone()]));
    runtime.push_responses(&[
        ok_bound.clone(),
        Response::Fed,
        Response::SeriesDrawn(drawn(&[0, 2, 3])),
    ]);
    for _ in 0..MAX_SERIES_RELOADS {
        runtime.push_responses(&[
            ok_bound.clone(),
            Response::Fed,
            Response::SeriesDrawn(drawn(&[0, 2])),
        ]);
    }
    runtime.push_responses(&[
        ok_bound,
        Response::Fed,
        Response::SeriesDrawn(drawn(&[0, 1, 2])),
    ]);

    let mut series = PluginSeries::start(&runtime, &(), "example.line", FUEL).unwrap();
    assert!(
        series
            .bind(SETTINGS, core::slice::from_ref(&schema))
            .is_ok()
    );
    assert_eq!(series.feed_series(&mut graph, id), Ok(()));
    assert_eq!(
        series.draw(SETTINGS, &frame()).map(|d| d.shapes),
        Ok(vec![shape(0), shape(2)])
    );
    (graph, id, runtime, series)
}

#[test]
fn three_reloads_allowed_then_stopped_until_user_reload() {
    let schema = f64_schema(&["close"]);
    let (mut graph, id, runtime, series) = reload_fixture();
    let logs = Logs::new();
    let mut series = series.with_stop_record(logs.written_by("example.line").stop_record());
    let counts_as_stopped = || logs.stopped("example.line").is_some();

    for reload_num in 1..=MAX_SERIES_RELOADS {
        assert!(matches!(
            series.draw(SETTINGS, &frame()),
            Err(SeriesCallError::Failed(_))
        ));
        assert!(series.failed().is_some() && counts_as_stopped());
        let binding = series.reload(&runtime, &(), &mut graph, id).unwrap();
        assert!(binding.new_inputs && binding.outputs_fit.is_ok());
        assert_eq!(series.reloads(), reload_num);
        assert!(!series.is_stopped() && series.failed().is_none());
        assert!(!counts_as_stopped(), "it runs again");
        assert_eq!(
            series.draw(SETTINGS, &frame()).map(|d| d.shapes),
            Ok(vec![shape(0), shape(2)])
        );
    }

    let instantiations_before = runtime.instantiations();
    assert!(matches!(
        series.draw(SETTINGS, &frame()),
        Err(SeriesCallError::Failed(_))
    ));
    assert_eq!(
        series.reload(&runtime, &(), &mut graph, id),
        Err(SeriesCallError::ReloadLimit)
    );
    assert_eq!(runtime.instantiations(), instantiations_before);
    assert!(counts_as_stopped(), "it stays stopped");
    assert!(series.is_stopped() && series.bound().is_none() && series.failed().is_some());
    assert_eq!(
        series.draw(SETTINGS, &frame()),
        Err(SeriesCallError::ReloadLimit)
    );
    assert_eq!(series.feed(&[vec![]]), Err(SeriesCallError::ReloadLimit));
    assert_eq!(
        series.feed_series(&mut graph, id),
        Err(SeriesCallError::ReloadLimit)
    );
    assert_eq!(
        series.bind(SETTINGS, core::slice::from_ref(&schema)),
        Err(SeriesCallError::ReloadLimit)
    );
    assert_eq!(
        series.reload(&runtime, &(), &mut graph, id),
        Err(SeriesCallError::ReloadLimit)
    );

    let binding = series.user_reload(&runtime, &(), &mut graph, id).unwrap();
    assert!(binding.new_inputs && binding.outputs_fit.is_ok());
    assert_eq!(series.reloads(), 0);
    assert!(!series.is_stopped() && series.failed().is_none() && series.bound().is_some());
    assert_eq!(
        series.draw(SETTINGS, &frame()).map(|d| d.shapes),
        Ok(vec![shape(0), shape(1), shape(2)])
    );
}

#[test]
fn reload_edge_cases_instantiation_failure_unfit_outputs_and_missing_series() {
    let schema = f64_schema(&["close"]);
    let mut graph = Graph::new();
    let out = add_source(&mut graph, schema.clone(), Vec::new());
    let unfit_id = add_series(&mut graph, vec![out.node.output(1)]);
    let valid_id = add_series(&mut graph, vec![out]);

    let runtime = ScriptedRuntime::default();
    let ok_bound = Response::Bound(bound_of(vec![schema]));
    runtime.push_responses(&[]);
    runtime.push_error(PluginError::Trap("start trapped".into()));
    runtime.push_responses(core::slice::from_ref(&ok_bound));
    runtime.push_raw_responses(vec![vec![0x91, 0xff]]);

    let mut series = PluginSeries::start(&runtime, &(), "example.line", FUEL).unwrap();
    assert_eq!(
        series.reload(&runtime, &(), &mut graph, SeriesId(99)),
        Err(SeriesCallError::NoSuchSeries(SeriesId(99)))
    );
    assert_eq!(series.reloads(), 0);

    assert_eq!(
        series.reload(&runtime, &(), &mut graph, valid_id),
        Err(SeriesCallError::Failed(PluginError::Trap(
            "start trapped".into()
        )))
    );
    assert_eq!(series.reloads(), 1);
    assert_eq!(
        series.failed(),
        Some(&PluginError::Trap("start trapped".into()))
    );

    let binding = series.reload(&runtime, &(), &mut graph, unfit_id).unwrap();
    assert_eq!(
        binding.outputs_fit,
        Err(Unfit::Inputs {
            reads: 1,
            outputs: 0
        })
    );
    assert_eq!(series.reloads(), 2);

    assert!(matches!(
        series.reload(&runtime, &(), &mut graph, valid_id),
        Err(SeriesCallError::Answer(_))
    ));
    assert_eq!(series.reloads(), 3);
    assert_eq!(
        series.reload(&runtime, &(), &mut graph, valid_id),
        Err(SeriesCallError::ReloadLimit)
    );
    assert!(series.is_stopped());

    assert_eq!(
        series.user_reload(&runtime, &(), &mut graph, SeriesId(99)),
        Err(SeriesCallError::NoSuchSeries(SeriesId(99)))
    );
    assert!(series.is_stopped() && series.reloads() == 3);
}

// --- Memory limits (default 256 MiB & custom app limit) ---

#[test]
fn series_defaults_to_256_mib_across_start_and_reloads() {
    let schema = f64_schema(&["close"]);
    let mut graph = Graph::new();
    let out = add_source(
        &mut graph,
        schema.clone(),
        vec![vec![Change::Reset(numeric_rows(0, 2))]],
    );
    graph.step(Timestamp(0)).unwrap();
    let id = add_series(&mut graph, vec![out]);

    let ok_bound = Response::Bound(bound_of(vec![schema]));
    let runtime = ScriptedRuntime::default();
    for _ in 0..3 {
        runtime.push_responses(&[ok_bound.clone(), Response::Fed]);
    }

    let mut series = PluginSeries::start(&runtime, &(), "example.line", FUEL).unwrap();
    assert_eq!(
        series.limits(),
        Limits {
            fuel: FUEL,
            memory_bytes: DEFAULT_SERIES_MEMORY_BYTES,
            deadline_ticks: None,
        }
    );
    assert_eq!(series.plugin.memory_limit, 256 * 1024 * 1024);
    assert!(series.reload(&runtime, &(), &mut graph, id).is_ok());
    assert!(series.user_reload(&runtime, &(), &mut graph, id).is_ok());
    assert_eq!(
        *runtime.limits_seen.borrow(),
        vec![
            Limits::for_series(FUEL),
            Limits::for_series(FUEL),
            Limits::for_series(FUEL),
        ]
    );
}

#[test]
fn custom_memory_limit_is_enforced_and_kept_across_reloads() {
    let schema = f64_schema(&["close"]);
    let mut graph = Graph::new();
    let out = add_source(
        &mut graph,
        schema.clone(),
        vec![vec![Change::Reset(numeric_rows(0, 2))]],
    );
    graph.step(Timestamp(0)).unwrap();
    let id = add_series(&mut graph, vec![out]);

    let custom = Limits {
        memory_bytes: 64 * 1024,
        ..Limits::for_series(FUEL)
    };
    let ok_bound = Response::Bound(bound_of(vec![schema]));
    let runtime = ScriptedRuntime::default();
    runtime.push_responses(&[ok_bound.clone(), Response::Fed]);
    runtime.push_responses(&[ok_bound, Response::Fed]);

    let mut series =
        PluginSeries::start_with_limits(&runtime, &(), custom, "example.line", FUEL).unwrap();
    assert_eq!(series.limits(), custom);
    assert_eq!(series.plugin.memory_limit, 64 * 1024);
    assert!(series.reload(&runtime, &(), &mut graph, id).is_ok());
    assert_eq!(*runtime.limits_seen.borrow(), vec![custom, custom]);

    // Feeding more than the 64 KiB custom cap fails plugin allocation.
    let too_big = str_rows(1, 80 * 1024);
    let mut tight =
        PluginSeries::start_with_limits(&TestRuntime, &(), custom, "example.line", FUEL).unwrap();
    let label_schema = str_schema("label");
    tight.plugin.responses = vec![
        Response::Bound(bound_of(vec![label_schema.clone()]))
            .encode()
            .unwrap(),
    ]
    .into();
    assert!(tight.bind(SETTINGS, &[label_schema]).is_ok());
    assert!(matches!(
        tight.feed(&[vec![Change::Reset(too_big)]]),
        Err(SeriesCallError::Failed(PluginError::OutOfMemory))
    ));
}
