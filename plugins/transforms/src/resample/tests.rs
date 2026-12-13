use super::Resample;
use crate::test_support::{Probe, Row, bars, describe, meta_of, script, with_meta, with_missing};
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

/// A script feeding a resample with 5 ns buckets, whose output goes to a probe.
struct ResampleGraph {
    graph: Graph,
    source: NodeId,
    resample: NodeId,
    seen: Rc<RefCell<Vec<Vec<Change>>>>,
}

impl ResampleGraph {
    fn new(batches: impl IntoIterator<Item = Vec<Change>>) -> Self {
        let mut graph = Graph::new();
        let source = graph.add_node(script(batches), describe("source"));
        let resample = graph.add_node(Box::new(Resample::new(5).unwrap()), describe("resample"));
        let probe = Probe::default();
        let seen = Rc::clone(&probe.seen);
        let probe = graph.add_node(Box::new(probe), describe("probe"));
        graph.connect(source.output(0), resample.input(0)).unwrap();
        graph.connect(resample.output(0), probe.input(0)).unwrap();
        Self {
            graph,
            source,
            resample,
            seen,
        }
    }

    /// Sends the script's next batch through.
    fn step(&mut self) {
        self.graph.wake(self.source);
        self.graph.step(Timestamp(0)).unwrap();
    }

    /// The resampled bars.
    fn output(&self) -> Option<&Dataset> {
        self.graph.output(self.resample.output(0))
    }

    /// What the resample sent in the last step.
    fn last_sent(&self) -> Vec<Change> {
        self.seen.borrow().last().cloned().unwrap_or_default()
    }
}

/// Two input bars in the bucket at 0 and one in the bucket at 5.
const FIRST_BARS: [Row; 3] = [
    (0, 10.0, 12.0, 9.0, 11.0, 1.0),
    (1, 11.0, 14.0, 10.0, 13.0, 2.0),
    (5, 13.0, 15.0, 12.0, 14.0, 3.0),
];

/// What [`FIRST_BARS`] resample to.
const FIRST_OUTPUT: [Row; 2] = [
    (0, 10.0, 14.0, 9.0, 13.0, 3.0),
    (5, 13.0, 15.0, 12.0, 14.0, 3.0),
];

/// What the resample sends for `batch`, after a first batch of [`FIRST_BARS`].
fn sent_after_first_bars(batch: Vec<Change>) -> Vec<Change> {
    let mut graph = ResampleGraph::new([vec![Change::Reset(bars(&FIRST_BARS))], batch]);
    graph.step();
    graph.step();
    graph.last_sent()
}

#[test]
fn the_period_must_be_positive() {
    assert!(Resample::new(0).is_none(), "period 0");
    assert!(Resample::new(-5).is_none(), "a negative period");
    assert!(Resample::new(1).is_some(), "period 1");
}

#[test]
fn each_bucket_becomes_one_bar() {
    let mut graph = ResampleGraph::new([vec![Change::Reset(bars(&FIRST_BARS))]]);
    graph.step();
    assert_eq!(
        graph.output(),
        Some(&bars(&FIRST_OUTPUT)),
        "first open, highest high, lowest low, last close, summed volume"
    );
    assert_eq!(
        graph.last_sent(),
        vec![Change::Reset(bars(&FIRST_OUTPUT))],
        "the first update is a reset"
    );
}

#[test]
fn buckets_start_at_multiples_of_the_period() {
    let cases = [
        ("a bar on a boundary", 10, 10),
        ("a bar inside a bucket", 14, 10),
        ("a bar before 1970", -1, -5),
        ("a bar on a boundary before 1970", -5, -5),
    ];
    for (case, time, bucket) in cases {
        let mut graph = ResampleGraph::new([vec![Change::Reset(bars(&[(
            time, 1.0, 1.0, 1.0, 1.0, 1.0,
        )]))]]);
        graph.step();
        assert_eq!(
            graph.output(),
            Some(&bars(&[(bucket, 1.0, 1.0, 1.0, 1.0, 1.0)])),
            "{case}"
        );
    }
}

