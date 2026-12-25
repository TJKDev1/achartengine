use super::replay_tests::describe;
use super::{ConnectError, Context, Graph, Input, Node, NodeError, NodeId, RunError};
use crate::change::Change;
use crate::column::{Column, ColumnType, ColumnValues, Timestamp};
use crate::dataset::{Dataset, EditError};
use crate::description::NodeDescription;
use crate::recompute::{Recompute, Recomputed};
use crate::schema::{ColumnSpec, Schema, SchemaMismatch};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::rc::Rc;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

/// The time every test step runs at, unless the test is about time.
const NOW: Timestamp = Timestamp(0);

/// `t` and `close`, keyed by `t`: what every test node writes.
pub(super) fn bars_output() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("t", ColumnType::Timestamp),
            ColumnSpec::new("close", ColumnType::F64),
        ],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

/// What every test node with an input reads: `close`, with a time key of any name.
pub(super) fn needs_close() -> Schema {
    Schema {
        columns: vec![ColumnSpec::new("close", ColumnType::F64)],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

pub(super) fn bars_at(times: &[Timestamp], closes: &[f64]) -> Dataset {
    Dataset::new(
        vec![
            Column::new("t", ColumnValues::Timestamp(times.to_vec())),
            Column::new("close", ColumnValues::F64(closes.to_vec())),
        ],
        Some("t"),
    )
    .unwrap()
}

/// Bars at times 1, 2, 3 and so on.
pub(super) fn bars(closes: &[f64]) -> Dataset {
    let times: Vec<_> = (1..).take(closes.len()).map(Timestamp).collect();
    bars_at(&times, closes)
}

/// One bar at time `t`.
pub(super) fn bar(t: i64, close: f64) -> Dataset {
    bars_at(&[Timestamp(t)], &[close])
}

pub(super) fn time_column(dataset: &Dataset) -> &[Timestamp] {
    match dataset.column("t").map(|c| &c.values) {
        Some(ColumnValues::Timestamp(values)) => values,
        other => panic!("expected a t column, got {other:?}"),
    }
}

pub(super) fn close_column(dataset: &Dataset) -> &[f64] {
    match dataset.column("close").map(|c| &c.values) {
        Some(ColumnValues::F64(values)) => values,
        other => panic!("expected a close column, got {other:?}"),
    }
}

fn close_values(dataset: Option<&Dataset>) -> Vec<f64> {
    close_column(dataset.expect("an output")).to_vec()
}

/// A source that sends its next batch of changes each time it updates, and nothing once they
/// run out.
#[derive(Debug)]
struct Script(VecDeque<Vec<Change>>);

/// A [`Script`] source that sends `batches`, one per update.
pub(super) fn script(batches: impl IntoIterator<Item = Vec<Change>>) -> Box<dyn Node> {
    Box::new(Script(batches.into_iter().collect()))
}

impl Node for Script {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![self.0.pop_front().unwrap_or_default()])
    }
}

/// Multiplies each close by a factor, change by change.
#[derive(Debug)]
pub(super) struct Scale(pub(super) f64);

impl Scale {
    fn scaled(&self, dataset: &Dataset) -> Dataset {
        let closes: Vec<f64> = close_column(dataset).iter().map(|c| c * self.0).collect();
        bars_at(time_column(dataset), &closes)
    }
}

impl Node for Scale {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [input] = inputs else {
            panic!("Scale has one input, got {}", inputs.len());
        };
        let changes = input.changes.iter().map(|change| match change {
            Change::Reset(rows) => Change::Reset(self.scaled(rows)),
            Change::Append(rows) => Change::Append(self.scaled(rows)),
            Change::UpdateLast(row) => Change::UpdateLast(self.scaled(row)),
            Change::Revise { rows, with } => Change::Revise {
                rows: rows.clone(),
                with: self.scaled(with),
            },
        });
        Ok(vec![changes.collect()])
    }
}

/// The running total of the closes.
///
/// It recomputes from the first row that changed, taking the total before that row from its
/// own copy and the closes after it from the full input, and sends an append or a revise.
#[derive(Debug, Default)]
struct RunningSum {
    totals: Vec<f64>,
}

impl RunningSum {
    /// The first row that `changes` touched. A reset touches every row.
    fn first_changed_row(&self, changes: &[Change]) -> usize {
        // `len` is the input's length after the changes so far, and `first == len` means no row
        // was touched yet.
        let mut len = self.totals.len();
        let mut first = len;
        for change in changes {
            match change {
                Change::Reset(rows) => {
                    first = 0;
                    len = rows.row_count();
                }
                Change::Append(rows) => {
                    first = first.min(len);
                    len += rows.row_count();
                }
                Change::UpdateLast(_) => first = first.min(len - 1),
                Change::Revise { rows, with } => {
                    first = first.min(rows.start);
                    len = len - rows.len() + with.row_count();
                }
            }
        }
        first
    }
}

impl Node for RunningSum {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [input] = inputs else {
            panic!("RunningSum has one input, got {}", inputs.len());
        };
        let first = self.first_changed_row(input.changes);
        let reset = input.changes.iter().any(|c| matches!(c, Change::Reset(_)));
        let old_len = self.totals.len();
        self.totals.truncate(first);
        let mut total = self.totals.last().copied().unwrap_or(0.0);
        for close in &close_column(input.dataset)[first..] {
            total += close;
            self.totals.push(total);
        }
        let with = bars_at(&time_column(input.dataset)[first..], &self.totals[first..]);
        let change = if reset {
            Change::Reset(with)
        } else if first == old_len {
            Change::Append(with)
        } else {
            Change::Revise {
                rows: first..old_len,
                with,
            }
        };
        Ok(vec![vec![change]])
    }
}

/// Subtracts input 1's closes from input 0's, so the order of the inputs shows. It recomputes
/// everything on every update.
#[derive(Debug)]
struct Difference;

impl Node for Difference {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close(), needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [left, right] = inputs else {
            panic!("Difference has two inputs, got {}", inputs.len());
        };
        let difference: Vec<f64> = close_column(left.dataset)
            .iter()
            .zip(close_column(right.dataset))
            .map(|(l, r)| l - r)
            .collect();
        Ok(vec![vec![Change::Reset(bars_at(
            time_column(left.dataset),
            &difference,
        ))]])
    }
}

