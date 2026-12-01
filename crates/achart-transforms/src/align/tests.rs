use super::{Align, AlignError};
use crate::test_support::{Probe, script};
use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Graph, Input, Node,
    NodeId, Rng, StrValues, Timestamp, Validity,
};
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

/// Rows of input 0, by time alone.
fn times(rows: &[i64]) -> Dataset {
    Dataset::new(
        vec![Column::new(
            "time",
            ColumnValues::Timestamp(rows.iter().copied().map(Timestamp).collect()),
        )],
        Some("time"),
    )
    .unwrap()
}

/// Rows of input 1, as `(time, close)`, keyed by `t` so the output's key name can't come from it.
fn closes(rows: &[(i64, f64)]) -> Dataset {
    Dataset::new(
        vec![
            Column::new(
                "t",
                ColumnValues::Timestamp(rows.iter().map(|row| Timestamp(row.0)).collect()),
            ),
            Column::new(
                "close",
                ColumnValues::F64(rows.iter().map(|row| row.1).collect()),
            ),
        ],
        Some("t"),
    )
    .unwrap()
}

/// Output rows as `(time, close)`, with the close missing where it is `None`.
fn aligned(rows: &[(i64, Option<f64>)]) -> Dataset {
    Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(rows.iter().map(|row| Timestamp(row.0)).collect()),
            ),
            Column::with_validity(
                "close",
                ColumnValues::F64(rows.iter().map(|row| row.1.unwrap_or(0.0)).collect()),
                Validity::from_bools(rows.iter().map(|row| row.1.is_some())),
            ),
        ],
        Some("time"),
    )
    .unwrap()
}

/// An alignment that takes `close`.
fn align_close() -> Align {
    Align::new(vec![ColumnSpec::new("close", ColumnType::F64)]).unwrap()
}

/// Which sources to wake in a step.
#[derive(Clone, Copy, Debug)]
enum Wake {
    Primary,
    Other,
    Both,
}

/// Two scripts feeding an alignment of `close`, whose output goes to a probe.
struct AlignGraph {
    graph: Graph,
    primary: NodeId,
    other: NodeId,
    align: NodeId,
    seen: Rc<RefCell<Vec<Vec<Change>>>>,
}

impl AlignGraph {
    fn new(
        primary: impl IntoIterator<Item = Vec<Change>>,
        other: impl IntoIterator<Item = Vec<Change>>,
    ) -> Self {
        let mut graph = Graph::new();
        let primary = graph.add_node(script(primary));
        let other = graph.add_node(script(other));
        let align = graph.add_node(Box::new(align_close()));
        let probe = Probe::default();
        let seen = Rc::clone(&probe.seen);
        let probe = graph.add_node(Box::new(probe));
        graph.connect(primary.output(0), align.input(0)).unwrap();
        graph.connect(other.output(0), align.input(1)).unwrap();
        graph.connect(align.output(0), probe.input(0)).unwrap();
        Self {
            graph,
            primary,
            other,
            align,
            seen,
        }
    }

    /// Sends the next batch of the sources in `wake` through.
    fn step(&mut self, wake: Wake) {
        if matches!(wake, Wake::Primary | Wake::Both) {
            self.graph.wake(self.primary);
        }
        if matches!(wake, Wake::Other | Wake::Both) {
            self.graph.wake(self.other);
        }
        self.graph.step(Timestamp(0)).unwrap();
    }

    /// The aligned rows.
    fn output(&self) -> Option<&Dataset> {
        self.graph.output(self.align.output(0))
    }

    /// What the alignment sent in the last step it updated in.
    fn last_sent(&self) -> Vec<Change> {
        self.seen.borrow().last().cloned().unwrap_or_default()
    }

    /// The changes in the probe's `n`th update, counting from 0. The probe updates only in
    /// steps where the alignment sends something.
    fn sent_in_update(&self, n: usize) -> Vec<Change> {
        self.seen.borrow().get(n).cloned().unwrap_or_default()
    }
}

/// Times of input 0 to start from.
const FIRST_TIMES: [i64; 5] = [1, 2, 5, 7, 10];