#[test]
fn new_and_forming_bars_send_the_fewest_bars_and_new_ones_as_appends() {
    let cases = [
        (
            "a bar in the last bucket",
            vec![Change::Append(bars(&[(6, 14.0, 16.0, 13.0, 15.0, 4.0)]))],
            vec![Change::UpdateLast(bars(&[(
                5, 13.0, 16.0, 12.0, 15.0, 7.0,
            )]))],
        ),
        (
            "a bar that starts a bucket",
            vec![Change::Append(bars(&[(12, 15.0, 15.0, 15.0, 15.0, 1.0)]))],
            vec![Change::Append(bars(&[(10, 15.0, 15.0, 15.0, 15.0, 1.0)]))],
        ),
        (
            "a forming bar",
            vec![Change::UpdateLast(bars(&[(
                5, 13.0, 18.0, 12.0, 17.0, 5.0,
            )]))],
            vec![Change::UpdateLast(bars(&[(
                5, 13.0, 18.0, 12.0, 17.0, 5.0,
            )]))],
        ),
        (
            "bars in the last bucket and the next",
            vec![Change::Append(bars(&[
                (6, 14.0, 16.0, 13.0, 15.0, 4.0),
                (10, 15.0, 15.0, 15.0, 15.0, 1.0),
            ]))],
            vec![
                Change::UpdateLast(bars(&[(5, 13.0, 16.0, 12.0, 15.0, 7.0)])),
                Change::Append(bars(&[(10, 15.0, 15.0, 15.0, 15.0, 1.0)])),
            ],
        ),
    ];
    for (case, batch, expected) in cases {
        assert_eq!(sent_after_first_bars(batch), expected, "{case}");
    }
}

#[test]
fn a_revise_resends_every_bar_from_its_bucket_on() {
    let cases = [
        (
            "a changed first bar",
            vec![Change::Revise {
                rows: 0..1,
                with: bars(&[(0, 8.0, 12.0, 7.0, 11.0, 1.0)]),
            }],
            vec![Change::Revise {
                rows: 0..2,
                with: bars(&[
                    (0, 8.0, 14.0, 7.0, 13.0, 3.0),
                    (5, 13.0, 15.0, 12.0, 14.0, 3.0),
                ]),
            }],
        ),
        (
            "a bar inserted into the first bucket",
            vec![Change::Revise {
                rows: 2..2,
                with: bars(&[(3, 13.0, 20.0, 13.0, 13.0, 1.0)]),
            }],
            vec![Change::Revise {
                rows: 0..2,
                with: bars(&[
                    (0, 10.0, 20.0, 9.0, 13.0, 4.0),
                    (5, 13.0, 15.0, 12.0, 14.0, 3.0),
                ]),
            }],
        ),
        (
            "older bars added before the first",
            vec![Change::Revise {
                rows: 0..0,
                with: bars(&[
                    (-7, 8.0, 9.0, 7.0, 8.5, 1.0),
                    (-3, 9.0, 10.0, 8.0, 9.5, 2.0),
                ]),
            }],
            vec![Change::Revise {
                rows: 0..2,
                with: bars(&[
                    (-10, 8.0, 9.0, 7.0, 8.5, 1.0),
                    (-5, 9.0, 10.0, 8.0, 9.5, 2.0),
                    FIRST_OUTPUT[0],
                    FIRST_OUTPUT[1],
                ]),
            }],
        ),
        (
            "a new input",
            vec![Change::Reset(bars(&[(7, 1.0, 2.0, 0.5, 1.5, 9.0)]))],
            vec![Change::Reset(bars(&[(5, 1.0, 2.0, 0.5, 1.5, 9.0)]))],
        ),
    ];
    for (case, batch, expected) in cases {
        assert_eq!(sent_after_first_bars(batch), expected, "{case}");
    }
}

