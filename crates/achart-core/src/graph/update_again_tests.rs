//! Tests of [`Context::update_again`]: a node asking to update again in the next step (#459).

use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::replay_tests::describe;
use super::tests::{bars_at, bars_output, close_column, time_column};
use super::{Context, Graph, Input, Node, NodeError, NodeId, RunError};
use crate::change::Change;
use crate::column::{Column, ColumnType, ColumnValues, Timestamp};
use crate::dataset::Dataset;
use crate::description::NodeDescription;
use crate::meta::Licence;
use crate::rng::Rng;
use crate::schema::{ColumnSpec, Schema};

/// A source that sends `initial` bars when starting over and can later append `live` bars when
/// woken.
#[derive(Debug)]
struct BatchSource {
    initial: Dataset,
    live: Option<Dataset>,
}

impl Node for BatchSource {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        if context.starting_over() {
            return Ok(vec![vec![Change::Reset(self.initial.clone())]]);
        }
        let Some(live) = self.live.take() else {
            return Ok(vec![Vec::new()]);
        };
        Ok(vec![vec![Change::Append(live)]])
    }
}

/// Doubles each input bar's close in pieces of `chunk` rows per step.
///
/// The first piece is sent as a [`Change::Reset`], and later pieces of the history as
/// [`Change::Revise`]s at the end (never appends, ADR 0037). Once caught up with history, any
/// new live rows arriving as appends go out as [`Change::Append`].
#[derive(Debug)]
struct ChunkedDouble {
    chunk: usize,
    done: usize,
    updates: Rc<RefCell<usize>>,
}

impl Node for ChunkedDouble {
    fn inputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        *self.updates.borrow_mut() += 1;
        let [input] = inputs else {
            panic!("ChunkedDouble has one input, got {}", inputs.len());
        };
        let total = input.dataset.row_count();
        if context.starting_over() {
            self.done = 0;
        }
        if self.done >= total {
            return Ok(vec![Vec::new()]);
        }
        let live_append = !context.starting_over()
            && !input.changes.is_empty()
            && input
                .changes
                .iter()
                .all(|change| matches!(change, Change::Append(_)));
        let next_end = (self.done + self.chunk).min(total);
        let slice = doubled_slice(input.dataset, self.done, next_end);
        let change = if self.done == 0 {
            Change::Reset(slice)
        } else if live_append {
            Change::Append(slice)
        } else {
            Change::Revise {
                rows: self.done..self.done,
                with: slice,
            }
        };
        self.done = next_end;
        if self.done < total {
            context.update_again();
        }
        Ok(vec![vec![change]])
    }
}

fn doubled_slice(dataset: &Dataset, start: usize, end: usize) -> Dataset {
    let times = &time_column(dataset)[start..end];
    let closes: Vec<f64> = close_column(dataset)[start..end]
        .iter()
        .map(|close| close * 2.0)
        .collect();
    bars_at(times, &closes)
}

/// Appends every new row it receives on its input, as a downstream strategy or indicator would.
#[derive(Debug)]
struct Appender {
    sent: usize,
}

impl Node for Appender {
    fn inputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [input] = inputs else {
            panic!("Appender has one input, got {}", inputs.len());
        };
        if context.starting_over() {
            self.sent = input.dataset.row_count();
            return Ok(vec![vec![Change::Reset(input.dataset.clone())]]);
        }
        let total = input.dataset.row_count();
        if total <= self.sent {
            return Ok(vec![Vec::new()]);
        }
        let tail = input.dataset.copy_rows(self.sent..total).unwrap();
        self.sent = total;
        Ok(vec![vec![Change::Append(tail)]])
    }
}

/// Records the changes it receives on each update.
#[derive(Debug, Default)]
struct Recorder {
    received: Rc<RefCell<Vec<Vec<Change>>>>,
}

impl Node for Recorder {
    fn inputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [input] = inputs else {
            panic!("Recorder has one input, got {}", inputs.len());
        };
        self.received.borrow_mut().push(input.changes.to_vec());
        Ok(Vec::new())
    }
}

