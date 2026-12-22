use super::Ema;
use crate::test_support::{
    Probe, bars, closes, closes_with_gaps, describe, line, line_with_gaps, meta_of, script,
    with_meta,
};
use achart_core::{
    Change, ColumnMeta, ConnectError, Dataset, Graph, Licence, LicenceRule, NodeId, Precision,
    Timestamp, Unit,
};
use achart_indicator_maths::Indicator as _;
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

/// A script feeding an EMA of `close` over 3 rows, so `alpha` is 0.5, feeding a probe.
struct EmaGraph {
    graph: Graph,
    source: NodeId,
    ema: NodeId,
    seen: Rc<RefCell<Vec<Vec<Change>>>>,
}

impl EmaGraph {
    fn new(batches: impl IntoIterator<Item = Vec<Change>>) -> Self {
        let mut graph = Graph::new();
        let source = graph.add_node(script(batches), describe("source"));
        let ema = graph.add_node(Box::new(Ema::new("close", 3).unwrap()), describe("ema"));
        let probe = Probe::default();
        let seen = Rc::clone(&probe.seen);
        let probe = graph.add_node(Box::new(probe), describe("probe"));
        graph.connect(source.output(0), ema.input(0)).unwrap();
        graph.connect(ema.output(0), probe.input(0)).unwrap();
        Self {
            graph,
            source,
            ema,
            seen,
        }
    }

    /// Sends the script's next batch through.
    fn step(&mut self) {
        self.graph.wake(self.source);
        self.graph.step(Timestamp(0)).unwrap();
    }

    /// The EMA's output.
    fn output(&self) -> Option<&Dataset> {
        self.graph.output(self.ema.output(0))
    }

    /// What the EMA sent in the last step.
    fn last_sent(&self) -> Vec<Change> {
        self.seen.borrow().last().cloned().unwrap_or_default()
    }
}

/// What the EMA sends for `batch`, after a first batch that resets its input to closes 2, 4
/// and 8 at times 1 to 3, which give the values 2, 3 and 5.5.
fn sent_after_first_bars(batch: Vec<Change>) -> Vec<Change> {
    let mut graph = EmaGraph::new([vec![Change::Reset(closes(&[2.0, 4.0, 8.0]))], batch]);
    graph.step();
    graph.step();
    graph.last_sent()
}

#[test]
fn the_period_runs_from_one_to_the_cap() {
    assert!(Ema::new("close", 0).is_none(), "period 0");
    assert!(Ema::new("close", 1).is_some(), "period 1");
    assert!(Ema::new("close", 10_000).is_some(), "the cap");
    assert!(Ema::new("close", 10_001).is_none(), "past the cap");
}

#[test]
fn each_value_moves_part_of_the_way_to_the_next_close() {
    let mut graph = EmaGraph::new([vec![Change::Reset(closes(&[2.0, 4.0, 8.0]))]]);
    graph.step();
    assert_eq!(
        graph.output(),
        Some(&line("ema", &[(1, 2.0), (2, 3.0), (3, 5.5)])),
        "starts at the first close, then moves halfway each row"
    );
    assert_eq!(
        graph.last_sent(),
        vec![Change::Reset(line("ema", &[(1, 2.0), (2, 3.0), (3, 5.5)]))],
        "the first update is a reset"
    );
}

#[test]
fn new_and_forming_bars_cost_one_value() {
    let cases = [
        (
            "a new bar",
            vec![Change::Append(bars(&[(4, 1.5)]))],
            vec![Change::Append(line("ema", &[(4, 3.5)]))],
        ),
        (
            "a forming bar",
            vec![Change::UpdateLast(bars(&[(3, 4.0)]))],
            vec![Change::UpdateLast(line("ema", &[(3, 3.5)]))],
        ),
        (
            "a new bar that is still forming",
            vec![
                Change::Append(bars(&[(4, 1.0)])),
                Change::UpdateLast(bars(&[(4, 1.5)])),
            ],
            vec![Change::Append(line("ema", &[(4, 3.5)]))],
        ),
        (
            "a forming bar, then a new one",
            vec![
                Change::UpdateLast(bars(&[(3, 4.0)])),
                Change::Append(bars(&[(4, 1.5)])),
            ],
            vec![
                Change::UpdateLast(line("ema", &[(3, 3.5)])),
                Change::Append(line("ema", &[(4, 2.5)])),
            ],
        ),
    ];
    for (case, batch, expected) in cases {
        assert_eq!(sent_after_first_bars(batch), expected, "{case}");
    }
}

