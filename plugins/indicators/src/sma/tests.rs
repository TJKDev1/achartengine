use super::{Sma, carries_on};
use crate::test_support::{
    Probe, bars, below, closes, closes_with_gaps, describe, line, line_with_gaps, meta_of,
    random_batches, script, values, with_meta,
};
use achart_core::{
    Change, Column, ColumnMeta, ColumnValues, ConnectError, Dataset, Graph, Licence, LicenceRule,
    NodeId, Precision, Rng, Timestamp, Unit,
};
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::ops::Range;

/// What an SMA of `close` over `period` makes of `input`.
fn sma_of(input: Dataset, period: u32) -> Dataset {
    let mut graph = Graph::new();
    let source = graph.add_node(script([vec![Change::Reset(input)]]), describe("source"));
    let sma = graph.add_node(
        Box::new(Sma::new("close", period).unwrap()),
        describe("sma"),
    );
    graph.connect(source.output(0), sma.input(0)).unwrap();
    graph.step(Timestamp(0)).unwrap();
    graph.output(sma.output(0)).unwrap().clone()
}

#[test]
fn the_period_runs_from_one_to_the_cap() {
    assert!(Sma::new("close", 0).is_none(), "period 0");
    assert!(Sma::new("close", 1).is_some(), "period 1");
    assert!(Sma::new("close", 10_000).is_some(), "the cap");
    assert!(Sma::new("close", 10_001).is_none(), "past the cap");
}

#[test]
fn each_value_is_the_mean_of_a_full_window() {
    let sma = sma_of(closes(&[1.0, 2.0, 3.0, 4.0, 6.0]), 3);
    assert_eq!(
        sma,
        line("sma", &[(3, 2.0), (4, 3.0), (5, 13.0 / 3.0)]),
        "windows ending at times 3, 4 and 5"
    );
}

#[test]
fn a_period_of_one_copies_the_column() {
    let sma = sma_of(closes(&[1.0, 2.0, 3.0]), 1);
    assert_eq!(
        sma,
        line("sma", &[(1, 1.0), (2, 2.0), (3, 3.0)]),
        "the closes"
    );
}

#[test]
fn there_are_no_values_until_the_first_window_is_full() {
    let cases: [(&[f64], Vec<f64>); 3] = [
        (&[], vec![]),
        (&[1.0, 2.0], vec![]),
        (&[1.0, 2.0, 3.0], vec![2.0]),
    ];
    for (input, expected) in cases {
        let sma = sma_of(closes(input), 3);
        assert_eq!(values(&sma, "sma"), expected, "{} closes", input.len());
    }
}

#[test]
fn it_averages_the_column_it_was_made_with() {
    let mut columns = bars(&[(1, 1.0), (2, 2.0)]).columns().to_vec();
    columns.push(Column::new("high", ColumnValues::F64(vec![10.0, 20.0])));
    let input = Dataset::new(columns, Some("time")).unwrap();
    let mut graph = Graph::new();
    let source = graph.add_node(script([vec![Change::Reset(input)]]), describe("source"));
    let sma = graph.add_node(Box::new(Sma::new("high", 2).unwrap()), describe("sma"));
    graph.connect(source.output(0), sma.input(0)).unwrap();
    graph.step(Timestamp(0)).unwrap();
    assert_eq!(
        graph.output(sma.output(0)),
        Some(&line("sma", &[(2, 15.0)])),
        "the mean of the highs"
    );
}

#[test]
fn it_needs_the_column_it_averages() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([vec![Change::Reset(closes(&[1.0]))]]),
        describe("source"),
    );
    let sma = graph.add_node(Box::new(Sma::new("high", 2).unwrap()), describe("sma"));
    assert!(
        matches!(
            graph.connect(source.output(0), sma.input(0)),
            Err(ConnectError::Mismatch { .. })
        ),
        "bars without highs"
    );
}

#[test]
fn a_window_with_a_missing_row_has_no_average() {
    let sma = sma_of(
        closes_with_gaps(&[Some(1.0), Some(2.0), None, Some(4.0), Some(5.0), Some(6.0)]),
        2,
    );
    assert_eq!(
        sma,
        line_with_gaps(
            "sma",
            &[
                (2, Some(1.5)),
                (3, None),
                (4, None),
                (5, Some(4.5)),
                (6, Some(5.5)),
            ]
        ),
        "the windows ending at times 3 and 4 hold the missing close at time 3"
    );
}

