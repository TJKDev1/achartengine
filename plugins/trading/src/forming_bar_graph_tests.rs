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
/// The minute of the first bar the source sends with its reset.
const FIRST_HISTORY_MINUTE: i64 = 60;
/// The minute of the first bar the source appends live.
const FIRST_LIVE_MINUTE: i64 = 150;
/// The minute of the live bar on which the source loads the hour before its history.
const LOAD_OLDER_MINUTE: i64 = 200;
/// The minute after the last bar.
const END_MINUTE: i64 = 300;

/// Minute bars for the minutes in `range`, whose closes zigzag between 80 and 120 every 20
/// minutes. Every value of a bar is its close. The zigzag starts 5 minutes in, so each hour
/// opens at 100, between the extremes, and the closes cross it several times.
fn minutes(range: core::ops::Range<i64>) -> Dataset {
    let times: Vec<Timestamp> = range.clone().map(|n| Timestamp(n * MINUTE)).collect();
    let closes: Vec<f64> = range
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

/// A source of minute bars: its reset has the bars from [`FIRST_HISTORY_MINUTE`] up to
/// [`FIRST_LIVE_MINUTE`], and each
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

/// What the strategy and the alignment sent, change by change.
struct Sent {
    orders: Vec<Change>,
    aligned: Vec<Change>,
}

/// Runs a [`Feed`] through the strategy, asking it at [`LOAD_OLDER_MINUTE`] for the hour before
/// its history.
fn run_session_with_load_older() -> Sent {
    let mut graph = Graph::with_seed(1);
    let feed = Feed {
        first: FIRST_HISTORY_MINUTE,
        next: FIRST_LIVE_MINUTE,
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
    // The first step is the reset. Each step runs at the time of the bar it appends.
    for n in FIRST_LIVE_MINUTE - 1..END_MINUTE {
        if n == LOAD_OLDER_MINUTE {
            graph.load_older(feed, Timestamp(0));
        }
        graph.wake(feed);
        graph.step(Timestamp(n * MINUTE)).unwrap();
    }
    Sent {
        orders: orders.borrow().clone(),
        aligned: aligned.borrow().clone(),
    }
}

/// The minutes of the orders that `changes` adds as appends, or as revises of no rows: the
/// appends the graph held back.
fn order_minutes(changes: &[Change], appended: bool) -> Vec<i64> {
    changes
        .iter()
        .filter_map(|change| match change {
            Change::Append(rows) if appended => Some(times(rows)),
            Change::Revise { rows, with } if !appended && rows.is_empty() => Some(times(with)),
            Change::Reset(_)
            | Change::Append(_)
            | Change::UpdateLast(_)
            | Change::Revise { .. } => None,
        })
        .flatten()
        .map(|time| time / MINUTE)
        .collect()
}

#[test]
fn a_strategy_behind_a_forming_hour_sends_live_orders() {
    let Sent { orders, aligned } = run_session_with_load_older();
    let revises = aligned
        .iter()
        .filter(|change| matches!(change, Change::Revise { rows, .. } if !rows.is_empty()))
        .count();
    assert!(
        revises > 100,
        "the alignment rewrote the minutes of the forming hour on most of the 150 live steps, \
         {revises} times"
    );
    // The hour from minute 120 began in the history, so the orders in it are held back
    // until the next hour. Loading older bars at minute 200 makes every row history again,
    // until the hour from minute 240 begins.
    assert_eq!(
        order_minutes(&orders, true),
        [181, 191, 241, 251, 261, 271, 281, 291],
        "the orders on live bars arrive as appends, and no others"
    );
    assert_eq!(
        order_minutes(&orders, false),
        [151, 161, 171, 201, 211, 221, 231],
        "the orders in an hour that holds history are held back"
    );
}