/// Passes its input's changes on unchanged and records them. Fails while `fail` is set.
#[derive(Debug, Default)]
pub(super) struct Probe {
    seen: Rc<RefCell<Vec<Vec<Change>>>>,
    fail: Rc<Cell<bool>>,
}

/// Adds a [`Probe`] to `graph`. Returns its id, and a handle to read what it saw and make it
/// fail.
pub(super) fn add_probe(graph: &mut Graph) -> (NodeId, Probe) {
    let probe = Probe::default();
    let handle = Probe {
        seen: Rc::clone(&probe.seen),
        fail: Rc::clone(&probe.fail),
    };
    (graph.add_node(Box::new(probe), describe("node")), handle)
}

impl Probe {
    /// The changes it got, one list per update.
    pub(super) fn seen(&self) -> Vec<Vec<Change>> {
        self.seen.borrow().clone()
    }
}

impl Node for Probe {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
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
        if self.fail.get() {
            return Err(NodeError {
                message: "probe failed".to_owned(),
            });
        }
        Ok(vec![input.changes.to_vec()])
    }
}

/// Sends a reset of its input on its first update, and nothing after.
#[derive(Debug, Default)]
struct ResetsOnce {
    done: bool,
}

impl Node for ResetsOnce {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [input] = inputs else {
            panic!("ResetsOnce has one input, got {}", inputs.len());
        };
        if self.done {
            return Ok(vec![Vec::new()]);
        }
        self.done = true;
        Ok(vec![vec![Change::Reset(input.dataset.clone())]])
    }
}

/// A node with one input that sends the same changes on every update, however wrong.
#[derive(Debug)]
struct Returns(Vec<Vec<Change>>);

impl Node for Returns {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(self.0.clone())
    }
}

/// Only used to test `connect`, never updated. Reads closes but declares an output with only
/// `t`, which no other test node accepts.
#[derive(Debug)]
struct TimesOnly;

impl Node for TimesOnly {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: vec![ColumnSpec::new("t", ColumnType::Timestamp)],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }]
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(Vec::new())
    }
}

/// A graph of `source → Scale(2) → RunningSum`, and the ids of the source and the sum.
fn doubled_running_sum(source: Box<dyn Node>) -> (Graph, NodeId, NodeId) {
    let mut graph = Graph::new();
    let source = graph.add_node(source, describe("source"));
    let double = graph.add_node(Box::new(Scale(2.0)), describe("double"));
    let sum = graph.add_node(Box::<RunningSum>::default(), describe("sum"));
    graph.connect(source.output(0), double.input(0)).unwrap();
    graph.connect(double.output(0), sum.input(0)).unwrap();
    (graph, source, sum)
}

#[test]
fn a_chain_streams_each_change_to_the_end() {
    let batches = [
        vec![Change::Reset(bars(&[1.0, 2.0]))],
        vec![Change::Append(bar(3, 3.0))],
        vec![Change::UpdateLast(bar(3, 5.0))],
        vec![Change::Revise {
            rows: 0..1,
            with: bars_at(&[Timestamp(0), Timestamp(1)], &[4.0, 1.0]),
        }],
        vec![Change::Append(bar(4, 7.0)), Change::UpdateLast(bar(4, 9.0))],
    ];
    let expected_sums: [&[f64]; 5] = [
        &[2.0, 6.0],
        &[2.0, 6.0, 12.0],
        &[2.0, 6.0, 16.0],
        &[8.0, 10.0, 14.0, 24.0],
        &[8.0, 10.0, 14.0, 24.0, 42.0],
    ];
    let (mut graph, source, sum) = doubled_running_sum(script(batches));
    for (step, sums) in expected_sums.iter().enumerate() {
        graph.wake(source);
        graph.step(NOW).unwrap();
        assert_eq!(
            close_values(graph.output(sum.output(0))),
            *sums,
            "after step {step}"
        );
    }

    // Streaming must match one reset of the final data (the acceptance check in #51).
    // `random_edits_stream_the_same_as_one_reset` repeats it on random data.
    let streamed = graph.output(source.output(0)).unwrap();
    let one_reset = script([vec![Change::Reset(streamed.clone())]]);
    let (mut reset_graph, _, reset_sum) = doubled_running_sum(one_reset);
    reset_graph.step(NOW).unwrap();
    assert_eq!(
        graph.output(sum.output(0)),
        reset_graph.output(reset_sum.output(0)),
        "streaming gives the same output as one reset of the same data"
    );
}

/// A xorshift generator, so the test makes the same edits on every run.
struct Rng(u64);

impl Rng {
    /// A number in `0..limit`.
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % u64::try_from(limit).unwrap()).unwrap()
    }

    fn close(&mut self) -> f64 {
        f64::from(u32::try_from(self.below(100)).unwrap())
    }

    fn timestamp(&mut self, below: usize) -> i64 {
        i64::try_from(self.below(below)).unwrap()
    }

    /// A valid change to `current`, keeping its key in order.
    fn change(&mut self, current: &Dataset) -> Change {
        let times = time_column(current);
        match (self.below(3), times.last()) {
            (0, Some(&last)) => Change::UpdateLast(bars_at(&[last], &[self.close()])),
            (1, _) => {
                let start = self.below(times.len() + 1);
                let end = start + self.below(times.len() - start + 1);
                // Equal keys are allowed, so new rows that copy a neighbour's key always fit.
                let neighbour = start
                    .checked_sub(1)
                    .and_then(|row| times.get(row))
                    .or(times.get(end));
                let t = neighbour.copied().unwrap_or(Timestamp(0));
                let count = self.below(3);
                let closes: Vec<f64> = (0..count).map(|_| self.close()).collect();
                Change::Revise {
                    rows: start..end,
                    with: bars_at(&vec![t; count], &closes),
                }
            }
            // Also covers (0, None): an empty dataset has no last row to update, so append.
            _ => {
                let last = times.last().map_or(0, |t| t.0);
                Change::Append(bar(last + self.timestamp(3), self.close()))
            }
        }
    }
}