#[test]
fn a_revise_resends_every_row_after_it() {
    let cases = [
        (
            "a changed first bar",
            vec![Change::Revise {
                rows: 0..1,
                with: bars(&[(1, 4.0)]),
            }],
            vec![Change::Revise {
                rows: 0..3,
                with: line("ema", &[(1, 4.0), (2, 4.0), (3, 6.0)]),
            }],
        ),
        (
            "an older bar added before the first",
            vec![Change::Revise {
                rows: 0..0,
                with: bars(&[(0, 6.0)]),
            }],
            vec![Change::Revise {
                rows: 0..3,
                with: line("ema", &[(0, 6.0), (1, 4.0), (2, 4.0), (3, 6.0)]),
            }],
        ),
        (
            "a removed last bar",
            vec![Change::Revise {
                rows: 2..3,
                with: bars(&[]),
            }],
            vec![Change::Revise {
                rows: 2..3,
                with: line("ema", &[]),
            }],
        ),
        (
            "a new input",
            vec![Change::Reset(closes(&[6.0]))],
            vec![Change::Reset(line("ema", &[(1, 6.0)]))],
        ),
    ];
    for (case, batch, expected) in cases {
        assert_eq!(sent_after_first_bars(batch), expected, "{case}");
    }
}

#[test]
fn it_resets_when_it_starts_over() {
    let mut graph = EmaGraph::new([vec![Change::Reset(closes(&[2.0, 4.0]))]]);
    graph.step();
    graph.graph.disconnect(graph.ema.input(0));
    graph
        .graph
        .connect(graph.source.output(0), graph.ema.input(0))
        .unwrap();
    graph.step();
    assert_eq!(
        graph.last_sent(),
        vec![Change::Reset(line("ema", &[(1, 2.0), (2, 3.0)]))],
        "rewiring the input makes it start over"
    );
    assert_eq!(graph.seen.borrow().len(), 2, "one reset per update");
}

#[test]
fn it_needs_the_column_it_averages() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([vec![Change::Reset(closes(&[1.0]))]]),
        describe("source"),
    );
    let ema = graph.add_node(Box::new(Ema::new("high", 2).unwrap()), describe("ema"));
    assert!(
        matches!(
            graph.connect(source.output(0), ema.input(0)),
            Err(ConnectError::Mismatch { .. })
        ),
        "bars without highs"
    );
}

#[test]
fn a_nan_or_infinite_row_is_skipped_until_it_is_replaced() {
    for value in [f64::NAN, f64::INFINITY] {
        let mut graph = EmaGraph::new([
            vec![Change::Reset(closes(&[2.0, value]))],
            vec![Change::Append(bars(&[(3, 8.0)]))],
            vec![Change::Revise {
                rows: 1..2,
                with: bars(&[(2, 4.0)]),
            }],
        ]);
        graph.step();
        graph.step();
        assert_eq!(
            graph.output(),
            Some(&line_with_gaps(
                "ema",
                &[(1, Some(2.0)), (2, None), (3, Some(5.0))]
            )),
            "halfway from 2, the value before {value}, to 8"
        );
        graph.step();
        assert_eq!(
            graph.output(),
            Some(&line("ema", &[(1, 2.0), (2, 3.0), (3, 5.5)])),
            "a close of 4 in place of {value}"
        );
    }
}

#[test]
fn a_missing_row_is_skipped() {
    let mut graph = EmaGraph::new([vec![Change::Reset(closes_with_gaps(&[
        None,
        Some(2.0),
        None,
        Some(8.0),
    ]))]]);
    graph.step();
    assert_eq!(
        graph.output(),
        Some(&line_with_gaps(
            "ema",
            &[(1, None), (2, Some(2.0)), (3, None), (4, Some(5.0))]
        )),
        "starts at the first close, and goes from 2 halfway to 8 across the gap"
    );
}

