//! The orders of a strategy that went to a paper broker and have no answer yet (ADR 0105).

use achart_abi::orders::{
    ANSWER_COLUMNS, OPEN_ORDERS_COLUMNS, OrderName, asks_for_order, ends_order,
};
use achart_core::{Change, Column, ColumnValues, Dataset, Schema, Timestamp};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;

/// The most orders without an answer that are kept for one broker.
pub const MAX_UNANSWERED_ORDERS: usize = 4_096;

/// An order that went to a broker and that it hasn't answered, as the strategy's row has it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnansweredOrder {
    /// What the broker calls it.
    pub name: OrderName,
    /// Its size, above 0 for a buy. A row that replaces an order can come without one.
    pub quantity: Option<f64>,
    /// Its limit price.
    pub limit: Option<f64>,
    /// Its stop price.
    pub stop: Option<f64>,
    /// Whether it can only make a position smaller.
    pub closes: bool,
    /// Whether the broker has started over since the order went out, so nobody knows if it took it.
    pub is_unknown: bool,
}

/// The orders of a strategy that passed the gate of its paper broker and have no answer yet
/// (ADR 0105), from [`NodeLink::unanswered_orders`](crate::NodeLink::unanswered_orders).
///
/// The broker's node adds an order as its row passes. It takes the order out once the broker lists
/// it in `open_orders`, or says in `fills` that nothing is left of it. In doubt an order is in the
/// list although it has an answer, and never the other way round, so look for a name in the broker's
/// outputs before you say that nobody knows of it.
///
/// Clones share the orders, so an app can hand them to a node that is built again
/// ([`HostServices::with_unanswered_orders`](crate::HostServices::with_unanswered_orders)).
#[derive(Clone, Debug, Default)]
pub struct UnansweredOrders(Rc<RefCell<Unanswered>>);

/// An order's time and id.
type Name = (Timestamp, i64);

#[derive(Debug, Default)]
struct Unanswered {
    orders: BTreeMap<Name, UnansweredOrder>,
    /// The latest names that were answered since the broker started last. It skips a second row with
    /// one of them and doesn't answer it. It may not know those from before the start any more.
    answered: BTreeSet<Name>,
    /// How many starts have begun.
    starts: u64,
    /// How many starts had begun when orders were dropped last.
    dropped_after: Option<u64>,
    /// Whether several inputs take a strategy's orders, so one name can be that of two orders.
    names_are_shared: bool,
}

impl UnansweredOrders {
    /// None yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The orders, in the order of their names.
    #[must_use]
    pub fn list(&self) -> Vec<UnansweredOrder> {
        self.0.borrow().orders.values().copied().collect()
    }

    /// Whether some may be missing: more than [`MAX_UNANSWERED_ORDERS`] had no answer at once. It
    /// stays so until the broker has started over, which ends with a reset of `open_orders`. For a
    /// broker with several inputs for a strategy's orders it is always so.
    #[must_use]
    pub fn are_incomplete(&self) -> bool {
        let kept = self.0.borrow();
        kept.names_are_shared || kept.dropped_after.is_some()
    }

    /// Notes the orders in `changes`, which a broker gets on its orders input. Only an append brings
    /// new ones: a broker that keeps an account trades no others (ADR 0105).
    pub(crate) fn note_sent(&self, changes: &[Change]) {
        let mut kept = self.0.borrow_mut();
        for change in changes {
            let Change::Append(rows) = change else {
                continue;
            };
            let Some(orders) = OrderRows::of(rows) else {
                continue;
            };
            for order in (0..rows.row_count()).filter_map(|row| orders.order(row)) {
                kept.add(order);
            }
        }
    }

    /// Notes what the broker said in one update: `outputs` has a list of changes for each output.
    pub(crate) fn note_answers(&self, ports: AnswerPorts, outputs: &[Vec<Change>]) {
        let changes = |port| outputs.get(port).into_iter().flatten();
        let mut kept = self.0.borrow_mut();
        for change in changes(ports.fills) {
            kept.take_named(rows_in(change), "order", |rows, row| {
                let remaining = rows.column("remaining");
                ends_order(remaining.and_then(|remaining| number(remaining, row)))
            });
        }
        for change in changes(ports.open_orders) {
            kept.take_named(rows_in(change), "time", |rows, row| {
                rows.column("strategy")
                    .and_then(|strategy| flag(strategy, row))
                    == Some(true)
            });
        }
        let is_reset = |change: &Change| matches!(change, Change::Reset(_));
        if changes(ports.open_orders).any(is_reset) {
            kept.end_start();
        }
        kept.keep_to_limit();
    }

    /// Notes that the broker starts over, so nobody knows whether it took what it hasn't answered.
    /// It has `inputs` inputs for a strategy's orders.
    pub(crate) fn note_start(&self, inputs: usize) {
        let mut kept = self.0.borrow_mut();
        kept.starts += 1;
        kept.names_are_shared = inputs > 1;
        kept.answered.clear();
        for order in kept.orders.values_mut() {
            order.is_unknown = true;
        }
    }
}

impl Unanswered {
    fn add(&mut self, order: UnansweredOrder) {
        let name = (order.name.time, order.name.id);
        if self.answered.contains(&name) {
            return;
        }
        // The broker may never have got one that is unknown, and then this one is new to it.
        let waits = self.orders.get(&name).is_some_and(|old| !old.is_unknown);
        if !waits {
            self.orders.insert(name, order);
        }
    }