#[test]
fn random_edits_stream_the_same_as_one_reset() {
    for seed in 1..=100 {
        let mut rng = Rng(seed);
        let mut data = bars(&[1.0, 2.0, 3.0]);
        let mut batches = vec![vec![Change::Reset(data.clone())]];
        for _ in 0..20 {
            let batch: Vec<Change> = (0..=rng.below(3))
                .map(|_| {
                    let change = rng.change(&data);
                    change.apply(&mut data).unwrap();
                    change
                })
                .collect();
            batches.push(batch);
        }
        let step_count = batches.len();
        let (mut streamed, source, sum) = doubled_running_sum(script(batches));
        for _ in 0..step_count {
            streamed.wake(source);
            streamed.step(NOW).unwrap();
        }
        let (mut reset, _, reset_sum) =
            doubled_running_sum(script([vec![Change::Reset(data.clone())]]));
        reset.step(NOW).unwrap();

        assert_eq!(
            streamed.output(source.output(0)),
            Some(&data),
            "seed {seed}: source"
        );
        assert_eq!(
            streamed.output(sum.output(0)),
            reset.output(reset_sum.output(0)),
            "seed {seed}: running sum"
        );
    }
}

#[test]
fn only_nodes_with_new_changes_update() {
    let mut graph = Graph::new();
    let first = graph.add_node(
        script([
            vec![Change::Reset(bars(&[1.0]))],
            vec![Change::Append(bar(2, 2.0))],
        ]),
        describe("first"),
    );
    let second = graph.add_node(
        script([vec![Change::Reset(bars(&[5.0]))]]),
        describe("second"),
    );
    let (fed_by_first, first_probe) = add_probe(&mut graph);
    let (fed_by_second, second_probe) = add_probe(&mut graph);
    graph
        .connect(first.output(0), fed_by_first.input(0))
        .unwrap();
    graph
        .connect(second.output(0), fed_by_second.input(0))
        .unwrap();

    graph.step(NOW).unwrap();
    graph.step(NOW).unwrap();
    graph.wake(first);
    graph.step(NOW).unwrap();
    assert_eq!(
        first_probe.seen(),
        [
            vec![Change::Reset(bars(&[1.0]))],
            vec![Change::Append(bar(2, 2.0))]
        ],
        "the woken source's consumer sees the reset, then the append"
    );
    assert_eq!(
        second_probe.seen(),
        [vec![Change::Reset(bars(&[5.0]))]],
        "the other consumer only sees its reset"
    );
}

#[test]
fn a_node_that_sends_nothing_wakes_nobody() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([
            vec![Change::Reset(bars(&[1.0]))],
            vec![Change::Append(bar(2, 2.0))],
        ]),
        describe("source"),
    );
    let quiet = graph.add_node(Box::<ResetsOnce>::default(), describe("quiet"));
    let (after, probe) = add_probe(&mut graph);
    graph.connect(source.output(0), quiet.input(0)).unwrap();
    graph.connect(quiet.output(0), after.input(0)).unwrap();

    graph.step(NOW).unwrap();
    graph.wake(source);
    graph.step(NOW).unwrap();
    assert_eq!(
        probe.seen(),
        [vec![Change::Reset(bars(&[1.0]))]],
        "only the first update"
    );
}

#[test]
fn changes_that_alter_nothing_wake_nobody() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([
            vec![Change::Reset(bars(&[1.0]))],
            vec![Change::Append(bars(&[]))],
            vec![Change::Revise {
                rows: 1..1,
                with: bars(&[]),
            }],
            vec![Change::Append(bars(&[])), Change::Append(bar(2, 2.0))],
        ]),
        describe("source"),
    );
    let (after, probe) = add_probe(&mut graph);
    graph.connect(source.output(0), after.input(0)).unwrap();

    for _ in 0..4 {
        graph.wake(source);
        graph.step(NOW).unwrap();
    }
    assert_eq!(
        probe.seen(),
        [
            vec![Change::Reset(bars(&[1.0]))],
            vec![Change::Append(bar(2, 2.0))]
        ],
        "the empty append and revise are dropped, and the real append arrives alone"
    );
}

#[test]
fn consumers_wait_until_their_source_has_data() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([
            Vec::new(),
            vec![Change::Reset(bars(&[1.0]))],
            vec![Change::Append(bar(2, 2.0))],
        ]),
        describe("source"),
    );
    let (after, probe) = add_probe(&mut graph);
    graph.connect(source.output(0), after.input(0)).unwrap();

    graph.step(NOW).unwrap();
    assert_eq!(graph.output(source.output(0)), None, "no data yet");
    assert_eq!(probe.seen(), Vec::<Vec<Change>>::new(), "waiting");
    for _ in 0..2 {
        graph.wake(source);
        graph.step(NOW).unwrap();
    }
    assert_eq!(
        probe.seen(),
        [
            vec![Change::Reset(bars(&[1.0]))],
            vec![Change::Append(bar(2, 2.0))]
        ],
        "a reset once there is data, then the changes"
    );
}

#[test]
fn a_node_connected_later_gets_a_reset_of_what_is_there() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([
            vec![Change::Reset(bars(&[1.0]))],
            vec![Change::Append(bar(2, 2.0))],
        ]),
        describe("source"),
    );
    graph.step(NOW).unwrap();
    graph.wake(source);
    graph.step(NOW).unwrap();

    let (late, probe) = add_probe(&mut graph);
    graph.step(NOW).unwrap();
    assert_eq!(
        probe.seen(),
        Vec::<Vec<Change>>::new(),
        "unconnected, so it waits"
    );
    graph.connect(source.output(0), late.input(0)).unwrap();
    graph.step(NOW).unwrap();
    assert_eq!(
        probe.seen(),
        [vec![Change::Reset(bars(&[1.0, 2.0]))]],
        "the whole dataset as one reset"
    );
    assert_eq!(
        graph.output(late.output(0)),
        Some(&bars(&[1.0, 2.0])),
        "and its own output follows"
    );
}