#[test]
fn an_input_without_missing_rows_gives_an_output_without_a_bitmap() {
    let sma = sma_of(closes(&[1.0, 2.0]), 1);
    assert_eq!(
        sma.column("sma").map(|column| &column.validity),
        Some(&None),
        "every row has a value"
    );
}

#[test]
fn the_average_keeps_the_close_metadata_but_its_step() {
    let close = ColumnMeta {
        precision: Precision::Step(0.25),
        unit: Unit::Label(String::from("USD")),
        licence: Licence {
            export: LicenceRule::Allowed,
            redistribute: LicenceRule::Forbidden,
        },
    };
    let input = with_meta(&closes(&[1.0, 2.0, 3.0]), &[("close", close.clone())]);
    let sma = sma_of(input, 2);
    assert_eq!(meta_of(&sma, "sma"), close.derived(), "the average");
    assert_eq!(meta_of(&sma, "time"), ColumnMeta::default(), "the time");
}

/// A script feeding an SMA of `close` over `period` rows, feeding a probe.
struct SmaGraph {
    graph: Graph,
    source: NodeId,
    sma: NodeId,
    seen: Rc<RefCell<Vec<Vec<Change>>>>,
}

impl SmaGraph {
    fn new(period: u32, batches: impl IntoIterator<Item = Vec<Change>>) -> Self {
        let mut graph = Graph::new();
        let source = graph.add_node(script(batches), describe("source"));
        let sma = graph.add_node(
            Box::new(Sma::new("close", period).unwrap()),
            describe("sma"),
        );
        let probe = Probe::default();
        let seen = Rc::clone(&probe.seen);
        let probe = graph.add_node(Box::new(probe), describe("probe"));
        graph.connect(source.output(0), sma.input(0)).unwrap();
        graph.connect(sma.output(0), probe.input(0)).unwrap();
        Self {
            graph,
            source,
            sma,
            seen,
        }
    }

    /// Sends the script's next batch through.
    fn step(&mut self) {
        self.graph.wake(self.source);
        self.graph.step(Timestamp(0)).unwrap();
    }

    /// The SMA's output.
    fn output(&self) -> Option<&Dataset> {
        self.graph.output(self.sma.output(0))
    }

    /// What the SMA sent in the last step, or nothing if the probe didn't update.
    fn last_sent(&self) -> Vec<Change> {
        self.seen.borrow().last().cloned().unwrap_or_default()
    }

    /// How many times the probe updated.
    fn updates(&self) -> usize {
        self.seen.borrow().len()
    }
}

/// What an SMA over 2 rows sends for `batch`, after a first batch that resets its input to
/// closes 2, 4 and 8 at times 1 to 3, which give the averages 3 and 6.
fn sent_after_first_bars(batch: Vec<Change>) -> Vec<Change> {
    let mut graph = SmaGraph::new(2, [vec![Change::Reset(closes(&[2.0, 4.0, 8.0]))], batch]);
    graph.step();
    graph.step();
    graph.last_sent()
}

