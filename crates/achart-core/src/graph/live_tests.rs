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

/// Runs `chain`, a source and the nodes after it, each feeding the next, then a probe, for
/// `steps` steps, and returns what the probe got in each.
fn run_chain(chain: Vec<Box<dyn Node>>, steps: usize) -> Vec<Vec<Change>> {
    let mut graph = Graph::with_seed(1);
    let ids: Vec<_> = chain
        .into_iter()
        .map(|node| graph.add_node(node, describe("node")))
        .collect();
    let (probe, seen) = add_probe(&mut graph);
    for pair in ids.windows(2) {
        if let [from, to] = pair {
            graph.connect(from.output(0), to.input(0)).unwrap();
        }
    }
    let (Some(&source), Some(last)) = (ids.first(), ids.last()) else {
        panic!("a chain needs a source");
    };
    graph.connect(last.output(0), probe.input(0)).unwrap();
    for _ in 0..steps {
        graph.wake(source);
        graph.step(Timestamp(0)).unwrap();
    }
    seen.seen()
}

/// Checks each of `steps`, a change a source sends after a reset to `history` and whether a
/// [`Tick`] after it then still appends, as `why` says.
fn check_ticks(history: Dataset, steps: &[(Change, bool, &str)]) {
    let batches = core::iter::once(vec![Change::Reset(history)])
        .chain(steps.iter().map(|(change, _, _)| vec![change.clone()]));
    let chain: Vec<Box<dyn Node>> = vec![script(batches), Box::<Tick>::default()];
    let seen = run_chain(chain, steps.len() + 1);
    // The first update is the reset.
    for ((_, appended, why), changes) in steps.iter().zip(seen.iter().skip(1)) {
        assert_eq!(
            matches!(changes.as_slice(), [Change::Append(_)]),
            *appended,
            "{why}: got {changes:?}"
        );
    }
    assert_eq!(
        seen.len(),
        steps.len() + 1,
        "the tick updated in every step"
    );
}

/// Bars at `times`, each with a close of 0.
fn bars_at_times(times: &[i64]) -> Dataset {
    let times: Vec<Timestamp> = times.iter().copied().map(Timestamp).collect();
    bars_at(&times, &vec![0.0; times.len()])
}

#[test]
fn a_revise_of_live_rows_keeps_appends_appends() {
    check_ticks(
        bars_at_times(&[1, 2]),
        &[
            (Change::Append(bars_at_times(&[5])), true, "a live row"),
            (
                Change::Revise {
                    rows: 2..3,
                    with: bars_at_times(&[5, 6]),
                },
                true,
                "rewrites the first live row and adds one, as `Align::new` does while a bar forms",
            ),
            (
                Change::Revise {
                    rows: 3..4,
                    with: bars_at_times(&[6, 7]),
                },
                true,
                "rewrites only rows after the first live one",
            ),
            (
                Change::UpdateLast(bars_at_times(&[7])),
                true,
                "updates the last row",
            ),
            (
                Change::Revise {
                    rows: 3..4,
                    with: bars_at_times(&[]),
                },
                true,
                "removes live rows, leaving the first",
            ),
        ],
    );
}

#[test]
fn a_revise_that_reaches_older_rows_carries_history() {
    check_ticks(
        bars_at_times(&[1, 2]),
        &[
            (Change::Append(bars_at_times(&[5])), true, "a live row"),
            (
                Change::Revise {
                    rows: 1..3,
                    with: bars_at_times(&[2, 5, 6]),
                },
                false,
                "starts at row 1, which came with the reset",
            ),
            (
                Change::Revise {
                    rows: 2..4,
                    with: bars_at_times(&[5, 6]),
                },
                false,
                "starts at the row that was live, but the last revise left no live rows",
            ),
            (
                Change::Append(bars_at_times(&[8])),
                true,
                "a live row again",
            ),
            (
                Change::Revise {
                    rows: 4..5,
                    with: bars_at_times(&[8, 9]),
                },
                true,
                "rewrites the rows from that append on",
            ),
        ],
    );
}

#[test]
fn rows_dated_before_the_first_live_row_carry_history() {
    let live = (Change::Append(bars_at_times(&[5])), true, "a live row");
    check_ticks(
        bars_at_times(&[]),
        &[
            live.clone(),
            (
                Change::Revise {
                    rows: 0..0,
                    with: bars_at_times(&[1, 2]),
                },
                false,
                "older rows loaded in front of an output whose every row arrived live",
            ),
        ],
    );
    check_ticks(
        bars_at_times(&[1]),
        &[
            live.clone(),
            (
                Change::Revise {
                    rows: 1..2,
                    with: bars_at_times(&[3, 5]),
                },
                false,
                "fills the gap before the first live row while rewriting it",
            ),
        ],
    );
    check_ticks(
        bars_at_times(&[1]),
        &[
            live,
            (
                Change::Revise {
                    rows: 1..2,
                    with: bars_at_times(&[]),
                },
                false,
                "removes every live row",
            ),
        ],
    );
}

#[test]
fn rows_added_at_the_end_of_history_carry_history() {
    let at_end = |row: usize, time| Change::Revise {
        rows: row..row,
        with: bars_at_times(&[time]),
    };
    let why = "added as bar replay adds the bars its clock reaches, to an output with no live row";
    check_ticks(
        bars_at_times(&[1, 2]),
        &[(at_end(2, 3), false, why), (at_end(3, 4), false, why)],
    );
}

#[test]
fn every_change_of_a_step_driven_by_history_carries_it() {
    let source = script([
        vec![Change::Reset(bars_at_times(&[1]))],
        vec![Change::Append(bars_at_times(&[5]))],
        vec![Change::Revise {
            rows: 0..0,
            with: bars_at_times(&[0]),
        }],
        vec![Change::Append(bars_at_times(&[6]))],
    ]);
    // Each of its changes would keep its live rows, but the third answers the source's older
    // rows, so only that step's row is held back.
    let middle = Answers(VecDeque::from([
        vec![Change::Reset(bars_at_times(&[1]))],
        vec![Change::Append(bars_at_times(&[5]))],
        vec![Change::UpdateLast(bars_at_times(&[5]))],
        vec![Change::Append(bars_at_times(&[6]))],
    ]));
    let chain: Vec<Box<dyn Node>> = vec![source, Box::new(middle), Box::<Tick>::default()];
    let appends: Vec<bool> = run_chain(chain, 4)
        .iter()
        .skip(1)
        .map(|changes| matches!(changes.as_slice(), [Change::Append(_)]))
        .collect();
    assert_eq!(appends, [true, false, true]);
}

#[test]
fn an_append_after_a_change_carrying_history_goes_on_as_a_revise() {
    let source = script([
        vec![Change::Reset(bars_at_times(&[1, 2]))],
        vec![Change::UpdateLast(bars_at_times(&[2]))],
    ]);
    // The second answer rewrites row 0, which came with the reset, then appends.
    let rewrite = Change::Revise {
        rows: 0..2,
        with: bars_at_times(&[1, 2]),
    };
    let middle = Answers(VecDeque::from([
        vec![Change::Reset(bars_at_times(&[1, 2]))],
        vec![rewrite.clone(), Change::Append(bars_at_times(&[3]))],
    ]));
    let chain: Vec<Box<dyn Node>> = vec![source, Box::new(middle)];
    let seen = run_chain(chain, 2);
    assert_eq!(
        seen.get(1),
        Some(&vec![
            rewrite,
            Change::Revise {
                rows: 2..2,
                with: bars_at_times(&[3]),
            },
        ]),
        "the append comes after rows that carry history, so it may be history too"
    );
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
            key.is_at_or_after(other),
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