#[test]
fn disconnect_frees_the_input() {
    let mut graph = Graph::new();
    let first = graph.add_node(
        script([
            vec![Change::Reset(bars(&[1.0]))],
            vec![Change::Append(bar(2, 2.0))],
        ]),
        describe("first"),
    );
    let second = graph.add_node(
        script([vec![Change::Reset(bars(&[5.0]))]]),
        describe("second"),
    );
    let (after, probe) = add_probe(&mut graph);
    graph.connect(first.output(0), after.input(0)).unwrap();
    let (stays_id, stays) = add_probe(&mut graph);
    graph.connect(first.output(0), stays_id.input(0)).unwrap();
    graph.step(NOW).unwrap();

    assert_eq!(
        graph.disconnect(after.input(0)),
        Some(first.output(0)),
        "returns what fed it"
    );
    assert_eq!(graph.disconnect(after.input(0)), None, "already free");
    assert_eq!(graph.disconnect(after.input(1)), None, "no such port");
    assert_eq!(graph.disconnect(NodeId(9).input(0)), None, "no such node");
    graph.wake(first);
    graph.step(NOW).unwrap();
    assert_eq!(probe.seen().len(), 1, "the append no longer reaches it");
    assert_eq!(
        stays.seen().len(),
        2,
        "but still reaches the other consumer"
    );

    graph.connect(second.output(0), after.input(0)).unwrap();
    graph.step(NOW).unwrap();
    assert_eq!(
        graph.output(after.output(0)),
        Some(&bars(&[5.0])),
        "fed by second"
    );
}

#[test]
fn inputs_arrive_in_port_order() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([vec![Change::Reset(bars(&[1.0, 2.0]))]]),
        describe("source"),
    );
    let triple = graph.add_node(Box::new(Scale(3.0)), describe("triple"));
    let difference = graph.add_node(Box::new(Difference), describe("difference"));
    graph.connect(source.output(0), triple.input(0)).unwrap();
    // Connect port 1 first, to show that the port number decides, not the connection order.
    graph
        .connect(source.output(0), difference.input(1))
        .unwrap();
    graph
        .connect(triple.output(0), difference.input(0))
        .unwrap();

    graph.step(NOW).unwrap();
    assert_eq!(
        close_values(graph.output(difference.output(0))),
        [2.0, 4.0],
        "tripled minus original"
    );
}

#[test]
fn nodes_update_after_their_inputs_whatever_order_they_were_added_in() {
    let mut graph = Graph::new();
    let double = graph.add_node(Box::new(Scale(2.0)), describe("double"));
    let source = graph.add_node(
        script([vec![Change::Reset(bars(&[1.0]))]]),
        describe("source"),
    );
    graph.connect(source.output(0), double.input(0)).unwrap();

    assert_eq!(graph.order(), [source, double], "source first");
    graph.step(NOW).unwrap();
    assert_eq!(
        close_values(graph.output(double.output(0))),
        [2.0],
        "doubled in the same step"
    );
}

#[test]
fn ready_nodes_run_in_the_order_they_were_added() {
    let mut graph = Graph::new();
    let first = graph.add_node(script([]), describe("first"));
    let second = graph.add_node(script([]), describe("second"));
    let fed_by_second = graph.add_node(Box::new(Scale(1.0)), describe("fed_by_second"));
    let fed_by_first = graph.add_node(Box::new(Scale(1.0)), describe("fed_by_first"));
    graph
        .connect(second.output(0), fed_by_second.input(0))
        .unwrap();
    graph
        .connect(first.output(0), fed_by_first.input(0))
        .unwrap();

    assert_eq!(
        graph.order(),
        [first, second, fed_by_second, fed_by_first],
        "both sources are ready at the start, then both scales"
    );
}

#[test]
fn a_failed_node_starts_over_with_a_reset() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([
            vec![Change::Reset(bars(&[1.0]))],
            vec![Change::Append(bar(2, 2.0))],
            vec![Change::Append(bar(3, 3.0))],
        ]),
        describe("source"),
    );
    let other = graph.add_node(
        script([
            vec![Change::Reset(bars(&[5.0]))],
            vec![Change::Append(bar(2, 6.0))],
        ]),
        describe("other"),
    );
    let (flaky_id, flaky) = add_probe(&mut graph);
    let (after_id, after) = add_probe(&mut graph);
    let (other_probe_id, other_probe) = add_probe(&mut graph);
    graph.connect(source.output(0), flaky_id.input(0)).unwrap();
    graph
        .connect(flaky_id.output(0), after_id.input(0))
        .unwrap();
    graph
        .connect(other.output(0), other_probe_id.input(0))
        .unwrap();
    graph.step(NOW).unwrap();

    flaky.fail.set(true);
    graph.wake(source);
    graph.wake(other);
    let error = RunError::Node {
        node: flaky_id,
        error: NodeError {
            message: "probe failed".to_owned(),
        },
    };
    assert_eq!(error.node(), flaky_id);
    assert_eq!(graph.step(NOW), Err(vec![error]), "the failure is reported");
    assert_eq!(after.seen().len(), 1, "nothing reached the node after it");
    assert_eq!(other_probe.seen().len(), 2, "the other branch kept going");

    flaky.fail.set(false);
    graph.wake(source);
    graph.step(NOW).unwrap();
    let all = vec![Change::Reset(bars(&[1.0, 2.0, 3.0]))];
    assert_eq!(
        flaky.seen().last(),
        Some(&all),
        "the failed node gets a reset"
    );
    assert_eq!(after.seen().last(), Some(&all), "and passes it on");
}