/// Rows of input 1 to start from, with two at time 5.
const FIRST_CLOSES: [(i64, f64); 4] = [(2, 20.0), (5, 50.0), (5, 51.0), (8, 80.0)];

/// What [`FIRST_TIMES`] take from [`FIRST_CLOSES`].
const FIRST_OUTPUT: [(i64, Option<f64>); 5] = [
    (1, None),
    (2, Some(20.0)),
    (5, Some(51.0)),
    (7, Some(51.0)),
    (10, Some(80.0)),
];

/// What the alignment sends for `primary` and `other` in one step, after a first step of
/// [`FIRST_TIMES`] and [`FIRST_CLOSES`]. Also checks that the output then matches a fresh
/// alignment of the whole inputs.
fn sent_after_first_rows(primary: Vec<Change>, other: Vec<Change>) -> Vec<Change> {
    let mut whole_primary = times(&FIRST_TIMES);
    let mut whole_other = closes(&FIRST_CLOSES);
    for change in &primary {
        change.apply(&mut whole_primary).unwrap();
    }
    for change in &other {
        change.apply(&mut whole_other).unwrap();
    }
    let mut graph = AlignGraph::new(
        [vec![Change::Reset(times(&FIRST_TIMES))], primary],
        [vec![Change::Reset(closes(&FIRST_CLOSES))], other],
    );
    graph.step(Wake::Both);
    graph.step(Wake::Both);
    assert_eq!(
        graph.output(),
        Some(&align_from_scratch(
            align_close(),
            &whole_primary,
            &whole_other
        )),
        "{whole_primary:?} and {whole_other:?}: as if aligned from scratch"
    );
    graph.sent_in_update(1)
}

/// What `align`, new, makes of `primary` and `other`.
fn align_from_scratch(mut align: Align, primary: &Dataset, other: &Dataset) -> Dataset {
    let mut rng = Rng::new(0);
    let mut context = Context::new(Timestamp(0), &mut rng, true);
    let inputs = [
        Input {
            dataset: primary,
            changes: &[],
        },
        Input {
            dataset: other,
            changes: &[],
        },
    ];
    let mut outputs = align.update(&mut context, &inputs).unwrap();
    match outputs.pop().and_then(|mut changes| changes.pop()) {
        Some(Change::Reset(dataset)) => dataset,
        other => panic!("a new alignment resets, got {other:?}"),
    }
}

#[test]
fn columns_need_distinct_names_other_than_time() {
    let cases = [
        (
            "two columns called close",
            vec![
                ColumnSpec::new("close", ColumnType::F64),
                ColumnSpec::new("close", ColumnType::I64),
            ],
            Some(AlignError::DuplicateColumn {
                column: String::from("close"),
            }),
        ),
        (
            "a column called time",
            vec![ColumnSpec::new("time", ColumnType::Timestamp)],
            Some(AlignError::KeyName),
        ),
        (
            "two different columns",
            vec![
                ColumnSpec::new("open", ColumnType::F64),
                ColumnSpec::new("close", ColumnType::F64),
            ],
            None,
        ),
    ];
    for (case, columns, expected) in cases {
        assert_eq!(Align::new(columns).err(), expected, "{case}");
    }
}

#[test]
fn errors_name_the_column() {
    let cases = [
        (
            AlignError::DuplicateColumn {
                column: String::from("close"),
            },
            "two columns to align are named `close`",
        ),
        (
            AlignError::KeyName,
            "a column to align is named `time`, like the output's key",
        ),
    ];
    for (error, expected) in cases {
        assert_eq!(error.to_string(), expected, "{error:?}");
    }
}

#[test]
fn each_row_takes_the_last_row_at_or_before_it() {
    let mut graph = AlignGraph::new(
        [vec![Change::Reset(times(&FIRST_TIMES))]],
        [vec![Change::Reset(closes(&FIRST_CLOSES))]],
    );
    graph.step(Wake::Both);
    assert_eq!(
        graph.output(),
        Some(&aligned(&FIRST_OUTPUT)),
        "row 1 has no earlier row, row 5 takes the last of two, row 7 the one before it"
    );
    assert_eq!(
        graph.last_sent(),
        vec![Change::Reset(aligned(&FIRST_OUTPUT))],
        "the first update is a reset"
    );
}

