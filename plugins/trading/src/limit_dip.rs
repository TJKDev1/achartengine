//! A strategy that rests limit orders, cancels stale ones, protects what it holds with a
//! stop-loss and reacts to its fills (ADR 0042, ADR 0049).

use achart_core::{
    Change, ColumnMeta, ColumnSpec, ColumnType, Context, Dataset, Input, Node, NodeError, Schema,
    SentEnd, Timestamp, changes_from_row, first_changed_row,
};
use alloc::vec;
use alloc::vec::Vec;

use crate::datasets::{
    F64Column, OptionalColumn, f64_column, optional_i64_column, time_key, timestamp_column,
    wrong_input_count,
};
use crate::order_rows::{NewOrder, OrderRows, SOLE_ID};
use crate::schemas::orders_schema;

/// The settings of a [`LimitDip`]. The fractions are of a price: 0.01 is 1%.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LimitDipSettings {
    /// How far below the close it bids, above 0 and below 1.
    pub dip: f64,
    /// How far above the price it paid it takes its profit, finite and above 0.
    pub target: f64,
    /// How far below the price it paid its stop-loss sits, above 0 and below 1.
    pub stop_loss: f64,
    /// How many bars a buy may rest before the strategy cancels it, at least 1.
    pub patience: usize,
    /// How much it buys, finite and above 0.
    pub quantity: f64,
}

/// Buys a dip with a resting limit order, protects what it bought with a stop-loss, and takes
/// its profit at a target above the price it paid.
///
/// Input 0 is bars keyed by time with a `close` column. Input 1 is the broker's fills, of
/// [`fills_schema`](crate::fills_schema), which reach it over a feedback edge
/// ([`Graph::connect_feedback`](achart_core::Graph::connect_feedback)). The output is orders of
/// [`orders_schema`]. Every order has id 0, since it has at most one out at a time.
///
/// It has at most one order out at a time, and decides at each bar's close:
///
/// - Holding nothing, it buys `quantity` with a limit of the close less the `dip`, resting
///   until cancelled. Once the broker has said the buy rests, and it has rested `patience`
///   bars, the strategy cancels it.
/// - Holding a position below its target, it sells all of it with a stop at the price it paid
///   less the `stop_loss`, resting until cancelled. When a close reaches the target, it
///   cancels the stop.
/// - Holding a position at a close at or above the target, it sells all of it with a limit at
///   the target, for one bar.
///
/// An order is out until the broker writes a row for it with a `remaining` of 0: it filled,
/// closed or was cancelled. A row with no `remaining` leaves it out, since the order may still
/// rest. A cancel doesn't end the order on its own, since the order may fill before the cancel
/// reaches the broker, and placing the next order before the broker answers could buy or sell
/// twice. While the order is still out and still stale, the strategy sends the cancel again
/// every `patience` bars, in case a disarmed gate dropped it. A partial fill counts for what
/// filled.
///
/// An order the broker never answers, such as one a disarmed gate dropped, keeps the strategy
/// waiting: it places nothing more, which is the cautious end when it can't tell what rests.
///
/// It counts only the fills dated before the bar it decides at, so an order or a cancel it
/// sent never changes when later fills arrive. Given a history in one step, it catches up over
/// the following steps, at least one for each order it places, since it places the next only
/// once the broker has answered the last (ADR 0042).
///
/// Each update reads the changes on both inputs and replays from the earliest bar that either
/// input's changes can reach, keeping the position, resting order and cancel state before it. A
/// new or forming bar replays only from that bar on, and a new fill replays only bars dated
/// after it. A revise replays from the earliest bar or fill it touches. A reset on bars starts
/// over, while a reset on fills replays from the earliest fill time and emits only the orders
/// that changed.
#[derive(Clone, Debug)]
pub struct LimitDip {
    settings: LimitDipSettings,
    /// The times of input 1 (fills) after the last update.
    fill_times: Vec<Timestamp>,
    /// The strategy's book after each row of input 0 (bars) from the last update.
    states: Vec<Book>,
    /// The orders and cancels sent so far, in bar-row order.
    orders: SentOrders,
}