#[test]
fn bad_changes_are_reported_and_the_good_ones_before_them_kept() {
    let t_column = Column::new("t", ColumnValues::Timestamp(vec![Timestamp(1)]));
    let times_only = Dataset::new(vec![t_column], Some("t")).unwrap();
    let id = NodeId(1);
    let cases = [
        (
            Vec::new(),
            RunError::WrongOutputCount {
                node: id,
                expected: 1,
                found: 0,
            },
            None,
        ),
        (
            vec![vec![Change::Reset(times_only)]],
            RunError::OutputMismatch {
                output: id.output(0),
                mismatch: SchemaMismatch::MissingColumn {
                    column: "close".to_owned(),
                },
            },
            None,
        ),
        (
            vec![vec![Change::Append(bars(&[1.0]))]],
            RunError::UnansweredReset {
                output: id.output(0),
            },
            None,
        ),
        (
            vec![vec![
                Change::Reset(bars(&[1.0, 2.0])),
                Change::UpdateLast(bars(&[7.0, 8.0])),
            ]],
            RunError::Edit {
                output: id.output(0),
                error: EditError::NotOneRow { found: 2 },
            },
            Some(bars(&[1.0, 2.0])),
        ),
    ];
    for (returned, error, kept) in cases {
        let mut graph = Graph::new();
        let source = graph.add_node(
            script([vec![Change::Reset(bars(&[1.0]))]]),
            describe("source"),
        );
        let node = graph.add_node(Box::new(Returns(returned)), describe("node"));
        let (after, probe) = add_probe(&mut graph);
        graph.connect(source.output(0), node.input(0)).unwrap();
        graph.connect(node.output(0), after.input(0)).unwrap();

        assert_eq!(graph.step(NOW), Err(vec![error.clone()]), "{error}");
        assert_eq!(error.node(), id, "{error}: which node");
        assert_eq!(graph.output(node.output(0)), kept.as_ref(), "{error}: kept");
        let reached: Vec<Vec<Change>> = kept.into_iter().map(|d| vec![Change::Reset(d)]).collect();
        assert_eq!(probe.seen(), reached, "{error}: what reached the next node");
    }
}

#[test]
fn a_port_left_empty_needs_a_reset_before_other_changes() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([Vec::new(), vec![Change::Append(bar(1, 1.0))]]),
        describe("source"),
    );
    graph.step(NOW).unwrap();

    graph.wake(source);
    assert_eq!(
        graph.step(NOW),
        Err(vec![RunError::MissingReset {
            output: source.output(0),
        }]),
        "an append on an output that has no dataset"
    );
}

/// Sends what `answers` holds next on each update, and records whether each update was
/// [`Context::starting_over`].
#[derive(Debug)]
struct Answers {
    answers: VecDeque<Vec<Vec<Change>>>,
    starting_over_per_update: Rc<RefCell<Vec<bool>>>,
}

/// Adds an [`Answers`] source, which has two output ports. Returns its id and the record of
/// [`Context::starting_over`].
fn add_answers(
    graph: &mut Graph,
    answers: impl IntoIterator<Item = Vec<Vec<Change>>>,
) -> (NodeId, Rc<RefCell<Vec<bool>>>) {
    let node = Answers {
        answers: answers.into_iter().collect(),
        starting_over_per_update: Rc::default(),
    };
    let starting_over_per_update = Rc::clone(&node.starting_over_per_update);
    (
        graph.add_node(Box::new(node), describe("node")),
        starting_over_per_update,
    )
}

impl Node for Answers {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output(), bars_output()]
    }
    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.starting_over_per_update
            .borrow_mut()
            .push(context.starting_over());
        Ok(self
            .answers
            .pop_front()
            .unwrap_or_else(|| vec![Vec::new(), Vec::new()]))
    }
}

/// A first answer that resets port 0 but appends to port 1.
fn reset_then_append() -> Vec<Vec<Change>> {
    vec![
        vec![Change::Reset(bars(&[1.0]))],
        vec![Change::Append(bar(1, 1.0))],
    ]
}

#[test]
fn a_node_must_answer_resets_with_resets() {
    let mut graph = Graph::new();
    let (source, _) = add_answers(&mut graph, [reset_then_append()]);
    assert_eq!(
        graph.step(NOW),
        Err(vec![RunError::UnansweredReset {
            output: source.output(1),
        }]),
        "an append in answer to a reset"
    );
    assert_eq!(
        graph.output(source.output(0)),
        None,
        "the first port's reset isn't published either"
    );
}

#[test]
fn a_node_that_fails_while_starting_over_isnt_woken_again() {
    let mut graph = Graph::new();
    let (source, starting_over_per_update) = add_answers(
        &mut graph,
        [
            reset_then_append(),
            vec![
                vec![Change::Reset(bars(&[2.0]))],
                vec![Change::Reset(bars(&[3.0]))],
            ],
        ],
    );
    assert!(graph.step(NOW).is_err(), "the bad answer fails");

    graph.step(NOW).unwrap();
    assert_eq!(
        starting_over_per_update.borrow().len(),
        1,
        "not updated without a wake"
    );

    graph.wake(source);
    graph.step(NOW).unwrap();
    assert_eq!(close_values(graph.output(source.output(0))), [2.0]);
    assert_eq!(close_values(graph.output(source.output(1))), [3.0]);
    assert_eq!(
        *starting_over_per_update.borrow(),
        [true, true],
        "it started over when woken"
    );
}

#[test]
fn a_node_that_fails_after_changing_an_output_starts_over_next_step() {
    let mut graph = Graph::new();
    let (source, starting_over_per_update) = add_answers(
        &mut graph,
        [
            vec![vec![Change::Reset(bars(&[1.0]))], Vec::new()],
            vec![
                vec![Change::Append(bar(2, 2.0))],
                vec![Change::UpdateLast(bar(1, 1.0))],
            ],
            vec![
                vec![Change::Reset(bars(&[3.0]))],
                vec![Change::Reset(bars(&[4.0]))],
            ],
        ],
    );
    let (probe_id, probe) = add_probe(&mut graph);
    graph.connect(source.output(0), probe_id.input(0)).unwrap();
    graph.step(NOW).unwrap();

    graph.wake(source);
    assert_eq!(
        graph.step(NOW),
        Err(vec![RunError::MissingReset {
            output: source.output(1),
        }]),
        "an update of an output that has no dataset"
    );
    assert_eq!(
        probe.seen().last(),
        Some(&vec![Change::Append(bar(2, 2.0))]),
        "the first port's append reached its consumer"
    );

    graph.step(NOW).unwrap();
    assert_eq!(
        probe.seen().last(),
        Some(&vec![Change::Reset(bars(&[3.0]))]),
        "the graph woke it, and it started over"
    );
    graph.step(NOW).unwrap();
    assert_eq!(
        *starting_over_per_update.borrow(),
        [true, false, true],
        "a clean update doesn't wake it again"
    );
}

