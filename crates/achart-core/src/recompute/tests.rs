use super::{Recompute, Recomputed, changes_between};
use crate::change::Change;
use crate::column::{Column, ColumnType, ColumnValues, StrValues, Timestamp};
use crate::dataset::Dataset;
use crate::description::NodeDescription;
use crate::graph::{Context, Graph, Input, Node, NodeError, NodeId, RunError};
use crate::meta::LicenceRule;
use crate::schema::{ColumnSpec, Schema};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

/// A description for a node the test builds itself. Nothing builds it again from this.
fn describe(kind: &str) -> NodeDescription {
    NodeDescription {
        kind: kind.to_owned(),
        settings: Vec::new(),
        settings_version: 1,
    }
}

/// `t` and `close`, keyed by `t`.
fn bars_schema() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("t", ColumnType::Timestamp),
            ColumnSpec::new("close", ColumnType::F64),
        ],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

/// Bars keyed by `t`, one per `(t, close)` pair.
fn bars(pairs: &[(i64, f64)]) -> Dataset {
    let times = pairs.iter().map(|&(t, _)| Timestamp(t)).collect();
    let closes = pairs.iter().map(|&(_, close)| close).collect();
    Dataset::new(
        vec![
            Column::new("t", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(closes)),
        ],
        Some("t"),
    )
    .unwrap()
}

