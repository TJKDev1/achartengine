//! Which changes carry history (ADR 0037, ADR 0044): a node's appends stay appends after a
//! revise of rows that arrived live, and go on as revises after anything else.

use super::replay_tests::describe;
use super::run::{Key, key_at};
use super::tests::{add_probe, bar, bars, bars_at, bars_output, needs_close, script};
use super::{Context, Graph, Input, Node, NodeError};
use crate::change::Change;
use crate::column::{Column, ColumnValues, Timestamp};
use crate::dataset::Dataset;
use crate::schema::Schema;
use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::vec;
use alloc::vec::Vec;

/// A node that answers each update with one new row, as a strategy adds an order on the bar
/// it just saw, so what reaches its consumers shows whether the graph kept it an append.
#[derive(Debug, Default)]
struct Tick {
    updates: i64,
}

impl Node for Tick {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        if context.starting_over() {
            return Ok(vec![vec![Change::Reset(bars(&[]))]]);
        }
        self.updates += 1;
        Ok(vec![vec![Change::Append(bar(self.updates, 0.0))]])
    }
}

/// Whether each step's row reached the consumers of a [`Tick`] as an append, for a source that
/// sends `batches`, one per step. The first step is the reset, so it's left out.
fn appended(batches: Vec<Vec<Change>>) -> Vec<bool> {
    let steps = batches.len();
    let mut graph = Graph::with_seed(1);
    let source = graph.add_node(script(batches), describe("node"));
    let tick = graph.add_node(Box::<Tick>::default(), describe("node"));
    let (probe, seen) = add_probe(&mut graph);
    graph.connect(source.output(0), tick.input(0)).unwrap();
    graph.connect(tick.output(0), probe.input(0)).unwrap();
    for _ in 0..steps {
        graph.wake(source);
        graph.step(Timestamp(0)).unwrap();
    }
    seen.seen()
        .iter()
        .skip(1)
        .map(|changes| match changes.as_slice() {
            [Change::Append(_)] => true,
            [Change::Revise { rows, .. }] if rows.is_empty() => false,
            other => panic!("expected one append or revise at the end, got {other:?}"),
        })
        .collect()
}

/// Bars at `times`, each with a close of 0.
fn at(times: &[i64]) -> Dataset {
    let times: Vec<Timestamp> = times.iter().copied().map(Timestamp).collect();
    bars_at(&times, &vec![0.0; times.len()])
}

#[test]
fn a_revise_of_live_rows_keeps_appends_appends() {
    let batches = vec![
        vec![Change::Reset(at(&[1, 2]))],
        vec![Change::Append(at(&[5]))],
        // Rewrites the first live row and adds one, as `Align::new` does when a forming bar
        // updates.
        vec![Change::Revise {
            rows: 2..3,
            with: at(&[5, 6]),
        }],
        // Rewrites only rows after the first live one.
        vec![Change::Revise {
            rows: 3..4,
            with: at(&[6, 7]),
        }],
        vec![Change::UpdateLast(at(&[7]))],
        // Removes live rows, leaving the first.
        vec![Change::Revise {
            rows: 3..4,
            with: at(&[]),
        }],
    ];
    assert_eq!(
        appended(batches),
        [true, true, true, true, true],
        "every change touched only live rows"
    );
}

#[test]
fn a_revise_that_reaches_older_rows_carries_history() {
    let batches = vec![
        vec![Change::Reset(at(&[1, 2]))],
        vec![Change::Append(at(&[5]))],
        // Starts at row 1, which came with the reset.
        vec![Change::Revise {
            rows: 1..3,
            with: at(&[2, 5, 6]),
        }],
        // Row 2 is the first that arrived live, but that revise made every row history.
        vec![Change::Revise {
            rows: 2..4,
            with: at(&[5, 6]),
        }],
        vec![Change::Append(at(&[8]))],
        // Rows from the append on are live again.
        vec![Change::Revise {
            rows: 4..5,
            with: at(&[8, 9]),
        }],
    ];
    assert_eq!(appended(batches), [true, false, false, true, true]);
}

#[test]
fn rows_dated_before_the_first_live_row_carry_history() {
    let batches = vec![
        vec![Change::Reset(at(&[]))],
        vec![Change::Append(at(&[5]))],
        // Older rows loaded in front of an output whose every row arrived live.
        vec![Change::Revise {
            rows: 0..0,
            with: at(&[1, 2]),
        }],
    ];
    assert_eq!(appended(batches), [true, false]);

    let batches = vec![
        vec![Change::Reset(at(&[1]))],
        vec![Change::Append(at(&[5]))],
        // Fills the gap before the first live row while rewriting it.
        vec![Change::Revise {
            rows: 1..2,
            with: at(&[3, 5]),
        }],
    ];
    assert_eq!(appended(batches), [true, false]);

    let batches = vec![
        vec![Change::Reset(at(&[1]))],
        vec![Change::Append(at(&[5]))],
        // Removes every live row.
        vec![Change::Revise {
            rows: 1..2,
            with: at(&[]),
        }],
    ];
    assert_eq!(appended(batches), [true, false]);
}