#[test]
fn a_missing_value_stays_missing() {
    let other = Dataset::new(
        vec![
            Column::new(
                "t",
                ColumnValues::Timestamp(vec![Timestamp(1), Timestamp(3)]),
            ),
            Column::with_validity(
                "close",
                ColumnValues::F64(vec![10.0, 7.0]),
                Validity::from_bools([true, false]),
            ),
        ],
        Some("t"),
    )
    .unwrap();
    assert_eq!(
        align_from_scratch(align_close(), &times(&[0, 2, 4]), &other),
        aligned(&[(0, None), (2, Some(10.0)), (4, None)]),
        "row 4 takes row 3, whose close is missing"
    );
}

#[test]
fn every_column_type_is_taken() {
    let other = Dataset::new(
        vec![
            Column::new(
                "t",
                ColumnValues::Timestamp(vec![Timestamp(1), Timestamp(3)]),
            ),
            Column::new("count", ColumnValues::I64(vec![4, 6])),
            Column::new(
                "opened",
                ColumnValues::Timestamp(vec![Timestamp(-1), Timestamp(2)]),
            ),
            Column::new("up", ColumnValues::Bool(vec![true, true])),
            Column::new(
                "symbol",
                ColumnValues::Str(StrValues::from_strs(["AAA", "BBB"]).unwrap()),
            ),
        ],
        Some("t"),
    )
    .unwrap();
    let align = Align::new(vec![
        ColumnSpec::new("count", ColumnType::I64),
        ColumnSpec::new("opened", ColumnType::Timestamp),
        ColumnSpec::new("up", ColumnType::Bool),
        ColumnSpec::new("symbol", ColumnType::Str),
    ])
    .unwrap();
    let missing_first = || Validity::from_bools([false, true, true]);
    let expected = Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(vec![Timestamp(0), Timestamp(1), Timestamp(3)]),
            ),
            Column::with_validity("count", ColumnValues::I64(vec![0, 4, 6]), missing_first()),
            Column::with_validity(
                "opened",
                ColumnValues::Timestamp(vec![Timestamp(0), Timestamp(-1), Timestamp(2)]),
                missing_first(),
            ),
            Column::with_validity(
                "up",
                ColumnValues::Bool(vec![false, true, true]),
                missing_first(),
            ),
            Column::with_validity(
                "symbol",
                ColumnValues::Str(StrValues::from_strs(["", "AAA", "BBB"]).unwrap()),
                missing_first(),
            ),
        ],
        Some("time"),
    )
    .unwrap();
    assert_eq!(
        align_from_scratch(align, &times(&[0, 1, 3]), &other),
        expected,
        "each type, with placeholders 0, 0, false and an empty string"
    );
}

#[test]
fn new_rows_of_input_0_are_appended() {
    let cases = [
        (
            "an appended row",
            vec![Change::Append(times(&[11, 12]))],
            vec![Change::Append(aligned(&[
                (11, Some(80.0)),
                (12, Some(80.0)),
            ]))],
        ),
        (
            "an updated last row",
            vec![Change::UpdateLast(times(&[9]))],
            vec![Change::UpdateLast(aligned(&[(9, Some(80.0))]))],
        ),
        (
            "a revised row",
            vec![Change::Revise {
                rows: 1..2,
                with: times(&[3, 4]),
            }],
            vec![Change::Revise {
                rows: 1..5,
                with: aligned(&[
                    (3, Some(20.0)),
                    (4, Some(20.0)),
                    (5, Some(51.0)),
                    (7, Some(51.0)),
                    (10, Some(80.0)),
                ]),
            }],
        ),
    ];
    for (case, primary, expected) in cases {
        assert_eq!(
            sent_after_first_rows(primary, Vec::new()),
            expected,
            "{case}"
        );
    }
}