/// Checks that `changes_between` turns each case's old dataset into its new one with the
/// expected changes.
fn check_changes_between(
    cases: impl IntoIterator<Item = (&'static str, Option<Dataset>, Dataset, Vec<Change>)>,
) {
    for (case, old, new, expected) in cases {
        let changes = changes_between(old.as_ref(), &new);
        // `Change` compares floats with `==`, so compare the debug text to let NaN match.
        assert_eq!(
            alloc::format!("{changes:?}"),
            alloc::format!("{expected:?}"),
            "{case}"
        );
    }
}

#[test]
fn changes_between_appends_and_updates_the_last_row() {
    let one_two = bars(&[(1, 1.0), (2, 2.0)]);
    let cases = [
        (
            "nothing sent yet",
            None,
            one_two.clone(),
            vec![Change::Reset(one_two.clone())],
        ),
        (
            "nothing changed",
            Some(one_two.clone()),
            one_two.clone(),
            vec![],
        ),
        ("both empty", Some(bars(&[])), bars(&[]), vec![]),
        (
            "new rows",
            Some(bars(&[(1, 1.0)])),
            bars(&[(1, 1.0), (2, 2.0), (3, 3.0)]),
            vec![Change::Append(bars(&[(2, 2.0), (3, 3.0)]))],
        ),
        (
            "first rows",
            Some(bars(&[])),
            bars(&[(1, 1.0)]),
            vec![Change::Append(bars(&[(1, 1.0)]))],
        ),
        (
            "a new last row",
            Some(one_two.clone()),
            bars(&[(1, 1.0), (2, 5.0)]),
            vec![Change::UpdateLast(bars(&[(2, 5.0)]))],
        ),
        (
            "a new only row",
            Some(bars(&[(1, 1.0)])),
            bars(&[(1, 5.0)]),
            vec![Change::UpdateLast(bars(&[(1, 5.0)]))],
        ),
        (
            "a NaN that stayed",
            Some(bars(&[(1, f64::NAN)])),
            bars(&[(1, f64::NAN)]),
            vec![],
        ),
    ];
    check_changes_between(cases);
}

#[test]
fn changes_between_revises_from_the_first_row_that_differs() {
    let one_two = bars(&[(1, 1.0), (2, 2.0)]);
    let cases = [
        (
            "a changed middle row",
            Some(bars(&[(1, 1.0), (2, 2.0), (3, 3.0)])),
            bars(&[(1, 1.0), (2, 9.0), (3, 3.0)]),
            vec![Change::Revise {
                rows: 1..3,
                with: bars(&[(2, 9.0), (3, 3.0)]),
            }],
        ),
        (
            "an older row added before the first",
            Some(one_two.clone()),
            bars(&[(0, 5.0), (1, 1.0), (2, 2.0)]),
            vec![Change::Revise {
                rows: 0..2,
                with: bars(&[(0, 5.0), (1, 1.0), (2, 2.0)]),
            }],
        ),
        (
            "a removed last row",
            Some(one_two.clone()),
            bars(&[(1, 1.0)]),
            vec![Change::Revise {
                rows: 1..2,
                with: bars(&[]),
            }],
        ),
        (
            "a row put in before the last",
            Some(bars(&[(1, 1.0), (3, 3.0)])),
            bars(&[(1, 1.0), (2, 2.0), (3, 3.0)]),
            vec![Change::Revise {
                rows: 1..2,
                with: bars(&[(2, 2.0), (3, 3.0)]),
            }],
        ),
    ];
    check_changes_between(cases);
}

#[test]
fn changes_between_appends_the_rows_after_the_last_row_sent() {
    let one_two = bars(&[(1, 1.0), (2, 2.0)]);
    let cases = [
        (
            "a changed last row and a new one",
            Some(one_two.clone()),
            bars(&[(1, 1.0), (2, 5.0), (3, 3.0)]),
            vec![
                Change::UpdateLast(bars(&[(2, 5.0)])),
                Change::Append(bars(&[(3, 3.0)])),
            ],
        ),
        (
            "a changed middle row and a new one",
            Some(bars(&[(1, 1.0), (2, 2.0), (3, 3.0)])),
            bars(&[(1, 1.0), (2, 9.0), (3, 3.0), (4, 4.0)]),
            vec![
                Change::Revise {
                    rows: 1..3,
                    with: bars(&[(2, 9.0), (3, 3.0)]),
                },
                Change::Append(bars(&[(4, 4.0)])),
            ],
        ),
        (
            "a last row moved to a later time",
            Some(one_two.clone()),
            bars(&[(1, 1.0), (3, 2.0)]),
            vec![Change::UpdateLast(bars(&[(3, 2.0)]))],
        ),
    ];
    check_changes_between(cases);
}

#[test]
fn changes_between_tells_new_rows_by_their_key() {
    let one_two = bars(&[(1, 1.0), (2, 2.0)]);
    let cases = [
        (
            "another row at the last time",
            Some(one_two.clone()),
            bars(&[(1, 1.0), (2, 2.0), (2, 3.0)]),
            vec![Change::Append(bars(&[(2, 3.0)]))],
        ),
        (
            "a removed middle row and new rows",
            Some(bars(&[(1, 1.0), (2, 2.0), (3, 3.0)])),
            bars(&[(1, 1.0), (3, 3.0), (4, 4.0), (5, 5.0)]),
            vec![
                Change::Revise {
                    rows: 1..3,
                    with: bars(&[(3, 3.0)]),
                },
                Change::Append(bars(&[(4, 4.0), (5, 5.0)])),
            ],
        ),
        (
            "an older row in front and a new row",
            Some(bars(&[(1, 1.0), (2, 2.0), (3, 3.0)])),
            bars(&[(0, 0.0), (1, 1.0), (2, 2.0), (3, 3.0), (4, 4.0)]),
            vec![
                Change::Revise {
                    rows: 0..3,
                    with: bars(&[(0, 0.0), (1, 1.0), (2, 2.0), (3, 3.0)]),
                },
                Change::Append(bars(&[(4, 4.0)])),
            ],
        ),
    ];
    check_changes_between(cases);
}

#[test]
fn changes_between_resets_when_the_columns_differ() {
    let renamed = Dataset::new(
        vec![
            Column::new("t", ColumnValues::Timestamp(vec![Timestamp(1)])),
            Column::new("open", ColumnValues::F64(vec![1.0])),
        ],
        Some("t"),
    )
    .unwrap();
    let new = bars(&[(1, 1.0)]);
    assert_eq!(
        changes_between(Some(&renamed), &new),
        vec![Change::Reset(new)],
        "a column was renamed"
    );
}

#[test]
fn changes_between_resets_when_the_metadata_changes() {
    let old = bars(&[(1, 1.0), (2, 2.0)]);
    let licensed = Dataset::new(
        old.columns()
            .iter()
            .cloned()
            .map(|mut column| {
                column.meta.licence.redistribute = LicenceRule::Forbidden;
                column
            })
            .collect(),
        Some("t"),
    )
    .unwrap();
    assert_eq!(
        changes_between(Some(&old), &licensed),
        vec![Change::Reset(licensed.clone())],
        "the same rows, now forbidding redistribution"
    );
}

#[test]
fn changes_between_sends_strings_with_only_the_rows_they_use() {
    let symbols = |strs: &[&str]| {
        Dataset::new(
            vec![Column::new(
                "symbol",
                ColumnValues::Str(StrValues::from_strs(strs.iter().copied()).unwrap()),
            )],
            None,
        )
        .unwrap()
    };
    let changes = changes_between(
        Some(&symbols(&["BTC", "ETH"])),
        &symbols(&["BTC", "ETH", "SOL"]),
    );
    let [Change::Append(rows)] = changes.as_slice() else {
        panic!("expected one append, got {changes:?}");
    };
    let Some(ColumnValues::Str(strs)) = rows.column("symbol").map(|c| &c.values) else {
        panic!("expected a string column, got {rows:?}");
    };
    assert_eq!(strs.dictionary(), ["SOL"], "only the new row's string");
}

/// A source that sends its next batch of changes each time it updates.
#[derive(Debug)]
struct Script(VecDeque<Vec<Change>>);

impl Node for Script {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![self.0.pop_front().unwrap_or_default()])
    }
}