fn six_bars() -> Dataset {
    let times: Vec<Timestamp> = (1..=6).map(Timestamp).collect();
    let closes = [10.0, 20.0, 30.0, 40.0, 50.0, 60.0];
    bars_at(&times, &closes)
}

fn source_and_chunked(live: Option<Dataset>) -> (Graph, NodeId, NodeId, Rc<RefCell<usize>>) {
    let updates = Rc::new(RefCell::new(0));
    let mut graph = Graph::new();
    let source = graph.add_node(
        Box::new(BatchSource {
            initial: six_bars(),
            live,
        }),
        describe("source"),
    );
    let chunked = graph.add_node(
        Box::new(ChunkedDouble {
            chunk: 2,
            done: 0,
            updates: Rc::clone(&updates),
        }),
        describe("chunked"),
    );
    graph.connect(source.output(0), chunked.input(0)).unwrap();
    (graph, source, chunked, updates)
}

fn chunked_factory(
    updates: Rc<RefCell<usize>>,
) -> impl FnMut(&NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    move |description| match description.kind.as_str() {
        "source" => Ok(Box::new(BatchSource {
            initial: six_bars(),
            live: None,
        })),
        "chunked" => Ok(Box::new(ChunkedDouble {
            chunk: 2,
            done: 0,
            updates: Rc::clone(&updates),
        })),
        other => Err(NodeError {
            message: format!("unknown node {other}"),
        }),
    }
}

#[test]
fn a_node_sends_history_in_chunks_across_steps_and_stops() {
    let (mut graph, _, chunked, updates) = source_and_chunked(None);
    let received = Rc::new(RefCell::new(Vec::new()));
    let recorder = graph.add_node(
        Box::new(Recorder {
            received: Rc::clone(&received),
        }),
        describe("recorder"),
    );
    graph.connect(chunked.output(0), recorder.input(0)).unwrap();
    assert!(!graph.feedback_waiting(), "nothing has run yet");

    let expected: &[(i64, bool, usize, &[f64])] = &[
        (10, true, 1, &[20.0, 40.0]),
        (20, true, 2, &[20.0, 40.0, 60.0, 80.0]),
        (30, false, 3, &[20.0, 40.0, 60.0, 80.0, 100.0, 120.0]),
        (40, false, 3, &[20.0, 40.0, 60.0, 80.0, 100.0, 120.0]),
    ];
    for &(now, waiting, runs, closes) in expected {
        graph.step(Timestamp(now)).unwrap();
        assert_eq!(graph.feedback_waiting(), waiting, "waiting at {now}");
        assert_eq!(*updates.borrow(), runs, "update count at {now}");
        assert_eq!(
            close_column(graph.output(chunked.output(0)).unwrap()),
            closes,
            "output closes at {now}"
        );
    }

    let seen = received.borrow();
    assert_eq!(seen.len(), 3, "downstream received three updates");
    assert!(
        matches!(&seen[0][..], [Change::Reset(rows)] if rows.row_count() == 2),
        "step 1 sent a reset of 2 rows: {:?}",
        seen[0]
    );
    assert!(
        matches!(&seen[1][..], [Change::Revise { rows, with }] if *rows == (2..2) && with.row_count() == 2),
        "step 2 sent a revise at 2..2: {:?}",
        seen[1]
    );
    assert!(
        matches!(&seen[2][..], [Change::Revise { rows, with }] if *rows == (4..4) && with.row_count() == 2),
        "step 3 sent a revise at 4..4: {:?}",
        seen[2]
    );
}