#[test]
fn changes_to_input_1_resend_the_rows_that_can_take_them() {
    let cases = [
        (
            "a row after every time of input 0",
            vec![Change::Append(closes(&[(11, 110.0)]))],
            vec![],
        ),
        (
            "a row before the last time of input 0",
            vec![Change::Append(closes(&[(9, 90.0)]))],
            vec![Change::UpdateLast(aligned(&[(10, Some(90.0))]))],
        ),
        (
            "an updated last row",
            vec![Change::UpdateLast(closes(&[(8, 81.0)]))],
            vec![Change::UpdateLast(aligned(&[(10, Some(81.0))]))],
        ),
        (
            "a row moved later",
            vec![Change::Revise {
                rows: 0..1,
                with: closes(&[(3, 30.0)]),
            }],
            vec![Change::Revise {
                rows: 1..5,
                with: aligned(&[
                    (2, None),
                    (5, Some(51.0)),
                    (7, Some(51.0)),
                    (10, Some(80.0)),
                ]),
            }],
        ),
        (
            "a row inserted late, at a time of input 0",
            vec![Change::Revise {
                rows: 3..3,
                with: closes(&[(7, 70.0)]),
            }],
            vec![Change::Revise {
                rows: 3..5,
                with: aligned(&[(7, Some(70.0)), (10, Some(80.0))]),
            }],
        ),
        (
            "a row removed",
            vec![Change::Revise {
                rows: 2..3,
                with: closes(&[]),
            }],
            vec![Change::Revise {
                rows: 2..5,
                with: aligned(&[(5, Some(50.0)), (7, Some(50.0)), (10, Some(80.0))]),
            }],
        ),
    ];
    for (case, other, expected) in cases {
        assert_eq!(sent_after_first_rows(Vec::new(), other), expected, "{case}");
    }
}

#[test]
fn changes_to_both_inputs_resend_from_the_first_row_either_reaches() {
    let cases = [
        (
            "input 0 reaches further back",
            vec![Change::UpdateLast(times(&[9]))],
            vec![Change::Append(closes(&[(11, 110.0)]))],
            vec![Change::UpdateLast(aligned(&[(9, Some(80.0))]))],
        ),
        (
            "input 1 reaches further back",
            vec![Change::Append(times(&[12]))],
            vec![Change::Append(closes(&[(9, 90.0)]))],
            vec![Change::Revise {
                rows: 4..5,
                with: aligned(&[(10, Some(90.0)), (12, Some(90.0))]),
            }],
        ),
        (
            "a new input 0",
            vec![Change::Reset(times(&[6]))],
            vec![Change::Append(closes(&[(9, 90.0)]))],
            vec![Change::Reset(aligned(&[(6, Some(51.0))]))],
        ),
        (
            "a new input 1",
            vec![Change::Append(times(&[12]))],
            vec![Change::Reset(closes(&[(4, 40.0)]))],
            vec![Change::Reset(aligned(&[
                (1, None),
                (2, None),
                (5, Some(40.0)),
                (7, Some(40.0)),
                (10, Some(40.0)),
                (12, Some(40.0)),
            ]))],
        ),
    ];
    for (case, primary, other, expected) in cases {
        assert_eq!(sent_after_first_rows(primary, other), expected, "{case}");
    }
}