/// Doubles every close, recomputing all of them each time. Fails while `fail` is set.
#[derive(Debug, Default)]
struct Doubled {
    fail: Rc<Cell<bool>>,
}

impl Recompute for Doubled {
    fn inputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }
    fn recompute(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[&Dataset],
    ) -> Result<Vec<Dataset>, NodeError> {
        if self.fail.get() {
            return Err(NodeError {
                message: "doubling failed".to_owned(),
            });
        }
        let [input] = inputs else {
            panic!("Doubled has one input, got {}", inputs.len());
        };
        let (Some(ColumnValues::Timestamp(times)), Some(ColumnValues::F64(closes))) = (
            input.column("t").map(|c| &c.values),
            input.column("close").map(|c| &c.values),
        ) else {
            panic!("expected t and close, got {input:?}");
        };
        let pairs: Vec<(i64, f64)> = times
            .iter()
            .zip(closes)
            .map(|(t, c)| (t.0, c * 2.0))
            .collect();
        Ok(vec![bars(&pairs)])
    }
}

/// Records the changes it gets, one list per update.
#[derive(Debug, Default)]
struct Probe {
    seen: Rc<RefCell<Vec<Vec<Change>>>>,
}

impl Node for Probe {
    fn inputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }
    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [input] = inputs else {
            panic!("Probe has one input, got {}", inputs.len());
        };
        self.seen.borrow_mut().push(input.changes.to_vec());
        Ok(Vec::new())
    }
}

/// A [`Script`] feeding a [`Doubled`] feeding a [`Probe`], with handles to make the doubler
/// fail and to read what the probe saw.
struct Chain {
    graph: Graph,
    script: NodeId,
    doubled: NodeId,
    fail: Rc<Cell<bool>>,
    seen: Rc<RefCell<Vec<Vec<Change>>>>,
}