#[test]
fn a_node_that_fails_before_changing_anything_waits() {
    let mut graph = Graph::new();
    let (source, starting_over_per_update) = add_answers(
        &mut graph,
        [
            vec![vec![Change::Reset(bars(&[1.0]))], Vec::new()],
            vec![vec![Change::UpdateLast(bars(&[7.0, 8.0]))], Vec::new()],
        ],
    );
    graph.step(NOW).unwrap();
    graph.wake(source);
    assert!(graph.step(NOW).is_err(), "the bad update fails");

    graph.step(NOW).unwrap();
    assert_eq!(starting_over_per_update.borrow().len(), 2, "not woken");
    graph.wake(source);
    graph.step(NOW).unwrap();
    assert_eq!(
        *starting_over_per_update.borrow(),
        [true, false, true],
        "it starts over when woken"
    );
}

#[test]
fn a_change_that_alters_nothing_is_still_checked() {
    let no_times = Column::new("t", ColumnValues::Timestamp(Vec::new()));
    let no_rows_without_close = Dataset::new(vec![no_times], Some("t")).unwrap();
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([vec![Change::Reset(bars(&[1.0]))]]),
        describe("source"),
    );
    let node = graph.add_node(
        Box::new(Returns(vec![vec![
            Change::Reset(bars(&[1.0])),
            Change::Append(no_rows_without_close),
        ]])),
        describe("node"),
    );
    graph.connect(source.output(0), node.input(0)).unwrap();

    assert_eq!(
        graph.step(NOW),
        Err(vec![RunError::Edit {
            output: node.output(0),
            error: EditError::ColumnsDiffer,
        }]),
        "an append of no rows with other columns"
    );
}

#[test]
fn wake_reports_missing_nodes() {
    let mut graph = Graph::new();
    let source = graph.add_node(script([]), describe("source"));
    assert!(graph.wake(source), "the node exists");
    assert!(!graph.wake(NodeId(1)), "no such node");
}

#[test]
fn ports_that_dont_exist_are_refused() {
    let mut graph = Graph::new();
    let source = graph.add_node(script([]), describe("source"));
    let second = graph.add_node(Box::new(Scale(1.0)), describe("second"));
    let missing = NodeId(9);

    let cases = [
        (
            missing.output(0),
            second.input(0),
            ConnectError::NoSuchOutput {
                output: missing.output(0),
            },
        ),
        (
            source.output(1),
            second.input(0),
            ConnectError::NoSuchOutput {
                output: source.output(1),
            },
        ),
        (
            source.output(0),
            missing.input(0),
            ConnectError::NoSuchInput {
                input: missing.input(0),
            },
        ),
        (
            source.output(0),
            second.input(1),
            ConnectError::NoSuchInput {
                input: second.input(1),
            },
        ),
    ];
    for (from, to, error) in cases {
        assert_eq!(graph.connect(from, to), Err(error.clone()), "{error}");
    }
}

#[test]
fn taken_and_mismatched_inputs_are_refused() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([vec![Change::Reset(bars(&[1.0]))]]),
        describe("source"),
    );
    let first = graph.add_node(Box::new(Scale(1.0)), describe("first"));
    let second = graph.add_node(Box::new(Scale(1.0)), describe("second"));
    let times_only = graph.add_node(Box::new(TimesOnly), describe("times_only"));
    graph.connect(source.output(0), first.input(0)).unwrap();

    let cases = [
        (
            source.output(0),
            first.input(0),
            ConnectError::InputTaken {
                input: first.input(0),
            },
        ),
        (
            times_only.output(0),
            second.input(0),
            ConnectError::Mismatch {
                from: times_only.output(0),
                to: second.input(0),
                mismatch: SchemaMismatch::MissingColumn {
                    column: "close".to_owned(),
                },
            },
        ),
    ];
    for (from, to, error) in cases {
        assert_eq!(graph.connect(from, to), Err(error.clone()), "{error}");
    }
    graph.step(NOW).unwrap();
    assert_eq!(
        graph.output(second.output(0)),
        None,
        "refused connections leave the input unconnected"
    );
}

#[test]
fn cycles_are_refused() {
    let mut graph = Graph::new();
    let a = graph.add_node(Box::new(Scale(1.0)), describe("a"));
    let b = graph.add_node(Box::new(Scale(1.0)), describe("b"));
    let c = graph.add_node(Box::new(Scale(1.0)), describe("c"));
    graph.connect(a.output(0), b.input(0)).unwrap();
    graph.connect(b.output(0), c.input(0)).unwrap();

    let cases = [
        (a, "a node into itself"),
        (c, "the end of a chain into its start"),
    ];
    for (from, case) in cases {
        assert_eq!(
            graph.connect(from.output(0), a.input(0)),
            Err(ConnectError::Cycle {
                from: from.output(0),
                to: a.input(0),
            }),
            "{case}"
        );
    }
}

#[test]
fn connect_reports_the_first_failed_check() {
    let mut graph = Graph::new();
    let source = graph.add_node(script([]), describe("source"));
    let scale = graph.add_node(Box::new(Scale(1.0)), describe("scale"));
    let times_only = graph.add_node(Box::new(TimesOnly), describe("times_only"));
    graph.connect(source.output(0), scale.input(0)).unwrap();

    assert!(
        matches!(
            graph.connect(times_only.output(0), scale.input(0)),
            Err(ConnectError::InputTaken { .. })
        ),
        "a taken input before a mismatch"
    );

    assert!(
        matches!(
            graph.connect(times_only.output(0), times_only.input(0)),
            Err(ConnectError::Mismatch { .. })
        ),
        "a mismatch before a cycle"
    );
}

#[test]
fn the_errors_of_view_wires_say_what_the_node_needs() {
    let node = NodeId(2);
    let cases = [
        (
            ConnectError::NotForViews {
                input: node.input(0),
            },
            "input 0 of node 2 can't have a view wire: its node has outputs or a feedback edge \
             into it",
        ),
        (
            ConnectError::ViewIntoRequired {
                input: node.input(0),
            },
            "input 0 of node 2 isn't optional, so its node can't have a view wire: while the input \
             has no rows, the node would keep what it showed before",
        ),
    ];
    for (error, text) in cases {
        assert_eq!(error.to_string(), text);
    }
}