impl LimitDip {
    /// A strategy with `settings`, or `None` if one of them is out of the range its field
    /// gives.
    #[must_use]
    pub fn new(settings: LimitDipSettings) -> Option<Self> {
        let positive = |value: f64| value.is_finite() && value > 0.0;
        let fraction = |value: f64| positive(value) && value < 1.0;
        let valid = fraction(settings.dip)
            && positive(settings.target)
            && fraction(settings.stop_loss)
            && settings.patience >= 1
            && positive(settings.quantity);
        valid.then(|| Self {
            settings,
            fill_times: Vec::new(),
            states: Vec::new(),
            orders: SentOrders::default(),
        })
    }

    /// The earliest bar row that either input's changes can reach and the first changed fill
    /// row, or `None` after a reset on bars. A reset on fills is treated as changing from fill
    /// row 0 without resetting the output, since schema and price metadata depend only on bars.
    fn first_changed(
        &self,
        bars_input: &Input<'_>,
        fills_input: &Input<'_>,
        bars: &Bars<'_>,
        fills: &Fills<'_>,
    ) -> Option<FirstChanged> {
        let first_bar = first_changed_row(self.states.len(), bars_input.changes)?;
        let first_fill = first_changed_row(self.fill_times.len(), fills_input.changes).unwrap_or(0);
        // A fill removed or moved later affects bars after its old time; one inserted or moved
        // earlier affects bars after its new time. Earlier bars see the same fills as before.
        let first_fill_time = match (
            self.fill_times.get(first_fill).copied(),
            fills.times.get(first_fill).copied(),
        ) {
            (Some(old), Some(new)) => Some(old.min(new)),
            (old, new) => old.or(new),
        };
        let bar_from_fills = first_fill_time.map_or(bars.times.len(), |time| {
            bars.times.partition_point(|&bar_time| bar_time <= time)
        });
        Some(FirstChanged {
            bar: first_bar.min(bar_from_fills),
            fill: first_fill,
        })
    }

    /// Replays from bar 0 and emits a full reset of the orders dataset.
    fn reset_update(
        &mut self,
        bars: &Bars<'_>,
        fills: &Fills<'_>,
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.fill_times.clear();
        self.fill_times.extend_from_slice(fills.times);
        let placed = self.orders_from(0, bars, fills);
        self.orders.replace_from(0, &placed);
        let price_meta = bars.close.meta().derived();
        let dataset = self.orders_dataset(&placed, &price_meta)?;
        Ok(vec![vec![Change::Reset(dataset)]])
    }

    /// Replays from `first.bar`, updates cached state, and emits only the orders that changed.
    fn incremental_update(
        &mut self,
        first: FirstChanged,
        bars: &Bars<'_>,
        fills: &Fills<'_>,
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.fill_times.truncate(first.fill);
        self.fill_times
            .extend_from_slice(fills.times.get(first.fill..).unwrap_or_default());
        let placed = self.orders_from(first.bar, bars, fills);
        let first_order = self.orders.first_from(first.bar);
        let same = self.orders.common_prefix_from(first_order, &placed);
        let sent = self.orders.len();
        let sent_end = self.orders.end();
        self.orders.replace_from(first_order, &placed);
        let first_diff = first_order + same;
        let tail = placed.get(same..).unwrap_or_default();
        if first_diff == sent && tail.is_empty() {
            return Ok(vec![Vec::new()]);
        }
        let price_meta = bars.close.meta().derived();
        let rows = self.orders_dataset(tail, &price_meta)?;
        Ok(vec![changes_from_row(first_diff, sent, rows, sent_end)])
    }