fn chain(batches: impl IntoIterator<Item = Vec<Change>>) -> Chain {
    let mut graph = Graph::new();
    let script = graph.add_node(
        Box::new(Script(batches.into_iter().collect())),
        describe("script"),
    );
    let computation = Doubled::default();
    let fail = Rc::clone(&computation.fail);
    let doubled = graph.add_node(Box::new(Recomputed::new(computation)), describe("doubled"));
    let probe = Probe::default();
    let seen = Rc::clone(&probe.seen);
    let probe = graph.add_node(Box::new(probe), describe("probe"));
    graph.connect(script.output(0), doubled.input(0)).unwrap();
    graph.connect(doubled.output(0), probe.input(0)).unwrap();
    Chain {
        graph,
        script,
        doubled,
        fail,
        seen,
    }
}

impl Chain {
    fn step(&mut self) -> Result<(), Vec<RunError>> {
        self.graph.wake(self.script);
        self.graph.step(Timestamp(0))
    }
}

#[test]
fn a_recomputed_node_sends_only_what_changed() {
    let mut chain = chain([
        vec![Change::Reset(bars(&[(1, 1.0), (2, 2.0)]))],
        vec![Change::Append(bars(&[(3, 3.0)]))],
        vec![Change::UpdateLast(bars(&[(3, 7.0)]))],
        // The same last row again, so the output doesn't change.
        vec![Change::UpdateLast(bars(&[(3, 7.0)]))],
    ]);
    for _ in 0..4 {
        chain.step().unwrap();
    }
    assert_eq!(
        *chain.seen.borrow(),
        vec![
            vec![Change::Reset(bars(&[(1, 2.0), (2, 4.0)]))],
            vec![Change::Append(bars(&[(3, 6.0)]))],
            vec![Change::UpdateLast(bars(&[(3, 14.0)]))],
        ],
        "a reset, an append, an update, and nothing for an output that stayed the same"
    );
}

#[test]
fn a_recomputed_node_resets_when_it_starts_over() {
    let mut chain = chain([vec![Change::Reset(bars(&[(1, 1.0)]))]]);
    chain.step().unwrap();
    chain.graph.disconnect(chain.doubled.input(0));
    chain
        .graph
        .connect(chain.script.output(0), chain.doubled.input(0))
        .unwrap();
    chain.step().unwrap();
    assert_eq!(
        *chain.seen.borrow(),
        vec![
            vec![Change::Reset(bars(&[(1, 2.0)]))],
            vec![Change::Reset(bars(&[(1, 2.0)]))],
        ],
        "rewiring the input makes it start over, so it resets though nothing changed"
    );
}

#[test]
fn a_recomputed_node_reports_its_computation_failing() {
    let mut chain = chain([
        vec![Change::Reset(bars(&[(1, 1.0)]))],
        vec![Change::Append(bars(&[(2, 2.0)]))],
        vec![Change::Append(bars(&[(3, 3.0)]))],
    ]);
    chain.step().unwrap();
    chain.fail.set(true);
    let errors = chain.step().unwrap_err();
    assert_eq!(
        errors,
        vec![RunError::Node {
            node: chain.doubled,
            error: NodeError {
                message: "doubling failed".to_owned()
            },
        }],
        "the computation's error"
    );
    chain.fail.set(false);
    chain.step().unwrap();
    assert_eq!(
        chain.seen.borrow().last(),
        Some(&vec![Change::Reset(bars(&[(1, 2.0), (2, 4.0), (3, 6.0)]))]),
        "after failing it starts over with a reset of everything"
    );
}

#[test]
fn a_recomputed_node_has_the_ports_of_its_computation() {
    let node = Recomputed::new(Doubled::default());
    assert_eq!(node.inputs(), vec![bars_schema()], "inputs");
    assert_eq!(node.outputs(), vec![bars_schema()], "outputs");
}

/// Copies its input to port 0, and to port 1 with every close negated.
#[derive(Debug)]
struct CopyAndNegate;

