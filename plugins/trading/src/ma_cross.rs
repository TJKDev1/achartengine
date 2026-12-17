//! A strategy that trades the crossings of a fast and a slow moving average (DESIGN §10, T8).

use achart_core::{
    Change, ColumnMeta, ColumnSpec, ColumnType, Context, Dataset, Input, Node, NodeError, Schema,
    SentEnd, Timestamp, changes_from_row, first_changed_row,
};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Ordering;

use crate::datasets::{F64Column, f64_column, time_key, wrong_input_count};
use crate::order_rows::{NewOrder, OrderRows};
use crate::schemas::orders_schema;

/// Buys when a fast average crosses above a slow one, and sells what it bought when it crosses
/// back below.
///
/// Input 0 is the fast average and input 1 the slow one. Each is keyed by time and has the
/// `f64` column named in [`new`](Self::new), so two SMAs of the same bars fit. The output is an
/// orders dataset of [`orders_schema`].
///
/// The strategy is long or flat. It compares the averages at each time both have a value. A
/// crossing above buys `quantity` at that time, and a crossing below sells it if the strategy
/// holds it. Averages that touch and part again haven't crossed: a time where they are equal is
/// skipped. The first comparison is no crossing, so the strategy waits for one instead of
/// buying into a trend that is already under way.
///
/// It places market orders for one bar, each with id 0, and doesn't read its fills. It assumes
/// each order fills, as a backtest broker's market orders do. [`LimitDip`](crate::LimitDip)
/// reads its fills over a feedback edge (ADR 0042).
///
/// Each update reads the changes on both inputs and recomputes from the earliest row of the slow
/// average that either input's changes can reach, keeping the crossover state before it. A new
/// or forming bar compares only the rows from there on. A revise recomputes from the earliest
/// time it touches, and a reset of either input starts over.
#[derive(Clone, Debug)]
pub struct MaCross {
    fast: String,
    slow: String,
    quantity: f64,
    /// The times of input 0 after the last update.
    fast_times: Vec<Timestamp>,
    /// The crossover state after each row of input 1 from the last update.
    states: Vec<State>,
    /// The orders sent so far, in slow-row order.
    orders: SentOrders,
}

impl MaCross {
    /// A strategy that reads the column `fast` of input 0 and `slow` of input 1, and trades
    /// `quantity` at a time.
    ///
    /// `None` unless `quantity` is finite and above 0.
    #[must_use]
    pub fn new(fast: impl Into<String>, slow: impl Into<String>, quantity: f64) -> Option<Self> {
        (quantity.is_finite() && quantity > 0.0).then(|| Self {
            fast: fast.into(),
            slow: slow.into(),
            quantity,
            fast_times: Vec::new(),
            states: Vec::new(),
            orders: SentOrders::default(),
        })
    }

    /// The first changed row of input 0 and the earliest row of input 1 that either input's
    /// changes can reach, or `None` after a reset of either input.
    fn first_changed(
        &self,
        fast_input: &Input<'_>,
        slow_input: &Input<'_>,
        fast: Line<'_>,
        slow: Line<'_>,
    ) -> Option<(usize, usize)> {
        let first_fast = first_changed_row(self.fast_times.len(), fast_input.changes)?;
        let first_slow = first_changed_row(self.states.len(), slow_input.changes)?;
        // A row removed or moved later in `fast` affects its old time; one inserted or moved
        // earlier affects its new time. Earlier times are unchanged on both sides.
        let first_fast_time = match (
            self.fast_times.get(first_fast).copied(),
            fast.times.get(first_fast).copied(),
        ) {
            (Some(old), Some(new)) => Some(old.min(new)),
            (old, new) => old.or(new),
        };
        let slow_from_fast = first_fast_time.map_or(slow.times.len(), |time| {
            slow.times.partition_point(|&slow_time| slow_time < time)
        });
        Some((first_fast, first_slow.min(slow_from_fast)))
    }

    /// Walks `slow` from `first_slow` on, recording the crossover state after each row and
    /// returning every order placed there.
    fn orders_from(
        &mut self,
        first_slow: usize,
        fast: Line<'_>,
        slow: Line<'_>,
    ) -> Vec<PlacedOrder> {
        let mut state = first_slow
            .checked_sub(1)
            .and_then(|row| self.states.get(row).copied())
            .unwrap_or(State::Unseen);
        self.states.truncate(first_slow);
        let mut placed = Vec::new();
        // A longer average starts later, so walk the slow one's rows and look the fast one up.
        for (row, &time) in slow.times.iter().enumerate().skip(first_slow) {
            if let Some(side) =
                compare(fast.at(time), slow.values.get(row)).and_then(|order| state.advance(order))
            {
                placed.push(PlacedOrder {
                    slow_row: row,
                    time,
                    side,
                });
            }
            self.states.push(state);
        }
        placed
    }

    /// Builds the orders dataset for `orders`.
    fn orders_dataset(&self, orders: &[PlacedOrder]) -> Result<Dataset, NodeError> {
        let mut rows = OrderRows::default();
        for order in orders {
            let quantity = match order.side {
                Side::Buy => self.quantity,
                Side::Sell => -self.quantity,
            };
            rows.place(NewOrder::market(order.time, quantity));
        }
        rows.dataset(&ColumnMeta::default())
    }
}