#[test]
fn bar_changes_send_the_windows_that_hold_them() {
    let cases = [
        (
            "a new bar",
            vec![Change::Append(bars(&[(4, 2.0)]))],
            vec![Change::Append(line("sma", &[(4, 5.0)]))],
        ),
        (
            "two new bars",
            vec![Change::Append(bars(&[(4, 2.0), (5, 4.0)]))],
            vec![Change::Append(line("sma", &[(4, 5.0), (5, 3.0)]))],
        ),
        (
            "a forming bar",
            vec![Change::UpdateLast(bars(&[(3, 6.0)]))],
            vec![Change::UpdateLast(line("sma", &[(3, 5.0)]))],
        ),
        (
            "a new bar that is still forming",
            vec![
                Change::Append(bars(&[(4, 1.0)])),
                Change::UpdateLast(bars(&[(4, 2.0)])),
            ],
            vec![Change::Append(line("sma", &[(4, 5.0)]))],
        ),
        (
            "a forming bar, then a new one",
            vec![
                Change::UpdateLast(bars(&[(3, 6.0)])),
                Change::Append(bars(&[(4, 2.0)])),
            ],
            vec![
                Change::UpdateLast(line("sma", &[(3, 5.0)])),
                Change::Append(line("sma", &[(4, 4.0)])),
            ],
        ),
        (
            "an unchanged forming bar, then a new one",
            vec![
                Change::UpdateLast(bars(&[(3, 8.0)])),
                Change::Append(bars(&[(4, 2.0)])),
            ],
            vec![
                Change::UpdateLast(line("sma", &[(3, 6.0)])),
                Change::Append(line("sma", &[(4, 5.0)])),
            ],
        ),
    ];
    for (case, batch, expected) in cases {
        assert_eq!(sent_after_first_bars(batch), expected, "{case}");
    }
}

#[test]
fn a_revise_resends_the_windows_from_the_first_that_holds_it() {
    let cases = [
        (
            "a changed first bar",
            vec![Change::Revise {
                rows: 0..1,
                with: bars(&[(1, 6.0)]),
            }],
            vec![Change::Revise {
                rows: 0..2,
                with: line("sma", &[(2, 5.0), (3, 6.0)]),
            }],
        ),
        (
            "a changed middle bar",
            vec![Change::Revise {
                rows: 1..2,
                with: bars(&[(2, 2.0)]),
            }],
            vec![Change::Revise {
                rows: 0..2,
                with: line("sma", &[(2, 2.0), (3, 5.0)]),
            }],
        ),
        (
            "an older bar added before the first",
            vec![Change::Revise {
                rows: 0..0,
                with: bars(&[(0, 6.0)]),
            }],
            vec![Change::Revise {
                rows: 0..2,
                with: line("sma", &[(1, 4.0), (2, 3.0), (3, 6.0)]),
            }],
        ),
        (
            "a removed last bar",
            vec![Change::Revise {
                rows: 2..3,
                with: bars(&[]),
            }],
            vec![Change::Revise {
                rows: 1..2,
                with: line("sma", &[]),
            }],
        ),
        (
            "a new input",
            vec![Change::Reset(closes(&[6.0, 8.0]))],
            vec![Change::Reset(line("sma", &[(2, 7.0)]))],
        ),
    ];
    for (case, batch, expected) in cases {
        assert_eq!(sent_after_first_bars(batch), expected, "{case}");
    }
}

#[test]
fn it_sends_nothing_while_no_window_changes() {
    let mut graph = SmaGraph::new(
        3,
        [
            vec![Change::Reset(closes(&[1.0]))],
            vec![Change::Append(bars(&[(2, 2.0)]))],
            vec![Change::UpdateLast(bars(&[(2, 3.0)]))],
            vec![Change::Append(bars(&[(3, 5.0)]))],
        ],
    );
    graph.step();
    assert_eq!(
        graph.last_sent(),
        vec![Change::Reset(line("sma", &[]))],
        "the first update is a reset, even of no rows"
    );
    graph.step();
    graph.step();
    assert_eq!(graph.updates(), 1, "two rows fill no window of 3");
    graph.step();
    assert_eq!(
        graph.last_sent(),
        vec![Change::Append(line("sma", &[(3, 3.0)]))],
        "the third row fills the first window"
    );
}

#[test]
fn it_resets_when_it_starts_over() {
    let mut graph = SmaGraph::new(2, [vec![Change::Reset(closes(&[2.0, 4.0]))]]);
    graph.step();
    graph.graph.disconnect(graph.sma.input(0));
    graph
        .graph
        .connect(graph.source.output(0), graph.sma.input(0))
        .unwrap();
    graph.step();
    assert_eq!(
        graph.last_sent(),
        vec![Change::Reset(line("sma", &[(2, 3.0)]))],
        "rewiring the input makes it start over"
    );
    assert_eq!(graph.updates(), 2, "one reset per update");
}