#[test]
fn a_new_bar_after_a_gap_carries_on_from_before_it() {
    let mut graph = EmaGraph::new([
        vec![Change::Reset(closes_with_gaps(&[Some(2.0), None]))],
        vec![Change::Append(bars(&[(3, 8.0)]))],
    ]);
    graph.step();
    graph.step();
    assert_eq!(
        graph.last_sent(),
        vec![Change::Append(line("ema", &[(3, 5.0)]))],
        "halfway from 2, the value before the missing row, to 8"
    );
}

#[test]
fn the_values_keep_the_close_metadata_but_its_step() {
    let close = ColumnMeta {
        precision: Precision::Step(0.25),
        unit: Unit::Label(String::from("USD")),
        licence: Licence {
            export: LicenceRule::Allowed,
            redistribute: LicenceRule::Forbidden,
        },
    };
    let licensed = |dataset: Dataset| with_meta(&dataset, &[("close", close.clone())]);
    let mut graph = EmaGraph::new([
        vec![Change::Reset(licensed(closes(&[2.0, 4.0])))],
        vec![Change::Append(licensed(bars(&[(3, 8.0)])))],
    ]);
    graph.step();
    let output = graph.output().unwrap();
    assert_eq!(meta_of(output, "ema"), close.derived(), "after the reset");
    graph.step();
    let sent = graph.last_sent();
    let [Change::Append(rows)] = sent.as_slice() else {
        panic!("expected an append, got {sent:?}");
    };
    assert_eq!(meta_of(rows, "ema"), close.derived(), "the appended rows");
}

#[test]
fn rows_are_new_by_their_time() {
    let cases = [
        (
            "a removed last bar and a new one",
            vec![
                Change::Revise {
                    rows: 2..3,
                    with: bars(&[]),
                },
                Change::Append(bars(&[(4, 1.5)])),
            ],
            vec![Change::UpdateLast(line("ema", &[(4, 2.25)]))],
        ),
        (
            "a bar put in before the last",
            vec![Change::Revise {
                rows: 2..2,
                with: bars(&[(2, 6.0)]),
            }],
            vec![Change::Revise {
                rows: 2..3,
                with: line("ema", &[(2, 4.5), (3, 6.25)]),
            }],
        ),
        (
            "a last bar moved later",
            vec![Change::UpdateLast(bars(&[(4, 8.0)]))],
            vec![Change::UpdateLast(line("ema", &[(4, 5.5)]))],
        ),
    ];
    for (case, batch, expected) in cases {
        assert_eq!(sent_after_first_bars(batch), expected, "{case}");
    }
}

#[test]
fn another_live_bar_at_the_last_time_is_appended() {
    let mut graph = EmaGraph::new([
        vec![Change::Reset(closes(&[2.0, 4.0, 8.0]))],
        vec![Change::Append(bars(&[(4, 2.0)]))],
        vec![Change::Append(bars(&[(4, 6.0)]))],
    ]);
    graph.step();
    graph.step();
    graph.step();
    assert_eq!(
        graph.last_sent(),
        vec![Change::Append(line("ema", &[(4, 4.875)]))],
        "the second bar at time 4 is new, so it reaches an alert"
    );
}

#[test]
fn settings_build_the_ema_its_plugin_builds() {
    let settings = Ema::SETTINGS
        .defaults()
        .with("column", "open")
        .with("period", 3_i64);
    let ema = Ema::from_settings(&settings).unwrap();
    assert_eq!(ema.column, "open", "the column");
    assert_eq!(alloc::format!("{ema:?}"), "Ema(open)", "debug format");
    let mut kernel = ema.empty_kernel;
    kernel.push(Some(2.0));
    assert_eq!(
        kernel.push(Some(4.0)),
        Some(3.0),
        "a period of 3 goes halfway"
    );
    let zero = Ema::SETTINGS.defaults().with("period", 0_i64);
    assert_eq!(
        Ema::from_settings(&zero).unwrap_err(),
        "the period must be from 1 to 10000",
        "a period of 0"
    );
}