    /// Takes out each order that a row of `rows` names, with its time in the column `time`, if the
    /// row `answers` it.
    fn take_named(&mut self, rows: &Dataset, time: &str, answers: fn(&Dataset, usize) -> bool) {
        let (Some(times), Some(ids)) = (rows.column(time), rows.column("id")) else {
            return;
        };
        for row in 0..rows.row_count() {
            if self.orders.is_empty() {
                return;
            }
            if let (Some(time), Some(id)) = (timestamp(times, row), integer(ids, row))
                && self.orders.contains_key(&(time, id))
                && answers(rows, row)
            {
                self.orders.remove(&(time, id));
                self.answered.insert((time, id));
                if self.answered.len() > MAX_UNANSWERED_ORDERS {
                    self.answered.pop_first();
                }
            }
        }
    }

    /// Notes a reset of `open_orders`, which ends a start if one is under way. Orders dropped before
    /// it began turn up no more unless they are listed. Those dropped since then can.
    fn end_start(&mut self) {
        let starts = self.starts;
        self.dropped_after.take_if(|after| *after < starts);
    }

    /// Drops the latest orders past [`MAX_UNANSWERED_ORDERS`]. Only after an update, so a burst that
    /// the broker answers at once loses none.
    fn keep_to_limit(&mut self) {
        let extra = self.orders.len().saturating_sub(MAX_UNANSWERED_ORDERS);
        for _ in 0..extra {
            self.orders.pop_last();
            self.dropped_after = Some(self.starts);
        }
    }
}

fn rows_in(change: &Change) -> &Dataset {
    let (Change::Reset(rows)
    | Change::Append(rows)
    | Change::UpdateLast(rows)
    | Change::Revise { with: rows, .. }) = change;
    rows
}

/// The outputs on which a broker answers a strategy's orders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AnswerPorts {
    fills: usize,
    open_orders: usize,
}

impl AnswerPorts {
    /// Those among `outputs`, or `None` if the node isn't a broker that says what rests. The answers
    /// to a strategy's orders come before those to orders by hand (ADR 0105).
    pub(crate) fn of(outputs: &[Schema]) -> Option<Self> {
        let port_with = |names: &[&str]| {
            let has =
                |schema: &Schema, name: &str| schema.columns.iter().any(|own| own.name == name);
            outputs
                .iter()
                .position(|schema| names.iter().all(|name| has(schema, name)))
        };
        Some(Self {
            fills: port_with(&ANSWER_COLUMNS)?,
            open_orders: port_with(&OPEN_ORDERS_COLUMNS)?,
        })
    }
}

/// The columns of an orders dataset that say what a row asks for. One that an older strategy doesn't
/// have is `None`.
struct OrderRows<'a> {
    times: &'a Column,
    id: &'a Column,
    quantity: &'a Column,
    limit: Option<&'a Column>,
    stop: Option<&'a Column>,
    cancels: Option<&'a Column>,
    replaces: Option<&'a Column>,
    closes: Option<&'a Column>,
}

impl<'a> OrderRows<'a> {
    /// `None` if no row of `rows` can be an order, since no answer could name it.
    fn of(rows: &'a Dataset) -> Option<Self> {
        Some(Self {
            times: rows.key()?,
            id: rows.column("id")?,
            quantity: rows.column("quantity")?,
            limit: rows.column("limit"),
            stop: rows.column("stop"),
            cancels: rows.column("cancels"),
            replaces: rows.column("replaces"),
            closes: rows.column("closes"),
        })
    }

    /// The order that row `row` asks for, if it asks for one.
    fn order(&self, row: usize) -> Option<UnansweredOrder> {
        let id = integer(self.id, row);
        let quantity = number(self.quantity, row);
        let time_in = |column: Option<&Column>| timestamp(column?, row);
        let number_in = |column: Option<&Column>| number(column?, row);
        let (cancels, replaces) = (time_in(self.cancels), time_in(self.replaces));
        if !asks_for_order(id, quantity, cancels, replaces) {
            return None;
        }
        Some(UnansweredOrder {
            name: OrderName {
                strategy: true,
                time: timestamp(self.times, row)?,
                id: id?,
            },
            quantity,
            limit: number_in(self.limit),
            stop: number_in(self.stop),
            closes: self.closes.and_then(|closes| flag(closes, row)) == Some(true),
            is_unknown: false,
        })
    }
}

fn timestamp(column: &Column, row: usize) -> Option<Timestamp> {
    let ColumnValues::Timestamp(values) = &column.values else {
        return None;
    };
    values.get(row).copied().filter(|_| column.is_valid(row))
}

fn integer(column: &Column, row: usize) -> Option<i64> {
    let ColumnValues::I64(values) = &column.values else {
        return None;
    };
    values.get(row).copied().filter(|_| column.is_valid(row))
}

/// The number in `row`, unless it is missing, NaN or an infinity.
fn number(column: &Column, row: usize) -> Option<f64> {
    let ColumnValues::F64(values) = &column.values else {
        return None;
    };
    let value = values.get(row).copied().filter(|_| column.is_valid(row));
    value.filter(|value| value.is_finite())
}

fn flag(column: &Column, row: usize) -> Option<bool> {
    let ColumnValues::Bool(values) = &column.values else {
        return None;
    };
    values.get(row).copied().filter(|_| column.is_valid(row))
}

#[cfg(test)]
mod tests;
