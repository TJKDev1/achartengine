//! A strategy fed by [`Align::new`] while the hour it takes is still forming (ADR 0044): its
//! orders on live bars arrive as appends, which a live broker's gate passes, and its orders on
//! bars that came as history never do.

use crate::MaCross;
use crate::test_support::{describe, times};
use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Graph, Input, Node,
    NodeError, Recomputed, Schema, Timestamp,
};
use achart_transforms::{Align, Resample};
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

/// A minute, in nanoseconds.
const MINUTE: i64 = 60_000_000_000;
/// The first bar the source sends with its reset, and the first it appends live.
const HISTORY: i64 = 60;
const LIVE: i64 = 150;
/// The live bar on which the source loads the hour before its history, and the last bar.
const LOAD_OLDER: i64 = 200;
const END: i64 = 300;

/// Minute bars `minutes`, whose closes zigzag between 80 and 120 every 20 minutes. Every value
/// of a bar is its close, so each hour opens at 100 and the closes cross it several times.
fn minutes(minutes: core::ops::Range<i64>) -> Dataset {
    let times: Vec<Timestamp> = minutes.clone().map(|n| Timestamp(n * MINUTE)).collect();
    let closes: Vec<f64> = minutes
        .map(|n| {
            let step = f64::from(u8::try_from((n + 5) % 20).unwrap());
            80.0 + (step - 10.0).abs() * 4.0
        })
        .collect();
    let mut columns = vec![Column::new("time", ColumnValues::Timestamp(times))];
    for name in ["open", "high", "low", "close"] {
        columns.push(Column::new(name, ColumnValues::F64(closes.clone())));
    }
    columns.push(Column::new(
        "volume",
        ColumnValues::F64(vec![1.0; closes.len()]),
    ));
    Dataset::new(columns, Some("time")).unwrap()
}

/// A source of minute bars: its reset has the bars from [`HISTORY`] up to [`LIVE`], and each
/// update after it appends the next bar. It loads older bars when the graph asks it to.
#[derive(Debug)]
struct Feed {
    /// The minute of its first bar.
    first: i64,
    /// The minute of the next bar it appends.
    next: i64,
}

impl Node for Feed {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn outputs(&self) -> Vec<Schema> {
        let mut columns = vec![ColumnSpec::new("time", ColumnType::Timestamp)];
        for name in ["open", "high", "low", "close", "volume"] {
            columns.push(ColumnSpec::new(name, ColumnType::F64));
        }
        vec![Schema {
            columns,
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }]
    }
    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        if context.starting_over() {
            return Ok(vec![vec![Change::Reset(minutes(self.first..self.next))]]);
        }
        let mut changes = Vec::new();
        if let Some(from) = context.load_older() {
            let from = from.0 / MINUTE;
            changes.push(Change::Revise {
                rows: 0..0,
                with: minutes(from..self.first),
            });
            self.first = from;
        }
        changes.push(Change::Append(minutes(self.next..self.next + 1)));
        self.next += 1;
        Ok(vec![changes])
    }
}

/// Records every change on its input.
#[derive(Debug)]
struct Recorder(Rc<RefCell<Vec<Change>>>);

impl Node for Recorder {
    fn inputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: Vec::new(),
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }]
    }
    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        for input in inputs {
            self.0.borrow_mut().extend_from_slice(input.changes);
        }
        Ok(Vec::new())
    }
}

/// What the strategy and the alignment sent, change by change, for a [`Feed`] asked at
/// [`LOAD_OLDER`] for the hour before its history.
fn run() -> (Vec<Change>, Vec<Change>) {
    let mut graph = Graph::with_seed(1);
    let feed = Feed {
        first: HISTORY,
        next: LIVE,
    };
    let feed = graph.add_node(Box::new(feed), describe("feed"));
    let hours = graph.add_node(
        Box::new(Resample::new(60 * MINUTE).unwrap()),
        describe("1h"),
    );
    let align = Align::new(vec![ColumnSpec::new("open", ColumnType::F64)]).unwrap();
    let align = graph.add_node(Box::new(align), describe("align"));
    // Trades the minute closes crossing the open of the hour they're in.
    let strategy = MaCross::new("open", "close", 1.0).unwrap();
    let strategy = graph.add_node(Box::new(Recomputed::new(strategy)), describe("strategy"));
    let orders = Rc::new(RefCell::new(Vec::new()));
    let aligned = Rc::new(RefCell::new(Vec::new()));
    let orders_probe = graph.add_node(Box::new(Recorder(Rc::clone(&orders))), describe("orders"));
    let align_probe = graph.add_node(Box::new(Recorder(Rc::clone(&aligned))), describe("aligned"));
    for (from, to) in [
        (feed.output(0), hours.input(0)),
        (feed.output(0), align.input(0)),
        (hours.output(0), align.input(1)),
        (align.output(0), strategy.input(0)),
        (feed.output(0), strategy.input(1)),
        (strategy.output(0), orders_probe.input(0)),
        (align.output(0), align_probe.input(0)),
    ] {
        graph.connect(from, to).unwrap();
    }
    // The first step is the reset.
    for n in LIVE - 1..END {
        if n == LOAD_OLDER {
            graph.load_older(feed, Timestamp(0));
        }
        graph.wake(feed);
        graph.step(Timestamp(n)).unwrap();
    }
    let orders = orders.borrow().clone();
    let aligned = aligned.borrow().clone();
    (orders, aligned)
}

/// The minutes of the orders each append in `changes` adds.
fn appended_minutes(changes: &[Change]) -> Vec<i64> {
    changes
        .iter()
        .filter_map(|change| match change {
            Change::Append(rows) => Some(times(rows)),
            Change::Reset(_) | Change::UpdateLast(_) | Change::Revise { .. } => None,
        })
        .flatten()
        .map(|time| time / MINUTE)
        .collect()
}

#[test]
fn a_strategy_behind_a_forming_hour_sends_live_orders() {
    let (orders, aligned) = run();
    let revises = aligned
        .iter()
        .filter(|change| matches!(change, Change::Revise { rows, .. } if !rows.is_empty()))
        .count();
    assert!(
        revises > 100,
        "the alignment rewrote the minutes of the forming hour on most steps, {revises} times"
    );
    // The hour from minute 120 began in the history, so the orders in it are held back
    // until the next hour. Loading older bars at minute 200 makes every row history again,
    // until the hour from minute 240 begins.
    assert_eq!(
        appended_minutes(&orders),
        [181, 191, 241, 251, 261, 271, 281, 291],
        "the orders on live bars arrive as appends, and no others"
    );
    let held_back: Vec<i64> = orders
        .iter()
        .filter_map(|change| match change {
            Change::Revise { rows, with } if rows.is_empty() => Some(times(with)),
            Change::Reset(_)
            | Change::Append(_)
            | Change::UpdateLast(_)
            | Change::Revise { .. } => None,
        })
        .flatten()
        .map(|time| time / MINUTE)
        .collect();
    assert_eq!(held_back, [151, 161, 171, 201, 211, 221, 231]);
}