    /// Walks `bars` from `first_bar` on, recording the book after each bar and returning every
    /// order or cancel emitted there.
    fn orders_from(
        &mut self,
        first_bar: usize,
        bars: &Bars<'_>,
        fills: &Fills<'_>,
    ) -> Vec<PlannedRow> {
        let mut book = first_bar
            .checked_sub(1)
            .and_then(|row| self.states.get(row).copied())
            .unwrap_or_default();
        let next_fill = first_bar
            .checked_sub(1)
            .and_then(|row| bars.times.get(row))
            .map_or(0, |&prev_time| {
                fills
                    .times
                    .partition_point(|&answered| answered < prev_time)
            });
        self.states.truncate(first_bar);
        let mut fill_rows = (next_fill..fills.times.len()).peekable();
        let mut placed = Vec::new();
        for (row, &time) in bars.times.iter().enumerate().skip(first_bar) {
            let answered_before_bar = |&fill: &usize| {
                fills
                    .times
                    .get(fill)
                    .is_some_and(|&answered| answered < time)
            };
            while let Some(fill) = fill_rows.next_if(answered_before_bar) {
                book.apply_answer(fills, fill);
            }
            if let Some(close) = bars.close.get(row) {
                let bar = BarAt { row, time, close };
                match book.order_out {
                    Some(out) => self.cancel_if_due(&mut book, out, bar, &mut placed),
                    None => self.place_next(&mut book, bar, &mut placed),
                }
            }
            self.states.push(book);
        }
        placed
    }

    /// Cancels the order `out` at `bar` if it has gone stale: a buy that has rested `patience`
    /// bars, or a stop-loss on a position whose target the close reached. A cancel already sent
    /// is sent again only `patience` bars after the last.
    fn cancel_if_due(
        &self,
        book: &mut Book,
        out: OrderOut,
        bar: BarAt,
        placed: &mut Vec<PlannedRow>,
    ) {
        let resend_due = out
            .cancelled_at
            .is_none_or(|row| bar.row.saturating_sub(row) >= self.settings.patience);
        if !resend_due {
            return;
        }
        let stale = match out.purpose {
            Purpose::Entry => {
                out.rests && bar.row.saturating_sub(out.row) >= self.settings.patience
            }
            Purpose::StopLoss => bar.close >= self.target_price(book, bar.close),
            Purpose::TakeProfit => false,
        };
        if stale {
            placed.push(PlannedRow {
                bar_row: bar.row,
                time: bar.time,
                action: SentAction::Cancel {
                    order_time: out.time,
                },
            });
            book.order_out = Some(OrderOut {
                cancelled_at: Some(bar.row),
                ..out
            });
        }
    }

    /// Places the order for `bar` when none is out: a buy of the dip if it holds nothing, and
    /// otherwise a take-profit at the target or a stop-loss below it.
    fn place_next(&self, book: &mut Book, bar: BarAt, placed: &mut Vec<PlannedRow>) {
        let settings = self.settings;
        let (action, purpose) = if book.held <= 0.0 {
            let limit = bar.close * (1.0 - settings.dip);
            (
                SentAction::Entry {
                    limit_bits: limit.to_bits(),
                },
                Purpose::Entry,
            )
        } else if bar.close >= self.target_price(book, bar.close) {
            let target = self.target_price(book, bar.close);
            (
                SentAction::TakeProfit {
                    quantity_bits: (-book.held).to_bits(),
                    limit_bits: target.to_bits(),
                },
                Purpose::TakeProfit,
            )
        } else {
            let stop = book.paid.unwrap_or(bar.close) * (1.0 - settings.stop_loss);
            (
                SentAction::StopLoss {
                    quantity_bits: (-book.held).to_bits(),
                    stop_bits: stop.to_bits(),
                },
                Purpose::StopLoss,
            )
        };
        placed.push(PlannedRow {
            bar_row: bar.row,
            time: bar.time,
            action,
        });
        book.order_out = Some(OrderOut {
            time: bar.time,
            row: bar.row,
            purpose,
            rests: false,
            cancelled_at: None,
        });
    }