#[test]
fn a_window_with_a_nan_or_an_infinity_has_no_average() {
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let sma = sma_of(closes(&[1.0, value, 3.0, 5.0]), 2);
        assert_eq!(
            sma,
            line_with_gaps("sma", &[(2, None), (3, None), (4, Some(4.0))]),
            "the windows ending at times 2 and 3 hold {value}"
        );
    }
}

#[test]
fn the_longest_period_streams() {
    let mut graph = SmaGraph::new(
        10_000,
        [
            vec![Change::Reset(closes(
                &(1..=9_999).map(f64::from).collect::<Vec<_>>(),
            ))],
            vec![Change::Append(bars(&[(10_000, 10_000.0)]))],
            vec![Change::UpdateLast(bars(&[(10_000, 30_000.0)]))],
            vec![Change::Revise {
                rows: 0..1,
                with: bars(&[(1, 10_001.0)]),
            }],
        ],
    );
    let cases: [(&str, &[(i64, f64)]); 4] = [
        ("one bar short", &[]),
        ("the mean of 1 to 10,000", &[(10_000, 5000.5)]),
        ("the last bar up by 20,000", &[(10_000, 5002.5)]),
        ("the first bar up by 10,000", &[(10_000, 5003.5)]),
    ];
    for (case, expected) in cases {
        graph.step();
        assert_eq!(graph.output(), Some(&line("sma", expected)), "{case}");
    }
}

#[test]
fn a_new_bar_after_removed_ones_averages_the_bars_that_are_left() {
    type Case<'a> = (Range<usize>, &'a [(i64, f64)]);
    let cases: [Case<'_>; 3] = [
        (3..4, &[(3, 5.0), (5, 32.0 / 3.0)]),
        (2..4, &[(5, 7.0)]),
        (0..4, &[]),
    ];
    for (removed, expected) in cases {
        let mut graph = SmaGraph::new(
            3,
            [
                vec![Change::Reset(closes(&[1.0, 2.0, 12.0, 30.0]))],
                vec![Change::Revise {
                    rows: removed.clone(),
                    with: bars(&[]),
                }],
                vec![Change::Append(bars(&[(5, 18.0)]))],
            ],
        );
        graph.step();
        graph.step();
        graph.step();
        assert_eq!(
            graph.output(),
            Some(&line("sma", expected)),
            "rows {removed:?} removed"
        );
    }
}

#[test]
fn the_kept_kernel_carries_on_from_the_last_closed_bar() {
    // After 10 rows it has taken 9, all but the last.
    assert!(carries_on(9, 9, 9), "the last bar changed");
    assert!(carries_on(9, 10, 12), "bars were added");
    assert!(!carries_on(9, 8, 9), "a closed bar changed");
    assert!(!carries_on(9, 9, 8), "the last bar was removed");
}

/// The averages the SMA gave before it updated incrementally: every window summed afresh from
/// the whole input, `None` for a window with a missing or NaN row. Its rows are the output rows.
fn averages_of_whole(input: &Dataset, period: u32) -> Vec<Option<f64>> {
    let column = input.column("close").unwrap();
    let ColumnValues::F64(closes) = &column.values else {
        panic!("closes are f64");
    };
    let closes: Vec<Option<f64>> = closes
        .iter()
        .enumerate()
        .map(|(row, &close)| (column.is_valid(row) && !close.is_nan()).then_some(close))
        .collect();
    closes
        .windows(usize::try_from(period).unwrap())
        .map(|window| Some(window.iter().copied().sum::<Option<f64>>()? / f64::from(period)))
        .collect()
}

/// The SMA's output as `Option`s, `None` where a row is missing.
fn averages_in(output: &Dataset) -> Vec<Option<f64>> {
    let column = output.column("sma").unwrap();
    let ColumnValues::F64(averages) = &column.values else {
        panic!("averages are f64");
    };
    averages
        .iter()
        .enumerate()
        .map(|(row, &average)| column.is_valid(row).then_some(average))
        .collect()
}

/// A close from 100 to 110, missing one time in eight and NaN one time in forty.
fn close_with_gaps(rng: &mut Rng) -> Option<f64> {
    match below(rng, 40) {
        0..=4 => None,
        5 => Some(f64::NAN),
        _ => Some(100.0 + 10.0 * rng.next_f64()),
    }
}