#[test]
fn a_removed_bar_resends_its_bucket_unless_it_was_alone() {
    let cases = [
        (
            "a removed bar that shared its bucket",
            vec![Change::Revise {
                rows: 1..2,
                with: bars(&[]),
            }],
            vec![Change::Revise {
                rows: 0..2,
                with: bars(&[
                    (0, 10.0, 12.0, 9.0, 11.0, 1.0),
                    (5, 13.0, 15.0, 12.0, 14.0, 3.0),
                ]),
            }],
        ),
        (
            "a removed bar that was alone in its bucket",
            vec![Change::Revise {
                rows: 2..3,
                with: bars(&[]),
            }],
            vec![Change::Revise {
                rows: 1..2,
                with: bars(&[]),
            }],
        ),
    ];
    for (case, batch, expected) in cases {
        assert_eq!(sent_after_first_bars(batch), expected, "{case}");
    }
}

#[test]
fn it_resets_when_it_starts_over() {
    let mut graph = ResampleGraph::new([vec![Change::Reset(bars(&FIRST_BARS))]]);
    graph.step();
    graph.graph.disconnect(graph.resample.input(0));
    graph
        .graph
        .connect(graph.source.output(0), graph.resample.input(0))
        .unwrap();
    graph.step();
    assert_eq!(
        graph.last_sent(),
        vec![Change::Reset(bars(&FIRST_OUTPUT))],
        "rewiring the input makes it start over"
    );
    assert_eq!(graph.seen.borrow().len(), 2, "one reset per update");
}

#[test]
fn it_needs_every_bar_column() {
    let closes_only = Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(vec![Timestamp(0)])),
            Column::new("close", ColumnValues::F64(vec![1.0])),
        ],
        Some("time"),
    )
    .unwrap();
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([vec![Change::Reset(closes_only)]]),
        describe("source"),
    );
    let resample = graph.add_node(Box::new(Resample::new(5).unwrap()), describe("resample"));
    assert!(
        matches!(
            graph.connect(source.output(0), resample.input(0)),
            Err(ConnectError::Mismatch { .. })
        ),
        "bars with only a close"
    );
}

#[test]
fn a_bucket_before_the_earliest_timestamp_is_an_error() {
    let mut graph = Graph::new();
    let earliest = bars(&[(i64::MIN, 1.0, 1.0, 1.0, 1.0, 1.0)]);
    let source = graph.add_node(script([vec![Change::Reset(earliest)]]), describe("source"));
    let resample = graph.add_node(Box::new(Resample::new(5).unwrap()), describe("resample"));
    graph.connect(source.output(0), resample.input(0)).unwrap();
    graph.wake(source);
    assert!(
        graph.step(Timestamp(0)).is_err(),
        "the bucket would start at i64::MIN - 2"
    );
    assert_eq!(graph.output(resample.output(0)), None, "nothing is sent");
}