#[test]
fn chunked_history_never_arrives_downstream_as_an_append() {
    let live = bars_at(&[Timestamp(40)], &[70.0]);
    let (mut graph, source, chunked, _) = source_and_chunked(Some(live));
    let received = Rc::new(RefCell::new(Vec::new()));
    let appender = graph.add_node(Box::new(Appender { sent: 0 }), describe("appender"));
    let recorder = graph.add_node(
        Box::new(Recorder {
            received: Rc::clone(&received),
        }),
        describe("recorder"),
    );
    graph.connect(chunked.output(0), appender.input(0)).unwrap();
    graph
        .connect(appender.output(0), recorder.input(0))
        .unwrap();

    for now in [10, 20, 30] {
        graph.step(Timestamp(now)).unwrap();
    }
    assert!(!graph.feedback_waiting(), "chunked history finished");
    {
        let seen = received.borrow();
        assert_eq!(seen.len(), 3, "three history updates reached downstream");
        assert!(
            matches!(&seen[0][..], [Change::Reset(_)]),
            "first chunk is a reset: {:?}",
            seen[0]
        );
        for (step, changes) in seen.iter().enumerate().skip(1) {
            assert!(
                changes
                    .iter()
                    .all(|change| matches!(change, Change::Revise { .. })),
                "step {} arrived as revises, never appends: {changes:?}",
                step + 1
            );
        }
    }

    graph.wake(source);
    graph.step(Timestamp(40)).unwrap();
    let seen = received.borrow();
    assert_eq!(seen.len(), 4, "live bar reached downstream");
    assert!(
        matches!(&seen[3][..], [Change::Append(rows)] if close_column(rows) == [140.0]),
        "live bar arrived as an append: {:?}",
        seen[3]
    );
}

#[test]
fn a_replay_repeats_update_again_without_journal_entries() {
    let recorded_updates = Rc::new(RefCell::new(0));
    let mut recorded_factory = chunked_factory(Rc::clone(&recorded_updates));
    let mut recorded = Graph::with_seed(9);
    let source = recorded
        .add_described(describe("source"), &mut recorded_factory)
        .unwrap();
    let chunked = recorded
        .add_described(describe("chunked"), &mut recorded_factory)
        .unwrap();
    recorded
        .connect(source.output(0), chunked.input(0))
        .unwrap();

    let replayed_updates = Rc::new(RefCell::new(0));
    let mut replayed_factory = chunked_factory(Rc::clone(&replayed_updates));
    let mut replayed = Graph::with_seed(recorded.journal().seed);

    for (index, now) in [10, 20, 30].into_iter().enumerate() {
        recorded.step(Timestamp(now)).unwrap();
        let step = recorded.journal().steps.last().unwrap().clone();
        if index > 0 {
            assert!(
                step.edits.is_empty(),
                "step {} has no host edits",
                index + 1
            );
            assert!(step.entries.is_empty(), "step {} has no entries", index + 1);
        }
        replayed.replay(&step, &mut replayed_factory).unwrap();
        assert_eq!(
            replayed.outputs_hash(),
            recorded.outputs_hash(),
            "outputs match after step {}",
            index + 1
        );
        assert_eq!(
            replayed.feedback_waiting(),
            recorded.feedback_waiting(),
            "feedback_waiting matches after step {}",
            index + 1
        );
        assert_eq!(
            replayed.inboxes,
            recorded.inboxes,
            "inboxes match after step {}",
            index + 1
        );
    }
    assert_eq!(*recorded_updates.borrow(), 3, "recorded ran three times");
    assert_eq!(*replayed_updates.borrow(), 3, "replayed ran three times");
}

/// How [`FailingAsker`] fails after calling [`Context::update_again`].
#[derive(Clone, Copy, Debug)]
enum FailKind {
    NodeError,
    WrongOutputCount,
    MissingReset,
}

/// Calls [`Context::update_again`] and then fails in the chosen way.
#[derive(Debug)]
struct FailingAsker {
    kind: FailKind,
    runs: Rc<RefCell<usize>>,
}

impl Node for FailingAsker {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        *self.runs.borrow_mut() += 1;
        context.update_again();
        match self.kind {
            FailKind::NodeError => Err(NodeError {
                message: "failed".into(),
            }),
            FailKind::WrongOutputCount => Ok(Vec::new()),
            FailKind::MissingReset => {
                Ok(vec![vec![Change::Append(bars_at(&[Timestamp(1)], &[1.0]))]])
            }
        }
    }
}