#[test]
fn rows_added_at_the_end_of_history_carry_history() {
    // As bar replay sends the bars its clock reaches: an output with no live row has nothing
    // the new rows can be live after.
    let batches = vec![
        vec![Change::Reset(at(&[1, 2]))],
        vec![Change::Revise {
            rows: 2..2,
            with: at(&[3]),
        }],
        vec![Change::Revise {
            rows: 3..3,
            with: at(&[4]),
        }],
    ];
    assert_eq!(appended(batches), [false, false]);
}

/// A node with one input that sends what `answers` holds next on each update.
#[derive(Debug)]
struct Answers(VecDeque<Vec<Change>>);

impl Node for Answers {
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
        Ok(vec![self.0.pop_front().unwrap_or_default()])
    }
}

#[test]
fn every_change_of_a_step_driven_by_history_carries_it() {
    let mut graph = Graph::with_seed(1);
    let source = graph.add_node(
        script([
            vec![Change::Reset(at(&[1]))],
            vec![Change::Append(at(&[5]))],
            vec![Change::Revise {
                rows: 0..0,
                with: at(&[0]),
            }],
            vec![Change::Append(at(&[6]))],
        ]),
        describe("node"),
    );
    // Each of its changes would keep its live rows, but the third and fourth answer the
    // source's older rows.
    let middle = graph.add_node(
        Box::new(Answers(VecDeque::from([
            vec![Change::Reset(at(&[1]))],
            vec![Change::Append(at(&[5]))],
            vec![Change::UpdateLast(at(&[5]))],
            vec![Change::Append(at(&[6]))],
        ]))),
        describe("node"),
    );
    let tick = graph.add_node(Box::<Tick>::default(), describe("node"));
    let (probe, seen) = add_probe(&mut graph);
    graph.connect(source.output(0), middle.input(0)).unwrap();
    graph.connect(middle.output(0), tick.input(0)).unwrap();
    graph.connect(tick.output(0), probe.input(0)).unwrap();
    for _ in 0..4 {
        graph.wake(source);
        graph.step(Timestamp(0)).unwrap();
    }
    let appends: Vec<bool> = seen
        .seen()
        .iter()
        .skip(1)
        .map(|changes| matches!(changes.as_slice(), [Change::Append(_)]))
        .collect();
    assert_eq!(appends, [true, false, true]);
}

#[test]
fn keys_compare_only_with_keys_of_their_type() {
    let cases = [
        (Key::F64(2.0), Key::F64(1.0), true),
        (Key::F64(1.0), Key::F64(1.0), true),
        (Key::F64(1.0), Key::F64(2.0), false),
        (Key::I64(2), Key::I64(1), true),
        (Key::I64(1), Key::I64(1), true),
        (Key::I64(1), Key::I64(2), false),
        (
            Key::Timestamp(Timestamp(2)),
            Key::Timestamp(Timestamp(1)),
            true,
        ),
        (
            Key::Timestamp(Timestamp(1)),
            Key::Timestamp(Timestamp(1)),
            true,
        ),
        (
            Key::Timestamp(Timestamp(1)),
            Key::Timestamp(Timestamp(2)),
            false,
        ),
        (Key::I64(2), Key::F64(1.0), false),
        (Key::F64(2.0), Key::Timestamp(Timestamp(1)), false),
    ];
    for (key, other, expected) in cases {
        assert_eq!(
            key.not_before(other),
            expected,
            "{key:?} is at or after {other:?}"
        );
    }
}

#[test]
fn key_at_reads_each_key_type() {
    let keyed = |values| Dataset::new(vec![Column::new("k", values)], Some("k")).unwrap();
    let floats = keyed(ColumnValues::F64(vec![1.0, 2.0]));
    assert_eq!(key_at(&floats, 1), Some(Key::F64(2.0)));
    assert_eq!(
        key_at(&keyed(ColumnValues::I64(vec![3, 4])), 1),
        Some(Key::I64(4))
    );
    assert_eq!(
        key_at(&keyed(ColumnValues::Timestamp(vec![Timestamp(5)])), 0),
        Some(Key::Timestamp(Timestamp(5)))
    );
    assert_eq!(key_at(&floats, 2), None, "no such row");
    let unkeyed = Dataset::new(vec![Column::new("k", ColumnValues::I64(vec![1]))], None).unwrap();
    assert_eq!(key_at(&unkeyed, 0), None, "no key");
}