    /// The price it takes its profit at: the price it last paid plus the target. Without a
    /// price paid, which a broker should always report, it counts from `close`.
    fn target_price(&self, book: &Book, close: f64) -> f64 {
        book.paid.unwrap_or(close) * (1.0 + self.settings.target)
    }

    /// Builds the orders dataset for `rows` with `price_meta` on the limits and stops.
    fn orders_dataset(
        &self,
        rows: &[PlannedRow],
        price_meta: &ColumnMeta,
    ) -> Result<Dataset, NodeError> {
        let mut orders = OrderRows::default();
        for row in rows {
            match row.action {
                SentAction::Entry { limit_bits } => orders.place(NewOrder::resting_limit(
                    row.time,
                    self.settings.quantity,
                    f64::from_bits(limit_bits),
                )),
                SentAction::TakeProfit {
                    quantity_bits,
                    limit_bits,
                } => orders.place(NewOrder::limit_for_one_bar(
                    row.time,
                    f64::from_bits(quantity_bits),
                    f64::from_bits(limit_bits),
                )),
                SentAction::StopLoss {
                    quantity_bits,
                    stop_bits,
                } => orders.place(NewOrder::resting_stop(
                    row.time,
                    f64::from_bits(quantity_bits),
                    f64::from_bits(stop_bits),
                )),
                SentAction::Cancel { order_time } => orders.cancel(row.time, order_time),
            }
        }
        orders.dataset(price_meta)
    }
}

impl Node for LimitDip {
    fn inputs(&self) -> Vec<Schema> {
        let bars = Schema {
            columns: vec![ColumnSpec::new("close", ColumnType::F64)],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        };
        let fills = Schema {
            columns: vec![
                ColumnSpec::new("order", ColumnType::Timestamp),
                ColumnSpec::new("id", ColumnType::I64),
                ColumnSpec::new("quantity", ColumnType::F64),
                ColumnSpec::new("price", ColumnType::F64),
                ColumnSpec::new("remaining", ColumnType::F64),
            ],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        };
        vec![bars, fills]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![orders_schema()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [bars_input, fills_input] = inputs else {
            return Err(wrong_input_count("a limit dip", 2, inputs.len()));
        };
        let bars = Bars::read(bars_input.dataset)?;
        let fills = Fills::read(fills_input.dataset)?;
        let changed = if context.starting_over() {
            None
        } else {
            self.first_changed(bars_input, fills_input, &bars, &fills)
        };
        match changed {
            None => self.reset_update(&bars, &fills),
            Some(first) => self.incremental_update(first, &bars, &fills),
        }
    }
}

/// The earliest bar row to replay and the first changed fill row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FirstChanged {
    bar: usize,
    fill: usize,
}

/// One order or cancel worked out during an update, before it is turned into a dataset row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PlannedRow {
    /// The bar row that emitted this row.
    bar_row: usize,
    time: Timestamp,
    action: SentAction,
}

/// What a row of the strategy's orders dataset does, storing float fields as raw IEEE-754 bits
/// so prefix comparisons match the bit-level checks `Dataset` uses (including `-0.0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SentAction {
    Entry { limit_bits: u64 },
    TakeProfit { quantity_bits: u64, limit_bits: u64 },
    StopLoss { quantity_bits: u64, stop_bits: u64 },
    Cancel { order_time: Timestamp },
}

/// The orders and cancels sent so far, in bar-row order.
#[derive(Clone, Debug, Default)]
struct SentOrders {
    bar_rows: Vec<usize>,
    times: Vec<Timestamp>,
    actions: Vec<SentAction>,
}

impl SentOrders {
    fn len(&self) -> usize {
        self.times.len()
    }

    fn end(&self) -> Option<SentEnd> {
        SentEnd::of_times(&self.times)
    }

    /// The first order or cancel emitted at or after `bar_row`.
    fn first_from(&self, bar_row: usize) -> usize {
        self.bar_rows.partition_point(|&row| row < bar_row)
    }

