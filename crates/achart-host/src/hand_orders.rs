//! The host's own node for orders the user places by hand (ADR 0105).
//!
//! It feeds the `hand_orders` input of one broker. It has no inputs, and only the host can add rows
//! to it, through the [`HandOrdersOutbox`] they share. Its output has the tag a broker's input for
//! such orders needs, which the host drops from every plugin's output.

use achart_abi::tags::ORDERS_BY_HAND;
use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Schema, Timestamp, Validity,
};
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::mem;

/// The kind of the host's node in its [`NodeDescription`](achart_core::NodeDescription). A plugin's id
/// can't have a colon, so no plugin can take it.
pub const HAND_ORDERS_KIND: &str = "achart:orders-by-hand";

/// How long a new order or a replacement may wait for its broker, in nanoseconds: 10 seconds. A host
/// drops one that has waited longer, since the user no longer expects it (ADR 0105, "Waiting for a
/// broker that starts over"). It is also how far a row
/// may be dated before the step that brings it and still count as live.
pub const HAND_ORDER_WAIT: u64 = 10_000_000_000;

/// What the host's node writes and a broker on paper reads: the columns of a strategy's orders and
/// `strategy`, keyed by `time`.
#[must_use]
pub fn hand_orders_schema() -> Schema {
    let column = |(name, kind): (&str, ColumnType)| ColumnSpec::new(name, kind);
    Schema {
        columns: [
            ("time", ColumnType::Timestamp),
            ("id", ColumnType::I64),
            ("quantity", ColumnType::F64),
            ("limit", ColumnType::F64),
            ("stop", ColumnType::F64),
            ("until", ColumnType::Timestamp),
            ("cancels", ColumnType::Timestamp),
            ("closes", ColumnType::Bool),
            ("replaces", ColumnType::Timestamp),
            ("stop_loss", ColumnType::F64),
            ("take_profit", ColumnType::F64),
            ("strategy", ColumnType::Bool),
        ]
        .map(column)
        .into(),
        key: Some(ColumnType::Timestamp),
        tags: vec![ORDERS_BY_HAND.into()],
    }
}

/// A row of `hand_orders`. ADR 0105 says what each column means to a broker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HandOrderRow {
    /// When the order was placed, which is part of its name.
    pub time: Timestamp,
    /// The rest of the order's name: 0 for a new order, and that of the order a row replaces or
    /// cancels.
    pub id: i64,
    /// What the row does.
    pub does: HandOrderAct,
}

/// What a [`HandOrderRow`] does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HandOrderAct {
    /// Places an order, in place of the resting one that was placed at `replaces` with the row's id
    /// if there is one.
    Place {
        /// The order.
        order: NewOrder,
        /// The time of the order it replaces.
        replaces: Option<Timestamp>,
    },
    /// Cancels the resting order that was placed at `placed` with the row's id.
    Cancel {
        /// The time of the order.
        placed: Timestamp,
        /// Whether the order came from the strategy's input.
        strategy: bool,
    },
}

/// An order to place: what it asks for, without its name.
///
/// Without a limit and a stop it is a market order, and with both it becomes a limit order once its
/// stop has traded. A broker may refuse an order for what it can't do, such as a `stop_loss` or a
/// `take_profit`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NewOrder {
    /// How much: above 0 buys and below 0 sells.
    pub quantity: f64,
    /// The worst price it may fill at.
    pub limit: Option<f64>,
    /// The price that has to trade before it counts.
    pub stop: Option<f64>,
    /// The last bar it may fill in, by the time that bar opens. Without it, the order lives for one
    /// bar. During its last bar an order is placed or replaced later than its `until`, so a host
    /// mustn't refuse it for that: only the broker knows its bars, and answers one that comes late.
    /// [`UNTIL_CANCELLED`](Self::UNTIL_CANCELLED) makes it rest until it fills or is cancelled.
    pub until: Option<Timestamp>,
    /// Whether it can only make a position smaller.
    pub closes: bool,
    /// The price at which what it buys or sells is closed again at a loss.
    pub stop_loss: Option<f64>,
    /// The price at which it is closed again at a gain.
    pub take_profit: Option<f64>,
}

impl NewOrder {
    /// The [`until`](Self::until) of an order that rests until it fills or is cancelled.
    pub const UNTIL_CANCELLED: Timestamp = Timestamp(i64::MAX);

    /// An order for `quantity` at the market, to start from: above 0 buys and below 0 sells.
    #[must_use]
    pub const fn market(quantity: f64) -> Self {
        Self {
            quantity,
            limit: None,
            stop: None,
            until: None,
            closes: false,
            stop_loss: None,
            take_profit: None,
        }
    }
}

/// The rows the host's node sends in its next update, which the host fills right before a step.
///
/// The host and every instance of one node share it, so it outlives a node the graph builds again.
#[derive(Clone, Debug, Default)]
pub struct HandOrdersOutbox(Rc<RefCell<Outbox>>);