#[test]
fn connect_error_messages() {
    let node = NodeId(2);
    let cases = [
        (
            ConnectError::NoSuchOutput {
                output: node.output(1),
            },
            "there is no output 1 of node 2",
        ),
        (
            ConnectError::NoSuchInput {
                input: node.input(0),
            },
            "there is no input 0 of node 2",
        ),
        (
            ConnectError::InputTaken {
                input: node.input(0),
            },
            "input 0 of node 2 is already connected",
        ),
        (
            ConnectError::Mismatch {
                from: NodeId(0).output(0),
                to: node.input(0),
                mismatch: SchemaMismatch::MissingColumn {
                    column: "close".to_owned(),
                },
            },
            "can't feed output 0 of node 0 into input 0 of node 2: \
             the output has no column named `close`",
        ),
        (
            ConnectError::Cycle {
                from: node.output(0),
                to: NodeId(0).input(0),
            },
            "feeding output 0 of node 2 into input 0 of node 0 would make a cycle",
        ),
        (
            ConnectError::NoEmptyDataset {
                from: node.output(0),
            },
            "output 0 of node 2 can't feed a feedback edge: its schema can't describe an empty \
             dataset to read before its first reset",
        ),
        (
            ConnectError::NotKeyedByTime {
                from: node.output(0),
            },
            "output 0 of node 2 can't feed a feedback edge: it isn't keyed by time, so the graph \
             can't tell its history from new rows",
        ),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message, "message for {error:?}");
    }
}

#[test]
fn run_error_messages() {
    let node = NodeId(2);
    let cases = [
        (
            RunError::Node {
                node,
                error: NodeError {
                    message: "period must be positive".to_owned(),
                },
            },
            "node 2 failed: period must be positive",
        ),
        (
            RunError::WrongOutputCount {
                node,
                expected: 1,
                found: 2,
            },
            "node 2 returned 2 change lists for 1 output ports",
        ),
        (
            RunError::OutputMismatch {
                output: node.output(0),
                mismatch: SchemaMismatch::MissingColumn {
                    column: "close".to_owned(),
                },
            },
            "output 0 of node 2 doesn't match its declared schema: it has no column named \
             `close`",
        ),
        (
            RunError::MissingReset {
                output: node.output(0),
            },
            "output 0 of node 2 was changed before its first reset",
        ),
        (
            RunError::UnansweredReset {
                output: node.output(0),
            },
            "output 0 of node 2 didn't start with a reset, which its node had to send after getting \
             resets",
        ),
        (
            RunError::Edit {
                output: node.output(0),
                error: EditError::NoLastRow,
            },
            "output 0 of node 2 can't take the change: the dataset has no last row to update",
        ),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message, "message for {error:?}");
    }
}

/// `Scale(1.0)` with tags on its input or its output.
#[derive(Debug)]
struct Tagged {
    input: &'static [&'static str],
    output: &'static [&'static str],
}

fn with_tags(mut schema: Schema, tags: &[&str]) -> Schema {
    schema.tags = tags.iter().map(|&tag| tag.to_owned()).collect();
    schema
}

impl Node for Tagged {
    fn inputs(&self) -> Vec<Schema> {
        vec![with_tags(needs_close(), self.input)]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![with_tags(bars_output(), self.output)]
    }
    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Scale(1.0).update(context, inputs)
    }
}

#[test]
fn an_input_takes_only_an_output_with_its_tags() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([vec![Change::Reset(bars(&[1.0]))]]),
        describe("source"),
    );
    let strategy = graph.add_node(
        Box::new(Tagged {
            input: &[],
            output: &["orders"],
        }),
        describe("strategy"),
    );
    let broker = graph.add_node(
        Box::new(Tagged {
            input: &["orders"],
            output: &[],
        }),
        describe("broker"),
    );
    assert_eq!(
        graph.connect(source.output(0), broker.input(0)),
        Err(ConnectError::Mismatch {
            from: source.output(0),
            to: broker.input(0),
            mismatch: SchemaMismatch::MissingTag {
                tag: "orders".to_owned(),
            },
        }),
        "an output with the columns but not the tag"
    );
    graph.connect(source.output(0), strategy.input(0)).unwrap();
    graph.connect(strategy.output(0), broker.input(0)).unwrap();
    graph.step(NOW).unwrap();
    assert_eq!(
        graph.output(broker.output(0)),
        Some(&bars(&[1.0])),
        "a tagged output publishes its datasets, which have no tags"
    );
}

/// Passes its input on whole, as a [`Recomputed`] node does with any computation.
#[derive(Debug)]
struct Whole;

impl Recompute for Whole {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn recompute(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[&Dataset],
    ) -> Result<Vec<Dataset>, NodeError> {
        Ok(inputs.iter().map(|&input| input.clone()).collect())
    }
}

/// A source's batches, one per step, with history from a revise and from resets and a live
/// row between them, and what a node passing its input on whole then sends.
fn history_then_live() -> (Vec<Vec<Change>>, Vec<Vec<Change>>) {
    let older = bars_at(&[Timestamp(1), Timestamp(2)], &[1.0, 2.0]);
    let batches = vec![
        vec![Change::Reset(bars(&[]))],
        // Older rows reach an empty output, so `Recomputed` sends them as an append.
        vec![Change::Revise {
            rows: 0..0,
            with: older.clone(),
        }],
        vec![Change::Append(bar(5, 5.0))],
        // A reset that adds rows to an empty output is history too.
        vec![Change::Reset(bars(&[]))],
        vec![Change::Reset(bar(3, 3.0))],
    ];
    let expected = vec![
        vec![Change::Reset(bars(&[]))],
        vec![Change::Revise {
            rows: 0..0,
            with: older,
        }],
        vec![Change::Append(bar(5, 5.0))],
        vec![Change::Revise {
            rows: 0..3,
            with: bars(&[]),
        }],
        vec![Change::Revise {
            rows: 0..0,
            with: bar(3, 3.0),
        }],
    ];
    (batches, expected)
}

#[test]
fn an_append_after_an_inputs_revise_or_reset_goes_on_as_a_revise() {
    let (batches, expected) = history_then_live();
    let steps = batches.len();
    let mut graph = Graph::with_seed(1);
    let source = graph.add_node(script(batches), describe("node"));
    let whole = graph.add_node(Box::new(Recomputed::new(Whole)), describe("node"));
    let (probe, seen) = add_probe(&mut graph);
    graph.connect(source.output(0), whole.input(0)).unwrap();
    graph.connect(whole.output(0), probe.input(0)).unwrap();
    for _ in 0..steps {
        graph.wake(source);
        graph.step(NOW).unwrap();
    }
    assert_eq!(
        seen.seen(),
        expected,
        "history arrives as a revise, and a live row as an append"
    );
}