#[test]
fn streaming_gives_the_averages_of_the_whole_input_to_the_bit() {
    let bits = |averages: Vec<Option<f64>>| -> Vec<Option<u64>> {
        averages.into_iter().map(|a| a.map(f64::to_bits)).collect()
    };
    let mut incremental_changes = 0;
    for period in [1, 2, 3, 7] {
        for seed in 0..20 {
            let (batches, inputs) = random_batches(seed, 40, close_with_gaps);
            let mut streamed = SmaGraph::new(period, batches);
            for (step, input) in inputs.iter().enumerate() {
                streamed.step();
                let output = streamed.output().unwrap();
                assert_eq!(
                    bits(averages_in(output)),
                    bits(averages_of_whole(input, period)),
                    "period {period}, seed {seed}, step {step}"
                );
                let times = input.key().unwrap().values.clone();
                let ColumnValues::Timestamp(times) = times else {
                    panic!("a time key");
                };
                let lag = usize::try_from(period - 1).unwrap();
                let ends = times.get(lag..).unwrap_or_default();
                assert_eq!(
                    output.key().map(|key| &key.values),
                    Some(&ColumnValues::Timestamp(ends.to_vec())),
                    "period {period}, seed {seed}, step {step}: the window ends"
                );
            }
            incremental_changes += streamed
                .seen
                .borrow()
                .iter()
                .flatten()
                .filter(|change| matches!(change, Change::Append(_) | Change::UpdateLast(_)))
                .count();
        }
    }
    assert!(
        incremental_changes > 500,
        "the SMA sent only {incremental_changes} appends and updates of the last row"
    );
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
                Change::Append(bars(&[(4, 2.0)])),
            ],
            vec![Change::UpdateLast(line("sma", &[(4, 3.0)]))],
        ),
        (
            "a bar put in before the last",
            vec![Change::Revise {
                rows: 1..1,
                with: bars(&[(1, 6.0)]),
            }],
            vec![Change::Revise {
                rows: 0..2,
                with: line("sma", &[(1, 4.0), (2, 5.0), (3, 6.0)]),
            }],
        ),
        (
            "a last bar moved later",
            vec![Change::UpdateLast(bars(&[(4, 8.0)]))],
            vec![Change::UpdateLast(line("sma", &[(4, 6.0)]))],
        ),
    ];
    for (case, batch, expected) in cases {
        assert_eq!(sent_after_first_bars(batch), expected, "{case}");
    }
}

#[test]
fn another_live_bar_at_the_last_time_is_appended() {
    let mut graph = SmaGraph::new(
        2,
        [
            vec![Change::Reset(closes(&[2.0, 4.0, 8.0]))],
            vec![Change::Append(bars(&[(4, 2.0)]))],
            vec![Change::Append(bars(&[(4, 6.0)]))],
        ],
    );
    graph.step();
    graph.step();
    graph.step();
    assert_eq!(
        graph.last_sent(),
        vec![Change::Append(line("sma", &[(4, 4.0)]))],
        "the second bar at time 4 is new, so it reaches an alert"
    );
}

#[test]
fn settings_build_the_sma_its_plugin_builds() {
    let defaults = Sma::SETTINGS.defaults();
    let sma = Sma::from_settings(&defaults).unwrap();
    assert_eq!(
        (sma.column.as_str(), sma.period),
        ("close", 20),
        "the defaults"
    );
    assert_eq!(alloc::format!("{sma:?}"), "Sma(close, 20)", "debug format");
    let refusals = [
        (
            "a period of 0",
            defaults.clone().with("period", 0_i64),
            "the period must be from 1 to 10000",
        ),
        (
            "a period past u32",
            defaults.clone().with("period", 1_i64 << 32),
            "the period must be from 1 to 10000",
        ),
        (
            "no column",
            achart_core::Settings::new().with("period", 5_i64),
            "setting `column`",
        ),
        (
            "a period as a string",
            defaults.with("period", "5"),
            "setting `period`",
        ),
    ];
    for (case, settings, expected) in refusals {
        let error = Sma::from_settings(&settings).unwrap_err();
        assert!(error.contains(expected), "{case}: {error}");
    }
}