#[test]
fn the_output_does_not_depend_on_which_input_updates_first() {
    // Bars of a shorter period on input 0 and a longer one on input 1, each growing a row and
    // revising an earlier one.
    let primary = [
        vec![Change::Reset(times(&[0, 1, 2, 3]))],
        vec![Change::Append(times(&[4, 5]))],
        vec![Change::Revise {
            rows: 2..3,
            with: times(&[2]),
        }],
    ];
    let other = [
        vec![Change::Reset(closes(&[(0, 1.0), (2, 2.0)]))],
        vec![Change::Append(closes(&[(4, 3.0)]))],
        vec![Change::Revise {
            rows: 0..1,
            with: closes(&[(1, 1.5)]),
        }],
    ];
    let orders: [(&str, &[Wake]); 3] = [
        ("together", &[Wake::Both, Wake::Both, Wake::Both]),
        (
            "input 0 first",
            &[
                Wake::Both,
                Wake::Primary,
                Wake::Other,
                Wake::Primary,
                Wake::Other,
            ],
        ),
        (
            "input 1 first",
            &[
                Wake::Both,
                Wake::Other,
                Wake::Other,
                Wake::Primary,
                Wake::Primary,
            ],
        ),
    ];
    let expected = aligned(&[
        (0, None),
        (1, Some(1.5)),
        (2, Some(2.0)),
        (3, Some(2.0)),
        (4, Some(3.0)),
        (5, Some(3.0)),
    ]);
    for (order, steps) in orders {
        let mut graph = AlignGraph::new(primary.clone(), other.clone());
        for &wake in steps {
            graph.step(wake);
        }
        assert_eq!(graph.output(), Some(&expected), "{order}");
    }
}

#[test]
fn it_resets_when_it_starts_over() {
    let mut graph = AlignGraph::new(
        [vec![Change::Reset(times(&FIRST_TIMES))]],
        [vec![Change::Reset(closes(&FIRST_CLOSES))]],
    );
    graph.step(Wake::Both);
    graph.graph.disconnect(graph.align.input(1));
    graph
        .graph
        .connect(graph.other.output(0), graph.align.input(1))
        .unwrap();
    graph.step(Wake::Both);
    assert_eq!(
        graph.last_sent(),
        vec![Change::Reset(aligned(&FIRST_OUTPUT))],
        "rewiring an input makes it start over"
    );
    assert_eq!(graph.seen.borrow().len(), 2, "one reset per update");
}

#[test]
fn it_needs_two_inputs_with_time_keys_and_the_columns() {
    let no_key = Dataset::new(
        vec![Column::new("close", ColumnValues::F64(vec![1.0]))],
        None,
    )
    .unwrap();
    let wrong_type = Dataset::new(
        vec![
            Column::new("t", ColumnValues::Timestamp(vec![Timestamp(0)])),
            Column::new("close", ColumnValues::I64(vec![1])),
        ],
        Some("t"),
    )
    .unwrap();
    let primary = times(&[0]);
    let other = closes(&[(0, 1.0)]);
    let cases: [(&str, Vec<&Dataset>, &str); 5] = [
        (
            "one input",
            vec![&primary],
            "an alignment has two inputs, got 1",
        ),
        (
            "input 0 without a key",
            vec![&no_key, &other],
            "input 0 has no time key",
        ),
        (
            "input 1 without a key",
            vec![&primary, &no_key],
            "input 1 has no time key",
        ),
        (
            "input 1 without close",
            vec![&primary, &primary],
            "input 1 has no F64 column `close`",
        ),
        (
            "input 1 with an i64 close",
            vec![&primary, &wrong_type],
            "input 1 has no F64 column `close`",
        ),
    ];
    for (case, datasets, message) in cases {
        let inputs: Vec<Input<'_>> = datasets
            .into_iter()
            .map(|dataset| Input {
                dataset,
                changes: &[],
            })
            .collect();
        let mut rng = Rng::new(0);
        let mut context = Context::new(Timestamp(0), &mut rng, true);
        let error = align_close().update(&mut context, &inputs).unwrap_err();
        assert_eq!(error.message, message, "{case}");
    }
}

#[test]
fn ports_describe_the_columns() {
    let align = align_close();
    let close = ColumnSpec::new("close", ColumnType::F64);
    assert_eq!(
        align.inputs(),
        vec![
            achart_core::Schema {
                columns: Vec::new(),
                key: Some(ColumnType::Timestamp),
            },
            achart_core::Schema {
                columns: vec![close.clone()],
                key: Some(ColumnType::Timestamp),
            },
        ],
        "input 0 needs only times, input 1 the close too"
    );
    assert_eq!(
        align.outputs(),
        vec![achart_core::Schema {
            columns: vec![ColumnSpec::new("time", ColumnType::Timestamp), close],
            key: Some(ColumnType::Timestamp),
        }],
        "the output has the times and the close"
    );
}