impl Node for MaCross {
    fn inputs(&self) -> Vec<Schema> {
        vec![line_schema(&self.fast), line_schema(&self.slow)]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![orders_schema()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [fast_input, slow_input] = inputs else {
            return Err(wrong_input_count("an MA cross", 2, inputs.len()));
        };
        let fast = Line::read(fast_input.dataset, &self.fast, "fast average")?;
        let slow = Line::read(slow_input.dataset, &self.slow, "slow average")?;
        let changed = if context.starting_over() {
            None
        } else {
            self.first_changed(fast_input, slow_input, fast, slow)
        };
        let Some((first_fast, first_slow)) = changed else {
            self.fast_times.clear();
            self.fast_times.extend_from_slice(fast.times);
            let placed = self.orders_from(0, fast, slow);
            self.orders.replace_from(0, &placed);
            return Ok(vec![vec![Change::Reset(self.orders_dataset(&placed)?)]]);
        };
        self.fast_times.truncate(first_fast);
        self.fast_times
            .extend_from_slice(fast.times.get(first_fast..).unwrap_or_default());
        let placed = self.orders_from(first_slow, fast, slow);
        let first_order = self.orders.first_from(first_slow);
        let same = self.orders.common_prefix_from(first_order, &placed);
        let sent = self.orders.len();
        let sent_end = self.orders.end();
        self.orders.replace_from(first_order, &placed);
        let rows = self.orders_dataset(placed.get(same..).unwrap_or_default())?;
        Ok(vec![changes_from_row(
            first_order + same,
            sent,
            rows,
            sent_end,
        )])
    }
}

/// The crossover state after a row of the slow average.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// No non-equal comparison yet; flat.
    Unseen,
    /// Fast started above slow and hasn't fallen below yet; still flat.
    StartedAbove,
    /// Fast was last below slow; flat.
    Below,
    /// Fast crossed above slow; long.
    Long,
}

impl State {
    /// Updates the state for one comparison of fast against slow, returning the side of any
    /// order placed.
    fn advance(&mut self, ordering: Ordering) -> Option<Side> {
        let (next, side) = match (*self, ordering) {
            (Self::Unseen | Self::StartedAbove, Ordering::Greater) => (Self::StartedAbove, None),
            (Self::Unseen | Self::StartedAbove, Ordering::Less) => (Self::Below, None),
            (Self::Below, Ordering::Greater) => (Self::Long, Some(Side::Buy)),
            (Self::Long, Ordering::Less) => (Self::Below, Some(Side::Sell)),
            (state, Ordering::Equal)
            | (state @ Self::Below, Ordering::Less)
            | (state @ Self::Long, Ordering::Greater) => (state, None),
        };
        *self = next;
        side
    }
}

/// Direction of an order placed by [`MaCross`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Buy,
    Sell,
}

/// One order worked out during an update, before it is turned into a dataset row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PlacedOrder {
    /// The row of the slow average that placed this order.
    slow_row: usize,
    time: Timestamp,
    side: Side,
}

/// The orders sent so far, in slow-row order.
///
/// Orders strictly alternate buy and sell from order 0, so the time alone tells whether an order
/// at the same index changed.
#[derive(Clone, Debug, Default)]
struct SentOrders {
    slow_rows: Vec<usize>,
    times: Vec<Timestamp>,
}

impl SentOrders {
    fn len(&self) -> usize {
        self.times.len()
    }

    fn end(&self) -> Option<SentEnd> {
        SentEnd::of_times(&self.times)
    }

    /// The first order placed at or after `slow_row`.
    fn first_from(&self, slow_row: usize) -> usize {
        self.slow_rows.partition_point(|&row| row < slow_row)
    }

    /// How many leading orders in `new` match the ones already sent from index `first` on.
    fn common_prefix_from(&self, first: usize, new: &[PlacedOrder]) -> usize {
        self.times
            .get(first..)
            .unwrap_or_default()
            .iter()
            .zip(new)
            .take_while(|&(&sent_time, order)| sent_time == order.time)
            .count()
    }

    /// Replaces the orders from index `first` on with `new`.
    fn replace_from(&mut self, first: usize, new: &[PlacedOrder]) {
        self.slow_rows.truncate(first);
        self.times.truncate(first);
        for order in new {
            self.slow_rows.push(order.slow_row);
            self.times.push(order.time);
        }
    }
}

/// Compares two optional finite averages, returning `None` if either is missing.
fn compare(fast: Option<f64>, slow: Option<f64>) -> Option<Ordering> {
    fast?.partial_cmp(&slow?)
}

/// What the strategy needs of an average: the `f64` column `name` and a time key of any name.
fn line_schema(name: &str) -> Schema {
    Schema {
        columns: vec![ColumnSpec::new(name, ColumnType::F64)],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

/// One of the two averages: its times and values.
#[derive(Clone, Copy, Debug)]
struct Line<'a> {
    times: &'a [Timestamp],
    values: F64Column<'a>,
}

impl<'a> Line<'a> {
    fn read(input: &'a Dataset, column: &str, what: &str) -> Result<Self, NodeError> {
        Ok(Self {
            times: time_key(input, what)?,
            values: f64_column(input, column, what)?,
        })
    }

    /// The value at `time`, or `None` if there is no row at `time` or it has no value. Of rows
    /// that share a time, the first counts.
    fn at(self, time: Timestamp) -> Option<f64> {
        let row = self.times.partition_point(|&t| t < time);
        if self.times.get(row) != Some(&time) {
            return None;
        }
        self.values.get(row)
    }
}

#[cfg(test)]
mod tests;