    /// How many leading rows in `new` match the ones already sent from index `first` on.
    fn common_prefix_from(&self, first: usize, new: &[PlannedRow]) -> usize {
        let times = self.times.get(first..).unwrap_or_default();
        let actions = self.actions.get(first..).unwrap_or_default();
        times
            .iter()
            .zip(actions)
            .zip(new)
            .take_while(|&((&time, &action), row)| time == row.time && action == row.action)
            .count()
    }

    /// Replaces the sent rows from index `first` on with `new`.
    fn replace_from(&mut self, first: usize, new: &[PlannedRow]) {
        self.bar_rows.truncate(first);
        self.times.truncate(first);
        self.actions.truncate(first);
        for row in new {
            self.bar_rows.push(row.bar_row);
            self.times.push(row.time);
            self.actions.push(row.action);
        }
    }
}

/// The bars' times and closes.
struct Bars<'a> {
    times: &'a [Timestamp],
    close: F64Column<'a>,
}

impl<'a> Bars<'a> {
    fn read(input: &'a Dataset) -> Result<Self, NodeError> {
        Ok(Self {
            times: time_key(input, "bars")?,
            close: f64_column(input, "close", "bars")?,
        })
    }
}

/// The bar the strategy decides at: its row, its time and its close.
#[derive(Clone, Copy)]
struct BarAt {
    row: usize,
    time: Timestamp,
    close: f64,
}

/// The fills' times, the orders they are about, what filled at what price, and what remains.
struct Fills<'a> {
    times: &'a [Timestamp],
    order_times: &'a [Timestamp],
    ids: OptionalColumn<'a, i64>,
    quantity: F64Column<'a>,
    price: F64Column<'a>,
    remaining: F64Column<'a>,
}

impl<'a> Fills<'a> {
    fn read(input: &'a Dataset) -> Result<Self, NodeError> {
        Ok(Self {
            times: time_key(input, "fills")?,
            order_times: timestamp_column(input, "order", "fills")?,
            ids: optional_i64_column(input, "id", "fills")?,
            quantity: f64_column(input, "quantity", "fills")?,
            price: f64_column(input, "price", "fills")?,
            remaining: f64_column(input, "remaining", "fills")?,
        })
    }
}

/// What the strategy knows at a bar: the order it has out, and what it holds.
#[derive(Clone, Copy, Debug, Default)]
struct Book {
    order_out: Option<OrderOut>,
    /// The quantity the fills so far add up to.
    held: f64,
    /// The price of the last buy that filled.
    paid: Option<f64>,
}

/// The order the strategy has out.
#[derive(Clone, Copy, Debug)]
struct OrderOut {
    time: Timestamp,
    /// The bar row it was placed at.
    row: usize,
    purpose: Purpose,
    /// Whether the broker has said it rests.
    rests: bool,
    /// The bar row of the last cancel the strategy sent for it, if it sent one.
    cancelled_at: Option<usize>,
}

/// What an order is for.
#[derive(Clone, Copy, Debug)]
enum Purpose {
    Entry,
    StopLoss,
    TakeProfit,
}

impl Book {
    /// Takes in fill row `row` if it is about the order out: what filled, and whether the
    /// order is done. A row about any other order is ignored.
    fn apply_answer(&mut self, fills: &Fills<'_>, row: usize) {
        let Some(out) = self.order_out.as_mut() else {
            return;
        };
        let names_out =
            fills.order_times.get(row) == Some(&out.time) && fills.ids.get(row) == Some(SOLE_ID);
        if !names_out {
            return;
        }
        // Only a row that says nothing remains ends the order: one with no `remaining` may be
        // about an order that still rests, and placing the next could sell what it holds twice.
        match fills.remaining.get(row) {
            Some(0.0) => self.order_out = None,
            Some(_) => out.rests = true,
            None => {}
        }
        let Some(quantity) = fills.quantity.get(row) else {
            return;
        };
        self.held += quantity;
        if let Some(price) = fills.price.get(row)
            && quantity > 0.0
        {
            self.paid = Some(price);
        }
    }
}

#[cfg(test)]
mod tests;