#[test]
fn a_failed_update_drops_its_update_again_request() {
    for (kind, case) in [
        (FailKind::NodeError, "node error"),
        (FailKind::WrongOutputCount, "wrong output count"),
        (FailKind::MissingReset, "publish error"),
    ] {
        let runs = Rc::new(RefCell::new(0));
        let mut graph = Graph::new();
        graph.add_node(
            Box::new(FailingAsker {
                kind,
                runs: Rc::clone(&runs),
            }),
            describe("failing"),
        );
        let errors = graph.step(Timestamp(1)).unwrap_err();
        assert_eq!(errors.len(), 1, "{case}: one error");
        assert!(
            !graph.feedback_waiting(),
            "{case}: failed update does not leave feedback_waiting set"
        );
        graph.step(Timestamp(2)).unwrap();
        assert_eq!(*runs.borrow(), 1, "{case}: did not run again in step 2");
        assert!(
            matches!(
                errors[0],
                RunError::Node { .. }
                    | RunError::WrongOutputCount { .. }
                    | RunError::UnansweredReset { .. }
                    | RunError::MissingReset { .. }
            ),
            "{case}: expected error kind: {:?}",
            errors[0]
        );
    }
}

/// Source that asks to update again on its first step, then stops if asked again.
#[derive(Debug)]
struct RepeatingSource {
    ask_once: bool,
    runs: Rc<RefCell<usize>>,
}

impl Node for RepeatingSource {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        *self.runs.borrow_mut() += 1;
        if self.ask_once {
            self.ask_once = false;
            context.update_again();
        }
        let row = bars_at(&[context.now()], &[1.0]);
        let change = if context.starting_over() {
            Change::Reset(row)
        } else {
            Change::Revise {
                rows: 1..1,
                with: row,
            }
        };
        Ok(vec![vec![change]])
    }
}

/// Source that never asks to update again.
#[derive(Debug)]
struct QuietSource;

impl Node for QuietSource {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![vec![Change::Reset(bars_at(&[context.now()], &[2.0]))]])
    }
}

fn graph_with_pending_source() -> (Graph, NodeId, Rc<RefCell<usize>>) {
    let runs = Rc::new(RefCell::new(0));
    let mut graph = Graph::new();
    let node = graph.add_node(
        Box::new(RepeatingSource {
            ask_once: true,
            runs: Rc::clone(&runs),
        }),
        describe("repeating"),
    );
    graph.step(Timestamp(1)).unwrap();
    assert!(graph.feedback_waiting(), "pending after step 1");
    (graph, node, runs)
}

#[test]
fn removing_replacing_or_restarting_a_node_clears_update_again() {
    let (mut graph, node, runs) = graph_with_pending_source();
    assert!(graph.remove(node), "node removed");
    assert!(!graph.feedback_waiting(), "cleared after remove");
    graph.step(Timestamp(2)).unwrap();
    assert_eq!(*runs.borrow(), 1, "removed node did not run again");

    let mut quiet =
        |_: &NodeDescription| -> Result<Box<dyn Node>, NodeError> { Ok(Box::new(QuietSource)) };

    let (mut graph, node, _) = graph_with_pending_source();
    graph.replace(node, describe("quiet"), &mut quiet).unwrap();
    assert!(!graph.feedback_waiting(), "cleared after replace");
    graph.step(Timestamp(2)).unwrap();
    assert_eq!(
        close_column(graph.output(node.output(0)).unwrap()),
        [2.0],
        "replacement started over cleanly"
    );

    let (mut graph, node, _) = graph_with_pending_source();
    graph.restart(node, &mut quiet).unwrap();
    assert!(!graph.feedback_waiting(), "cleared after restart");
    graph.step(Timestamp(2)).unwrap();
    assert_eq!(
        close_column(graph.output(node.output(0)).unwrap()),
        [2.0],
        "restarted node ran fresh"
    );
}

fn extra_schema() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("t", ColumnType::Timestamp),
            ColumnSpec::new("close", ColumnType::F64),
            ColumnSpec::new("extra", ColumnType::F64),
        ],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