/// The property T2 must have (DESIGN §10): streaming changes through a resample gives the same
/// bars, to the bit, as resampling the whole input.
#[test]
fn streaming_gives_the_same_bars_as_resampling_the_whole_input() {
    let mut incremental_changes = 0;
    for seed in 0..30 {
        let (batches, inputs) = random_batches(seed, 40);
        let mut streamed = ResampleGraph::new(batches);
        for (step, input) in inputs.into_iter().enumerate() {
            streamed.step();
            let mut whole = ResampleGraph::new([vec![Change::Reset(input)]]);
            whole.step();
            assert_eq!(
                streamed.output(),
                whole.output(),
                "seed {seed}, step {step}: streamed and resampled bars differ"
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
    // Otherwise the resample might only ever have reset or revised, and the cheap paths would
    // go untested. The 30 seeds give 473.
    assert!(
        incremental_changes > 300,
        "the resample sent only {incremental_changes} appends and updates"
    );
}

/// `steps` batches of one to three random changes to a series of bars, starting with a reset,
/// and the series after each batch.
fn random_batches(seed: u64, steps: usize) -> (Vec<Vec<Change>>, Vec<Dataset>) {
    let mut rng = Rng::new(seed);
    let mut input = bars(&[]);
    let mut batches = Vec::new();
    let mut inputs = Vec::new();
    for step in 0..steps {
        let mut batch = Vec::new();
        for _ in 0..=below(&mut rng, 3) {
            let change = if step == 0 && batch.is_empty() {
                Change::Reset(random_bars(&mut rng, 0, 7))
            } else {
                random_change(&mut rng, &input)
            };
            change.apply(&mut input).unwrap();
            batch.push(change);
        }
        batches.push(batch);
        inputs.push(input.clone());
    }
    (batches, inputs)
}

/// A random change that fits `input`: mostly appends and updates of the last bar, as a live
/// feed sends, with some revises and the odd reset.
fn random_change(rng: &mut Rng, input: &Dataset) -> Change {
    let times = time_values(input);
    let len = times.len();
    let next_time = times.last().map_or(0, |last| last + 1);
    match (below(rng, 10), times.last()) {
        (0, _) => Change::Reset(random_bars(rng, 0, 7)),
        (1..=4, _) => Change::Append(random_bars(rng, next_time, 3)),
        (5..=7, Some(&last)) => Change::UpdateLast(bars(&[random_bar(rng, last)])),
        // Replaces rows `start..end` with bars timed between their neighbours, so the input
        // stays sorted. An empty input gets a revise in place of an update of its last bar.
        _ => {
            let start = below(rng, len + 1);
            let count = below(rng, 4);
            let end = start + below(rng, len - start + 1);
            let before = start.checked_sub(1).and_then(|row| times.get(row));
            let earliest = before.copied().unwrap_or(0);
            let latest = times.get(end).copied().unwrap_or(earliest + 20);
            Change::Revise {
                rows: start..end,
                with: random_bars_between(rng, earliest, latest, count),
            }
        }
    }
}

/// Up to `most` bars from `first`, each one to three time units after the one before, so some
/// share a bucket and some start one.
fn random_bars(rng: &mut Rng, first: i64, most: usize) -> Dataset {
    let count = below(rng, most + 1);
    let mut time = first;
    let rows: Vec<Row> = (0..count)
        .map(|_| {
            let row = random_bar(rng, time);
            time += 1 + i64::try_from(below(rng, 3)).unwrap();
            row
        })
        .collect();
    bars(&rows)
}

/// `count` bars at sorted random times from `earliest` to `latest`.
fn random_bars_between(rng: &mut Rng, earliest: i64, latest: i64, count: usize) -> Dataset {
    let span = u64::try_from(latest - earliest + 1).unwrap();
    let mut times: Vec<i64> = (0..count)
        .map(|_| earliest + i64::try_from(rng.next_u64() % span).unwrap())
        .collect();
    times.sort_unstable();
    let rows: Vec<Row> = times.into_iter().map(|t| random_bar(rng, t)).collect();
    bars(&rows)
}

/// A bar at `time` with random prices and volume.
fn random_bar(rng: &mut Rng, time: i64) -> Row {
    let open = 100.0 + 10.0 * rng.next_f64();
    let close = 100.0 + 10.0 * rng.next_f64();
    let high = open.max(close) + rng.next_f64();
    let low = open.min(close) - rng.next_f64();
    (time, open, high, low, close, 1000.0 * rng.next_f64())
}

/// A random number from 0 to `n - 1`.
fn below(rng: &mut Rng, n: usize) -> usize {
    usize::try_from(rng.next_u64() % u64::try_from(n).unwrap()).unwrap()
}

/// The times in the key of `input`.
fn time_values(input: &Dataset) -> Vec<i64> {
    match input.key().map(|key| &key.values) {
        Some(ColumnValues::Timestamp(times)) => times.iter().map(|t| t.0).collect(),
        other => panic!("expected a time key, got {other:?}"),
    }
}

#[test]
fn a_missing_value_is_skipped() {
    let mut input = bars(&FIRST_BARS);
    for (column, row, placeholder) in [
        ("open", 0, 1000.0),
        ("volume", 0, 1000.0),
        ("high", 1, 1000.0),
        ("low", 1, -1000.0),
        ("close", 1, 1000.0),
    ] {
        input = with_missing(&input, column, &[row], placeholder);
    }
    let mut graph = ResampleGraph::new([vec![Change::Reset(input)]]);
    graph.step();
    assert_eq!(
        graph.output(),
        Some(&bars(&[
            (0, 11.0, 12.0, 9.0, 11.0, 2.0),
            (5, 13.0, 15.0, 12.0, 14.0, 3.0),
        ])),
        "the bucket at 0 takes each value from the row that has it"
    );
}

#[test]
fn a_value_no_row_of_its_bucket_has_is_missing() {
    let input = with_missing(&bars(&FIRST_BARS), "volume", &[2], 1000.0);
    let mut graph = ResampleGraph::new([vec![Change::Reset(input)]]);
    graph.step();
    assert_eq!(
        graph.output(),
        Some(&with_missing(&bars(&FIRST_OUTPUT), "volume", &[1], 0.0)),
        "the bucket at 5 has one row, which has no volume"
    );
}

#[test]
fn each_column_keeps_its_metadata() {
    let usd = |precision| ColumnMeta {
        precision,
        unit: Unit::Label(String::from("USD")),
        licence: Licence {
            export: LicenceRule::Allowed,
            redistribute: LicenceRule::Forbidden,
        },
    };
    // A different precision for each column, so a column given another's metadata shows.
    let metas = [
        ("open", usd(Precision::Decimals(1))),
        ("high", usd(Precision::Decimals(2))),
        ("low", usd(Precision::Decimals(3))),
        ("close", usd(Precision::Step(0.25))),
        (
            "volume",
            ColumnMeta {
                unit: Unit::Label(String::from("BTC")),
                ..ColumnMeta::default()
            },
        ),
    ];
    let [first, second, third] = FIRST_BARS;
    let mut graph = ResampleGraph::new([
        vec![Change::Reset(with_meta(&bars(&[first, second]), &metas))],
        vec![Change::Append(with_meta(&bars(&[third]), &metas))],
    ]);
    graph.step();
    graph.step();
    let sent = graph.last_sent();
    let [Change::Append(rows)] = sent.as_slice() else {
        panic!("expected an append, got {sent:?}");
    };
    for (name, meta) in &metas {
        assert_eq!(&meta_of(graph.output().unwrap(), name), meta, "{name}");
        assert_eq!(&meta_of(rows, name), meta, "{name} in the appended bar");
    }
    assert_eq!(
        meta_of(rows, "time"),
        ColumnMeta::default(),
        "the bucket times"
    );
}

#[test]
fn a_bar_in_a_later_bucket_goes_out_after_the_bars_it_follows() {
    let mut graph = ResampleGraph::new([
        vec![Change::Reset(bars(&FIRST_BARS))],
        // Another bar in the bucket at 5, so the bars sent end where this update left them.
        vec![Change::Append(bars(&[(6, 14.0, 16.0, 13.0, 15.0, 4.0)]))],
        vec![Change::Revise {
            rows: 0..4,
            with: bars(&[
                (0, 10.0, 12.0, 9.0, 11.0, 1.0),
                (10, 15.0, 15.0, 15.0, 15.0, 1.0),
            ]),
        }],
    ]);
    graph.step();
    graph.step();
    graph.step();
    let sent = graph.last_sent();
    // The input's change rewrites history, so the graph sends the new bar on as a revise of no
    // rows at the end. It still goes out apart from the bars before it.
    assert_eq!(
        sent,
        vec![
            Change::Revise {
                rows: 0..2,
                with: bars(&[(0, 10.0, 12.0, 9.0, 11.0, 1.0)]),
            },
            Change::Revise {
                rows: 1..1,
                with: bars(&[(10, 15.0, 15.0, 15.0, 15.0, 1.0)]),
            },
        ],
        "the bucket at 10 comes after the last bucket sent, at 5"
    );
}