impl Recompute for CopyAndNegate {
    fn inputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_schema(), bars_schema()]
    }
    fn input_is_optional(&self, port: usize) -> bool {
        port == 1
    }
    fn recompute(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[&Dataset],
    ) -> Result<Vec<Dataset>, NodeError> {
        let [input] = inputs else {
            panic!("CopyAndNegate has one input, got {}", inputs.len());
        };
        let (Some(ColumnValues::Timestamp(times)), Some(ColumnValues::F64(closes))) = (
            input.column("t").map(|c| &c.values),
            input.column("close").map(|c| &c.values),
        ) else {
            panic!("expected bars, got {input:?}");
        };
        let negated: Vec<(i64, f64)> = times.iter().zip(closes).map(|(t, c)| (t.0, -c)).collect();
        Ok(vec![(*input).clone(), bars(&negated)])
    }
}

#[test]
fn a_recomputed_node_compares_each_port_with_what_that_port_sent() {
    let mut graph = Graph::new();
    let script = graph.add_node(
        Box::new(Script(
            [
                vec![Change::Reset(bars(&[(1, 1.0)]))],
                vec![Change::Append(bars(&[(2, 2.0)]))],
            ]
            .into_iter()
            .collect(),
        )),
        describe("script"),
    );
    let node = graph.add_node(Box::new(Recomputed::new(CopyAndNegate)), describe("node"));
    graph.connect(script.output(0), node.input(0)).unwrap();
    let probes = [0, 1].map(|port| {
        let probe = Probe::default();
        let seen = Rc::clone(&probe.seen);
        let probe = graph.add_node(Box::new(probe), describe("probe"));
        graph.connect(node.output(port), probe.input(0)).unwrap();
        seen
    });
    for _ in 0..2 {
        graph.wake(script);
        graph.step(Timestamp(0)).unwrap();
    }
    let [copied, negated] = probes.map(|seen| seen.borrow().last().cloned());
    assert_eq!(
        copied,
        Some(vec![Change::Append(bars(&[(2, 2.0)]))]),
        "port 0"
    );
    assert_eq!(
        negated,
        Some(vec![Change::Append(bars(&[(2, -2.0)]))]),
        "port 1"
    );
}

#[test]
fn a_recomputed_node_derives_its_outputs_with_its_computation() {
    /// Passes its input through, and says so with `outputs_for`.
    #[derive(Debug)]
    struct PassThrough;
    impl Recompute for PassThrough {
        fn inputs(&self) -> Vec<Schema> {
            vec![bars_schema()]
        }
        fn outputs(&self) -> Vec<Schema> {
            vec![bars_schema()]
        }
        fn outputs_for(&self, inputs: &[Schema]) -> Vec<Schema> {
            inputs.to_vec()
        }
        fn recompute(
            &mut self,
            _: &mut Context<'_>,
            inputs: &[&Dataset],
        ) -> Result<Vec<Dataset>, NodeError> {
            Ok(inputs.iter().map(|&input| input.clone()).collect())
        }
    }
    let mut with_volume = bars_schema();
    with_volume
        .columns
        .push(ColumnSpec::new("volume", ColumnType::F64));
    let node = Recomputed::new(PassThrough);
    assert_eq!(
        node.outputs_for(core::slice::from_ref(&with_volume)),
        vec![with_volume.clone()],
        "the adapter asks the computation"
    );
    let doubled = Doubled {
        fail: Rc::new(Cell::new(false)),
    };
    let declared = doubled.outputs();
    let node = Recomputed::new(doubled);
    assert_eq!(
        node.outputs_for(core::slice::from_ref(&with_volume)),
        declared,
        "a computation that doesn't derive keeps its declared outputs"
    );
}

#[test]
fn a_recomputed_node_has_its_computations_optional_inputs() {
    let node = Recomputed::new(CopyAndNegate);
    assert_eq!(
        [0, 1].map(|port| node.input_is_optional(port)),
        [false, true]
    );
    let doubled = Recomputed::new(Doubled::default());
    assert!(!doubled.input_is_optional(0), "required by default");
}