fn extra_bar() -> Dataset {
    Dataset::new(
        vec![
            Column::new("t", ColumnValues::Timestamp(vec![Timestamp(1)])),
            Column::new("close", ColumnValues::F64(vec![1.0])),
            Column::new("extra", ColumnValues::F64(vec![9.0])),
        ],
        Some("t"),
    )
    .unwrap()
}

/// Source that produces either `close + extra` or `close` alone.
#[derive(Debug)]
struct ExtraSource {
    with_extra: bool,
}

impl Node for ExtraSource {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![if self.with_extra {
            extra_schema()
        } else {
            bars_output()
        }]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let dataset = if self.with_extra {
            extra_bar()
        } else {
            bars_at(&[Timestamp(1)], &[1.0])
        };
        Ok(vec![vec![Change::Reset(dataset)]])
    }
}

/// Passes its input's derived schema through so `rederive` drops incompatible consumers.
#[derive(Debug)]
struct PassThrough;

impl Node for PassThrough {
    fn inputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }

    fn outputs_for(&self, inputs: &[Schema]) -> Vec<Schema> {
        inputs.to_vec()
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [input] = inputs else {
            panic!("PassThrough has one input, got {}", inputs.len());
        };
        if context.starting_over() {
            return Ok(vec![vec![Change::Reset(input.dataset.clone())]]);
        }
        Ok(vec![input.changes.to_vec()])
    }
}

/// Consumer requiring `extra` that asks to update again on each run.
#[derive(Debug)]
struct NeedsExtra;

impl Node for NeedsExtra {
    fn inputs(&self) -> Vec<Schema> {
        vec![extra_schema()]
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        context.update_again();
        Ok(Vec::new())
    }
}

#[test]
fn disconnecting_or_removing_an_input_clears_update_again() {
    let (mut graph, source, chunked, _) = source_and_chunked(None);
    graph.step(Timestamp(1)).unwrap();
    assert!(graph.feedback_waiting(), "pending before disconnect");
    assert_eq!(
        graph.disconnect(chunked.input(0)),
        Some(source.output(0)),
        "disconnected"
    );
    assert!(!graph.feedback_waiting(), "cleared after disconnect");

    let (mut graph, source, _, _) = source_and_chunked(None);
    graph.step(Timestamp(1)).unwrap();
    assert!(graph.feedback_waiting(), "pending before removing source");
    assert!(graph.remove(source), "removed source");
    assert!(
        !graph.feedback_waiting(),
        "cleared after removing upstream source"
    );
}

#[test]
fn dropping_an_input_during_rederive_clears_update_again() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        Box::new(ExtraSource { with_extra: true }),
        describe("extra"),
    );
    let pass = graph.add_node(Box::new(PassThrough), describe("pass"));
    let consumer = graph.add_node(Box::new(NeedsExtra), describe("needs_extra"));
    graph.connect(source.output(0), pass.input(0)).unwrap();
    graph.connect(pass.output(0), consumer.input(0)).unwrap();
    graph.step(Timestamp(1)).unwrap();
    assert!(graph.feedback_waiting(), "consumer asked to update again");

    let mut plain = |_: &NodeDescription| -> Result<Box<dyn Node>, NodeError> {
        Ok(Box::new(ExtraSource { with_extra: false }))
    };
    graph
        .replace(source, describe("plain"), &mut plain)
        .unwrap();
    let dropped = graph.take_dropped();
    assert_eq!(dropped.len(), 1, "rederive dropped the consumer's edge");
    assert_eq!(dropped[0].to, consumer.input(0), "dropped consumer input");
    assert!(
        !graph.feedback_waiting(),
        "cleared when rederive dropped the consumer's input"
    );
}

#[test]
fn a_context_built_outside_a_graph_tracks_update_again() {
    let mut rng = Rng::new(1);
    let mut context = Context::new(Timestamp(5), &mut rng, false)
        .with_read_licence(Licence::default())
        .with_load_older(Timestamp(2));
    assert!(!context.wants_update_again(), "starts false");
    context.update_again();
    assert!(context.wants_update_again(), "set after update_again");
}