#[derive(Debug, Default)]
struct Outbox {
    rows: Vec<HandOrderRow>,
    started: Option<Timestamp>,
}

impl HandOrdersOutbox {
    /// Puts `row` after those the node sends in its next update. The rows' times must rise, and be
    /// after [`started`](Self::started) and the node's last row.
    ///
    /// Only call it right before a step in which neither the node nor its broker
    /// [starts over](achart_core::Graph::will_start_over). A node that does drops its rows, since the
    /// broker's gate would never pass them.
    pub fn push(&self, row: HandOrderRow) {
        self.0.borrow_mut().rows.push(row);
    }

    /// The time of the step in which the node last started over, or `None` before its first. A row
    /// dated then or before counts as history, which no broker gets.
    #[must_use]
    pub fn started(&self) -> Option<Timestamp> {
        self.0.borrow().started
    }
}

/// The host's node: a source with one output, [`hand_orders_schema`], that sends the rows of its
/// [`HandOrdersOutbox`].
///
/// It starts empty, also after a restart of the app, so an order that didn't reach the broker isn't
/// sent then. It is journaled, so a replay shows the orders and asks nobody for them.
#[derive(Debug)]
pub struct HandOrdersNode {
    outbox: HandOrdersOutbox,
}

impl HandOrdersNode {
    /// The node for a broker on paper, which sends what the host puts in `outbox`.
    #[must_use]
    pub fn on_paper(outbox: HandOrdersOutbox) -> Self {
        Self { outbox }
    }
}

impl Node for HandOrdersNode {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![hand_orders_schema()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let mut outbox = self.outbox.0.borrow_mut();
        let rows = mem::take(&mut outbox.rows);
        if context.starting_over() {
            outbox.started = Some(context.now());
            return Ok(vec![vec![Change::Reset(dataset(&[])?)]]);
        }
        if rows.is_empty() {
            return Ok(vec![Vec::new()]);
        }
        Ok(vec![vec![Change::Append(dataset(&rows)?)]])
    }

    fn journaled(&self) -> bool {
        true
    }

    fn live_window(&self) -> u64 {
        HAND_ORDER_WAIT
    }
}

/// `rows` as a dataset of [`hand_orders_schema`].
fn dataset(rows: &[HandOrderRow]) -> Result<Dataset, NodeError> {
    let placed = |row: &HandOrderRow| match row.does {
        HandOrderAct::Place { order, .. } => Some(order),
        HandOrderAct::Cancel { .. } => None,
    };
    let numbers = |name, read: fn(NewOrder) -> Option<f64>| {
        let values = rows.iter().map(|row| placed(row).and_then(read));
        optional(name, values, 0.0, ColumnValues::F64)
    };
    let times = |name, read: fn(&HandOrderRow) -> Option<Timestamp>| {
        let none = Timestamp(0);
        optional(name, rows.iter().map(read), none, ColumnValues::Timestamp)
    };
    let flags = |name: &str, read: fn(&HandOrderRow) -> bool| {
        Column::new(name, ColumnValues::Bool(rows.iter().map(read).collect()))
    };
    let columns = vec![
        Column::new(
            "time",
            ColumnValues::Timestamp(rows.iter().map(|row| row.time).collect()),
        ),
        Column::new(
            "id",
            ColumnValues::I64(rows.iter().map(|row| row.id).collect()),
        ),
        numbers("quantity", |order| Some(order.quantity)),
        numbers("limit", |order| order.limit),
        numbers("stop", |order| order.stop),
        times("until", |row| match row.does {
            HandOrderAct::Place { order, .. } => order.until,
            HandOrderAct::Cancel { .. } => None,
        }),
        times("cancels", |row| match row.does {
            HandOrderAct::Place { .. } => None,
            HandOrderAct::Cancel { placed, .. } => Some(placed),
        }),
        flags(
            "closes",
            |row| matches!(row.does, HandOrderAct::Place { order, .. } if order.closes),
        ),
        times("replaces", |row| match row.does {
            HandOrderAct::Place { replaces, .. } => replaces,
            HandOrderAct::Cancel { .. } => None,
        }),
        numbers("stop_loss", |order| order.stop_loss),
        numbers("take_profit", |order| order.take_profit),
        flags("strategy", |row| {
            matches!(row.does, HandOrderAct::Cancel { strategy: true, .. })
        }),
    ];
    Dataset::new(columns, Some("time")).map_err(|error| NodeError {
        message: alloc::format!("the orders placed by hand don't make a dataset: {error}"),
    })
}

/// A column of `values`, with `none` in place of those that are missing.
fn optional<T: Copy>(
    name: impl Into<String>,
    values: impl Iterator<Item = Option<T>>,
    none: T,
    column: fn(Vec<T>) -> ColumnValues,
) -> Column {
    let (valid, values): (Vec<bool>, Vec<T>) = values
        .map(|value| (value.is_some(), value.unwrap_or(none)))
        .unzip();
    Column::with_validity(name, column(values), Validity::from_bools(valid))
}

#[cfg(test)]
mod tests;