#[test]
fn a_loaded_graph_passes_history_on_as_a_revise() {
    let (batches, expected) = history_then_live();
    let steps = batches.len();
    let mut saved = Graph::with_seed(1);
    let source = saved.add_node(script(Vec::new()), describe("script"));
    let whole = saved.add_node(Box::new(Recomputed::new(Whole)), describe("whole"));
    let probe = saved.add_node(Box::<Probe>::default(), describe("probe"));
    saved.connect(source.output(0), whole.input(0)).unwrap();
    saved.connect(whole.output(0), probe.input(0)).unwrap();

    let seen = Probe::default();
    let mut batches = Some(batches);
    let mut factory = |description: &NodeDescription| -> Result<Box<dyn Node>, NodeError> {
        match description.kind.as_str() {
            "script" => Ok(script(batches.take().unwrap_or_default())),
            "whole" => Ok(Box::new(Recomputed::new(Whole))),
            _ => Ok(Box::new(Probe {
                seen: Rc::clone(&seen.seen),
                fail: Rc::clone(&seen.fail),
            })),
        }
    };
    let mut graph = Graph::load(&saved.save(), &mut factory).unwrap().graph;
    for _ in 0..steps {
        graph.wake(source);
        graph.step(NOW).unwrap();
    }
    assert_eq!(
        seen.seen(),
        expected,
        "after a load, history still arrives as a revise"
    );
}

#[test]
fn output_version_changes_on_data_edits_and_ignores_noops() {
    let mut graph = Graph::new();
    let initial = bars_at(&[Timestamp(1), Timestamp(2)], &[10.0, 20.0]);
    let empty_revise = Change::Revise {
        rows: 0..0,
        with: bars(&[]),
    };
    let edit_revise = Change::Revise {
        rows: 0..1,
        with: bar(1, 12.0),
    };
    let batches = vec![
        vec![Change::Reset(initial.clone())],
        vec![Change::Append(bars(&[]))],
        vec![empty_revise],
        vec![Change::Append(bar(3, 30.0))],
        vec![Change::UpdateLast(bar(3, 35.0))],
        vec![edit_revise],
        vec![Change::Reset(initial)],
        vec![Change::Append(bar(0, 99.0))],
    ];
    let source = graph.add_node(script(batches), describe("source"));
    let other = graph.add_node(
        script(vec![vec![Change::Reset(bar(1, 1.0))]]),
        describe("o"),
    );
    assert_eq!(graph.output_version(source.output(0)), None, "before reset");
    assert_eq!(graph.output_version(source.output(1)), None, "missing port");
    assert_eq!(graph.output_version(NodeId(99).output(0)), None, "no node");

    graph.step(NOW).unwrap();
    let v_reset = graph.output_version(source.output(0)).unwrap();
    assert_eq!(alloc::format!("{v_reset:?}"), "OutputVersion(..)");
    assert_ne!(Some(v_reset), graph.output_version(other.output(0)));

    for (node, case) in [
        (source, "empty append"),
        (source, "empty revise"),
        (other, "unrelated node"),
    ] {
        graph.wake(node);
        graph.step(NOW).unwrap();
        assert_eq!(
            graph.output_version(source.output(0)),
            Some(v_reset),
            "{case}"
        );
    }
    let mut previous = v_reset;
    for case in ["append", "update_last", "revise", "reset"] {
        graph.wake(source);
        graph.step(NOW).unwrap();
        let next = graph.output_version(source.output(0)).unwrap();
        assert_ne!(next, previous, "{case} bumps version");
        previous = next;
    }
    graph.wake(source);
    assert!(graph.step(NOW).is_err());
    assert_eq!(graph.output_version(source.output(0)), Some(previous));
}

#[test]
fn output_version_drops_on_remove_and_never_collides_across_graphs() {
    let initial = bars_at(&[Timestamp(1), Timestamp(2)], &[10.0, 20.0]);
    let mut first = Graph::new();
    let s1 = first.add_node(
        script(vec![vec![Change::Reset(initial.clone())]]),
        describe("s1"),
    );
    first.step(NOW).unwrap();
    let v1 = first.output_version(s1.output(0)).unwrap();

    assert!(first.remove(s1));
    assert_eq!(
        first.output_version(s1.output(0)),
        None,
        "removed node has no output version"
    );

    let mut second = Graph::new();
    let s2 = second.add_node(script(vec![vec![Change::Reset(initial)]]), describe("s2"));
    second.step(NOW).unwrap();
    let v2 = second.output_version(s2.output(0)).unwrap();
    assert_ne!(v1, v2, "separate graphs never share output versions");
}

#[test]
fn output_version_drops_on_replace_and_restart() {
    let initial = bars_at(&[Timestamp(1), Timestamp(2)], &[10.0, 20.0]);
    let mut graph = Graph::new();
    let source = graph.add_node(
        script(vec![vec![Change::Reset(initial.clone())]]),
        describe("source"),
    );
    graph.step(NOW).unwrap();
    let before = graph.output_version(source.output(0)).unwrap();

    let mut factory = |_: &NodeDescription| -> Result<Box<dyn Node>, NodeError> {
        Ok(script(vec![vec![Change::Reset(initial.clone())]]))
    };
    graph
        .replace(source, describe("source"), &mut factory)
        .unwrap();
    assert_eq!(
        graph.output_version(source.output(0)),
        None,
        "replace drops output version"
    );
    graph.step(NOW).unwrap();
    let after_replace = graph.output_version(source.output(0)).unwrap();
    assert_ne!(after_replace, before, "new version after replace reset");

    graph.restart(source, &mut factory).unwrap();
    assert_eq!(
        graph.output_version(source.output(0)),
        None,
        "restart drops output version"
    );
    graph.step(NOW).unwrap();
    let after_restart = graph.output_version(source.output(0)).unwrap();
    assert_ne!(
        after_restart, after_replace,
        "new version after restart reset"
    );
}
