//! A broker that fills orders against past bars (DESIGN §10, T8).

use achart_core::{
    Change, Column, ColumnMeta, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input,
    Node, NodeError, Schema, SentEnd, Timestamp, changes_from_row, first_changed_row,
};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec;
use alloc::vec::Vec;

use crate::datasets::{
    F64Column, f64_column, keyed_by_time, optional_f64, time_key, wrong_input_count,
};
use crate::schemas::{ORDERS_TAG, fills_schema, positions_schema};
use working_order::{BarPrices, Instruction, OrderName, Orders, Outcome, WorkingOrder};

mod working_order;

/// Takes in each order at the first bar after it, fills it there or in a later bar while it
/// rests, and tracks the position and the profit or loss bar by bar (ADR 0049).
///
/// Input 0 is bars keyed by time with `open`, `high`, `low` and `close` columns, and input 1 is
/// orders of [`orders_schema`](crate::orders_schema), which only an output tagged
/// [`ORDERS_TAG`](crate::ORDERS_TAG) can feed. Output 0 is fills of [`fills_schema`], every
/// one with `live` false, and output 1 is a row of [`positions_schema`] for each bar.
///
/// At each bar the broker first takes in the order rows dated before it, in row order, so a
/// strategy that decided on a bar's close can't trade at a price from before it. A cancel
/// closes the order it names if it rests, and does nothing if the order filled, closed, or was
/// never placed. A second order of the same time and id as one taken in before is skipped.
/// Then each order it holds trades in the bar, in the order they came. An order that fills
/// fills in full: there are no partial fills, fees, slippage or limit on the position.
///
/// A market order fills at the open. A limit order fills at the open if the open is at its
/// limit or better, else at its limit if the bar's low (for a buy) or high (for a sell) reaches
/// it. A stop order fills at the open if the bar opens at or beyond its stop, as after a gap,
/// else at its stop if the bar's high (for a buy) or low (for a sell) reaches it. A stop-limit
/// order that reaches its stop at the open trades as a limit order over the whole bar. One that
/// reaches it during the bar fills at its stop if its limit allows, and otherwise rests as a
/// limit order from the next bar, since the bar can't tell whether the price came back to the
/// limit after the stop. A limit or stop that isn't a finite number refuses the order.
///
/// A market order needs the bar's open, and any other order the open, high and low. A bar that
/// lacks a price an order needs doesn't count for that order: an order for one bar waits for
/// the next bar that has the prices. Every order gets a row in the first bar after it: a fill,
/// a close, or a row of quantity 0 whose `remaining` says it rests. A later row reports its
/// fill, its cancel, or its close at the first bar after its `until`.
///
/// The profit or loss at a bar is the cash the fills so far brought in or paid, plus the
/// position valued at the bar's close. It is missing where the close is. Its licence allows
/// only what the licences of the opens, the closes and the quantities all allow, since it
/// is worked out from all three.
///
/// The broker isn't journaled, because its fills follow from its inputs, so a replay runs it
/// again (ADR 0027).
///
/// Each update reads the changes on both inputs and replays from the earliest bar that either
/// input's changes can reach, keeping the working orders, seen names, position and cash before
/// it. A new or forming bar replays only from that bar on, and a new order replays only bars
/// dated after it. A revise replays from the earliest bar or order it touches. A reset on bars
/// starts over, while a reset on orders with unchanged quantity metadata replays from the
/// earliest order time and emits only the fills and positions that changed.
#[derive(Clone, Debug, Default)]
pub struct BacktestBroker {
    /// The times of input 1 (orders) after the last update.
    order_times: Vec<Timestamp>,
    /// The orders' `quantity` metadata from the last reset, so an orders reset that changes it
    /// resets both outputs.
    quantity_meta: ColumnMeta,
    /// Per-bar state, working orders, seen names and undo log for rewinding to any bar.
    account: Account,
    /// The fills sent so far, in bar-row order.
    fills: SentFills,
    /// The positions sent so far, one per bar.
    positions: SentPositions,
}

impl BacktestBroker {
    /// A backtest broker.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The earliest bar row that either input's changes can reach and the first changed order
    /// row, or `None` after a reset on bars or an orders reset that changed `quantity` metadata.
    /// An orders reset with unchanged `quantity` metadata is treated as changing from order row
    /// 0 without resetting the outputs, avoiding reset loops over feedback edges (ADR 0042).
    fn first_changed(
        &self,
        bars_input: &Input<'_>,
        orders_input: &Input<'_>,
        bars: &Bars<'_>,
        orders: &Orders<'_>,
    ) -> Option<FirstChanged> {
        let first_bar = first_changed_row(self.positions.len(), bars_input.changes)?;
        let first_order = match first_changed_row(self.order_times.len(), orders_input.changes) {
            Some(row) => row,
            None if self.quantity_meta == *orders.quantity.meta() => 0,
            None => return None,
        };
        // An order removed or moved later affects bars after its old time; one inserted or moved
        // earlier affects bars after its new time. Earlier bars see the same orders as before.
        let first_order_time = match (
            self.order_times.get(first_order).copied(),
            orders.times.get(first_order).copied(),
        ) {
            (Some(old), Some(new)) => Some(old.min(new)),
            (old, new) => old.or(new),
        };
        let bar_from_orders = first_order_time.map_or(bars.times.len(), |time| {
            bars.times.partition_point(|&bar_time| bar_time <= time)
        });
        Some(FirstChanged {
            bar: first_bar.min(bar_from_orders),
            order: first_order,
        })
    }

    /// Replays from bar 0 and emits full resets of both outputs.
    fn reset_update(
        &mut self,
        bars: &Bars<'_>,
        orders: &Orders<'_>,
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.order_times.clear();
        self.order_times.extend_from_slice(orders.times);
        self.quantity_meta = orders.quantity.meta().clone();
        let replay = self.account.replay_from(0, bars, orders);
        let fills = fills_dataset(&replay.fills, bars, orders)?;
        let positions = positions_dataset(bars.times, &replay.positions, bars, orders)?;
        self.fills.replace_from(0, &replay.fills);
        self.positions
            .replace_from(0, bars.times, &replay.positions);
        Ok(vec![
            vec![Change::Reset(fills)],
            vec![Change::Reset(positions)],
        ])
    }

    /// Replays from `first.bar`, updates cached state, and emits only the rows that changed.
    fn incremental_update(
        &mut self,
        first: FirstChanged,
        bars: &Bars<'_>,
        orders: &Orders<'_>,
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.order_times.truncate(first.order);
        self.order_times
            .extend_from_slice(orders.times.get(first.order..).unwrap_or_default());
        let first_fill = self.account.fills_before(first.bar);
        let replay = self.account.replay_from(first.bar, bars, orders);
        let fill_changes = self.diff_fills(first_fill, &replay.fills, bars, orders)?;
        let position_changes = self.diff_positions(first.bar, &replay.positions, bars, orders)?;
        Ok(vec![fill_changes, position_changes])
    }

    /// Diffs `replayed` fills from `first_fill` against what was sent, updating cached fills.
    fn diff_fills(
        &mut self,
        first_fill: usize,
        replayed: &[Fill],
        bars: &Bars<'_>,
        orders: &Orders<'_>,
    ) -> Result<Vec<Change>, NodeError> {
        let same = self.fills.common_prefix_from(first_fill, replayed);
        let sent = self.fills.len();
        let sent_end = self.fills.end();
        let first_diff = first_fill + same;
        let tail = replayed.get(same..).unwrap_or_default();
        if first_diff == sent && tail.is_empty() {
            return Ok(Vec::new());
        }
        let rows = fills_dataset(tail, bars, orders)?;
        self.fills.replace_from(first_diff, tail);
        Ok(changes_from_row(first_diff, sent, rows, sent_end))
    }

    /// Diffs `replayed` positions from `first_bar` against what was sent, updating cached rows.
    fn diff_positions(
        &mut self,
        first_bar: usize,
        replayed: &[PositionRow],
        bars: &Bars<'_>,
        orders: &Orders<'_>,
    ) -> Result<Vec<Change>, NodeError> {
        let new_times = bars.times.get(first_bar..).unwrap_or_default();
        let same = self
            .positions
            .common_prefix_from(first_bar, new_times, replayed);
        let sent = self.positions.len();
        let sent_end = self.positions.end();
        let first_diff = first_bar + same;
        let tail_times = new_times.get(same..).unwrap_or_default();
        let tail_rows = replayed.get(same..).unwrap_or_default();
        if first_diff == sent && tail_rows.is_empty() {
            return Ok(Vec::new());
        }
        let rows = positions_dataset(tail_times, tail_rows, bars, orders)?;
        self.positions
            .replace_from(first_diff, tail_times, tail_rows);
        Ok(changes_from_row(first_diff, sent, rows, sent_end))
    }
}

impl Node for BacktestBroker {
    fn inputs(&self) -> Vec<Schema> {
        let bars = Schema {
            columns: vec![
                ColumnSpec::new("open", ColumnType::F64),
                ColumnSpec::new("high", ColumnType::F64),
                ColumnSpec::new("low", ColumnType::F64),
                ColumnSpec::new("close", ColumnType::F64),
            ],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        };
        let orders = Schema {
            columns: vec![
                ColumnSpec::new("id", ColumnType::I64),
                ColumnSpec::new("quantity", ColumnType::F64),
                ColumnSpec::new("limit", ColumnType::F64),
                ColumnSpec::new("stop", ColumnType::F64),
                ColumnSpec::new("until", ColumnType::Timestamp),
                ColumnSpec::new("cancels", ColumnType::Timestamp),
            ],
            key: Some(ColumnType::Timestamp),
            tags: vec![ORDERS_TAG.into()],
        };
        vec![bars, orders]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![fills_schema(), positions_schema()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [bars_input, orders_input] = inputs else {
            return Err(wrong_input_count("a backtest broker", 2, inputs.len()));
        };
        let bars = Bars::read(bars_input.dataset)?;
        let orders = Orders::read(orders_input.dataset)?;
        let changed = if context.starting_over() {
            None
        } else {
            self.first_changed(bars_input, orders_input, &bars, &orders)
        };
        match changed {
            None => self.reset_update(&bars, &orders),
            Some(first) => self.incremental_update(first, &bars, &orders),
        }
    }
}

/// The earliest bar row to replay and the first changed order row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FirstChanged {
    bar: usize,
    order: usize,
}

/// The bars' times and prices.
struct Bars<'a> {
    times: &'a [Timestamp],
    open: F64Column<'a>,
    high: F64Column<'a>,
    low: F64Column<'a>,
    close: F64Column<'a>,
}

impl<'a> Bars<'a> {
    fn read(input: &'a Dataset) -> Result<Self, NodeError> {
        Ok(Self {
            times: time_key(input, "bars")?,
            open: f64_column(input, "open", "bars")?,
            high: f64_column(input, "high", "bars")?,
            low: f64_column(input, "low", "bars")?,
            close: f64_column(input, "close", "bars")?,
        })
    }

    /// The open, high and low of bar `row`.
    fn prices(&self, row: usize) -> BarPrices {
        BarPrices {
            open: self.open.get(row),
            high: self.high.get(row),
            low: self.low.get(row),
        }
    }
}

/// What a row of the fills says about one order, aside from the bar's time.
#[derive(Clone, Copy, Debug)]
struct FillBody {
    /// The order the row is about.
    name: OrderName,
    quantity: f64,
    price: Option<f64>,
    /// The quantity still open after this row.
    remaining: f64,
}

impl FillBody {
    /// Whether both rows have the same order name and IEEE-754 float bits (including `-0.0`).
    fn same_bits(self, other: Self) -> bool {
        self.name == other.name
            && self.quantity.to_bits() == other.quantity.to_bits()
            && self.price.map(f64::to_bits) == other.price.map(f64::to_bits)
            && self.remaining.to_bits() == other.remaining.to_bits()
    }
}

/// A row of the fills, about one order.
#[derive(Clone, Copy, Debug)]
struct Fill {
    time: Timestamp,
    body: FillBody,
}

impl Fill {
    /// The row at `time` that fills all of `order` at `price`.
    fn filled(time: Timestamp, order: &WorkingOrder, price: f64) -> Self {
        Self {
            time,
            body: FillBody {
                name: order.name,
                quantity: order.quantity,
                price: Some(price),
                remaining: 0.0,
            },
        }
    }

    /// The row at `time` that closes the order called `name` unfilled.
    fn closed(time: Timestamp, name: OrderName) -> Self {
        Self {
            time,
            body: FillBody {
                name,
                quantity: 0.0,
                price: None,
                remaining: 0.0,
            },
        }
    }

    /// The row at `time` that says `order` rests, with all of it open.
    fn resting(time: Timestamp, order: &WorkingOrder) -> Self {
        Self {
            time,
            body: FillBody {
                remaining: order.quantity,
                ..Self::closed(time, order.name).body
            },
        }
    }
}

/// The position and profit or loss at one bar.
#[derive(Clone, Copy, Debug)]
struct PositionRow {
    position: f64,
    pnl: Option<f64>,
}

impl PositionRow {
    /// Whether both rows have the same IEEE-754 float bits (including `-0.0`).
    fn same_bits(self, other: Self) -> bool {
        self.position.to_bits() == other.position.to_bits()
            && self.pnl.map(f64::to_bits) == other.pnl.map(f64::to_bits)
    }
}

/// The fills sent so far, in bar-row order.
#[derive(Clone, Debug, Default)]
struct SentFills {
    times: Vec<Timestamp>,
    bodies: Vec<FillBody>,
}

impl SentFills {
    fn len(&self) -> usize {
        self.times.len()
    }

    fn end(&self) -> Option<SentEnd> {
        SentEnd::of_times(&self.times)
    }

    /// How many leading fills in `new` match the ones already sent from index `first` on.
    fn common_prefix_from(&self, first: usize, new: &[Fill]) -> usize {
        let times = self.times.get(first..).unwrap_or_default();
        let bodies = self.bodies.get(first..).unwrap_or_default();
        times
            .iter()
            .zip(bodies)
            .zip(new)
            .take_while(|&((&time, &body), fill)| time == fill.time && body.same_bits(fill.body))
            .count()
    }

    /// Replaces the sent fills from index `first` on with `new`.
    fn replace_from(&mut self, first: usize, new: &[Fill]) {
        self.times.truncate(first);
        self.bodies.truncate(first);
        for fill in new {
            self.times.push(fill.time);
            self.bodies.push(fill.body);
        }
    }
}

/// The positions sent so far, one per bar.
#[derive(Clone, Debug, Default)]
struct SentPositions {
    times: Vec<Timestamp>,
    rows: Vec<PositionRow>,
}

impl SentPositions {
    fn len(&self) -> usize {
        self.times.len()
    }

    fn end(&self) -> Option<SentEnd> {
        SentEnd::of_times(&self.times)
    }

    /// How many leading bars in `new_times`/`new_rows` match the ones sent from index `first` on.
    fn common_prefix_from(
        &self,
        first: usize,
        new_times: &[Timestamp],
        new_rows: &[PositionRow],
    ) -> usize {
        let times = self.times.get(first..).unwrap_or_default();
        let rows = self.rows.get(first..).unwrap_or_default();
        times
            .iter()
            .zip(rows)
            .zip(new_times.iter().zip(new_rows))
            .take_while(|&((&old_time, &old_row), (&new_time, &new_row))| {
                old_time == new_time && old_row.same_bits(new_row)
            })
            .count()
    }

    /// Replaces the sent positions from index `first` on with `new_times` and `new_rows`.
    fn replace_from(&mut self, first: usize, new_times: &[Timestamp], new_rows: &[PositionRow]) {
        self.times.truncate(first);
        self.rows.truncate(first);
        self.times.extend_from_slice(new_times);
        self.rows.extend_from_slice(new_rows);
    }
}

/// The broker's state after one bar, enough to rewind to it.
#[derive(Clone, Copy, Debug)]
struct BarState {
    /// The first order row not yet taken in after this bar.
    next_row: usize,
    position: f64,
    cash: f64,
    /// The undo log length after this bar.
    undo_len: usize,
    /// Total fills emitted through this bar.
    fills_end: usize,
}

/// One reversible step applied to [`Account`]'s order book during a bar.
#[derive(Clone, Copy, Debug)]
enum Undo {
    /// An order name entered `names_seen` without entering `working` (refused).
    Refused(OrderName),
    /// An order entered `working` at `seq` and its name entered `names_seen`.
    Placed { seq: usize, name: OrderName },
    /// A working order at `seq` was removed or reached its stop; its prior value was `order`.
    PutWorking { seq: usize, order: WorkingOrder },
}

/// The fills and positions produced while replaying a tail of bars.
struct Replay {
    fills: Vec<Fill>,
    positions: Vec<PositionRow>,
}

/// What the broker has done so far, bar by bar, with an undo log for rewinding to any bar.
#[derive(Clone, Debug, Default)]
struct Account {
    /// The first order row not yet taken in.
    next_row: usize,
    /// Next placement sequence number, keeping `working` in placement order.
    next_seq: usize,
    /// The names of every order taken in, so a second order with one of them is skipped.
    names_seen: BTreeSet<OrderName>,
    /// The orders taken in that haven't filled or closed, in placement order.
    working: BTreeMap<usize, WorkingOrder>,
    position: f64,
    /// What the fills brought in, less what they paid.
    cash: f64,
    /// Reversible mutations applied to `names_seen`, `working` and `next_seq`.
    undo: Vec<Undo>,
    /// State recorded after each bar processed so far.
    bars: Vec<BarState>,
}

impl Account {
    /// Total fills emitted by bars before `first_bar`.
    fn fills_before(&self, first_bar: usize) -> usize {
        first_bar
            .checked_sub(1)
            .and_then(|row| self.bars.get(row))
            .map_or(0, |state| state.fills_end)
    }

    /// Resets the account to before bar 0.
    fn clear(&mut self) {
        self.next_row = 0;
        self.next_seq = 0;
        self.names_seen.clear();
        self.working.clear();
        self.position = 0.0;
        self.cash = 0.0;
        self.undo.clear();
        self.bars.clear();
    }

    /// Restores the account to its state after `bar_count` bars (before bar `bar_count`).
    fn rewind_to(&mut self, bar_count: usize) {
        let Some(target) = bar_count
            .checked_sub(1)
            .and_then(|last| self.bars.get(last).copied())
        else {
            self.clear();
            return;
        };
        while self.undo.len() > target.undo_len {
            let Some(entry) = self.undo.pop() else {
                break;
            };
            self.undo_one(entry);
        }
        self.next_row = target.next_row;
        self.position = target.position;
        self.cash = target.cash;
        self.bars.truncate(bar_count);
    }

    /// Reverses one undo entry recorded during a bar.
    fn undo_one(&mut self, entry: Undo) {
        match entry {
            Undo::Refused(name) => {
                self.names_seen.remove(&name);
            }
            Undo::Placed { seq, name } => {
                self.working.remove(&seq);
                self.names_seen.remove(&name);
                self.next_seq = seq;
            }
            Undo::PutWorking { seq, order } => {
                self.working.insert(seq, order);
            }
        }
    }

    /// Rewinds to before `first_bar` and runs bars `first_bar..`, returning the fills and
    /// positions emitted there.
    fn replay_from(&mut self, first_bar: usize, bars: &Bars<'_>, orders: &Orders<'_>) -> Replay {
        self.rewind_to(first_bar);
        let fills_before = self.fills_before(first_bar);
        let remaining = bars.times.len().saturating_sub(first_bar);
        let mut fills = Vec::new();
        let mut positions = Vec::with_capacity(remaining);
        for (row, &time) in bars.times.iter().enumerate().skip(first_bar) {
            self.take_in_orders_before(time, orders, &mut fills);
            self.trade_bar(time, bars.prices(row), &mut fills);
            let pnl = bars
                .close
                .get(row)
                .map(|close| self.cash + self.position * close);
            positions.push(PositionRow {
                position: self.position,
                pnl,
            });
            self.bars.push(BarState {
                next_row: self.next_row,
                position: self.position,
                cash: self.cash,
                undo_len: self.undo.len(),
                fills_end: fills_before + fills.len(),
            });
        }
        Replay { fills, positions }
    }

    /// Takes in the order rows dated before the bar at `time`, in row order: places, cancels
    /// and refuses orders.
    fn take_in_orders_before(
        &mut self,
        time: Timestamp,
        orders: &Orders<'_>,
        fills: &mut Vec<Fill>,
    ) {
        let unread = orders.times.get(self.next_row..).unwrap_or_default();
        let due = unread
            .iter()
            .take_while(|&&order_time| order_time < time)
            .count();
        let end = self.next_row + due;
        for row in self.next_row..end {
            match orders.instruction(row) {
                Some(Instruction::Place(order)) => self.place(order),
                Some(Instruction::Cancel(name)) => self.cancel(time, name, fills),
                Some(Instruction::Refuse(name)) => self.refuse(time, name, fills),
                None => {}
            }
        }
        self.next_row = end;
    }

    /// Takes `order` in, unless an order of its name came before.
    fn place(&mut self, order: WorkingOrder) {
        if self.names_seen.insert(order.name) {
            let seq = self.next_seq;
            self.next_seq += 1;
            self.working.insert(seq, order);
            self.undo.push(Undo::Placed {
                seq,
                name: order.name,
            });
        }
    }

    /// Refuses the order called `name` at `time`, unless an order of its name came before.
    fn refuse(&mut self, time: Timestamp, name: OrderName, fills: &mut Vec<Fill>) {
        if self.names_seen.insert(name) {
            self.undo.push(Undo::Refused(name));
            fills.push(Fill::closed(time, name));
        }
    }

    /// Closes the order called `name` at `time` if it is working.
    fn cancel(&mut self, time: Timestamp, name: OrderName, fills: &mut Vec<Fill>) {
        let Some(&seq) = self
            .working
            .iter()
            .find_map(|(seq, order)| (order.name == name).then_some(seq))
        else {
            return;
        };
        if let Some(order) = self.working.remove(&seq) {
            self.undo.push(Undo::PutWorking { seq, order });
            fills.push(Fill::closed(time, name));
        }
    }

    /// Trades each working order in the bar at `time`, which traded at `bar`, and writes a row
    /// for each order that fills, closes, or rests with no row about it yet.
    fn trade_bar(&mut self, time: Timestamp, bar: BarPrices, fills: &mut Vec<Fill>) {
        let mut step = TradeStep {
            time,
            bar,
            position: &mut self.position,
            cash: &mut self.cash,
            undo: &mut self.undo,
            fills,
        };
        self.working.retain(|&seq, order| step.trade(seq, order));
    }
}

/// Disjoint borrows of [`Account`] needed while walking `working` inside `BTreeMap::retain`.
struct TradeStep<'a> {
    time: Timestamp,
    bar: BarPrices,
    position: &'a mut f64,
    cash: &'a mut f64,
    undo: &'a mut Vec<Undo>,
    fills: &'a mut Vec<Fill>,
}

impl TradeStep<'_> {
    /// Trades `order` (keyed by `seq`) in this bar; returns whether it stays in `working`.
    fn trade(&mut self, seq: usize, order: &mut WorkingOrder) -> bool {
        let before = *order;
        match order.trade(self.time, self.bar) {
            Outcome::Filled(price) => {
                *self.position += order.quantity;
                *self.cash -= order.quantity * price;
                self.undo.push(Undo::PutWorking { seq, order: before });
                self.fills.push(Fill::filled(self.time, order, price));
                false
            }
            Outcome::Closed => {
                self.undo.push(Undo::PutWorking { seq, order: before });
                self.fills.push(Fill::closed(self.time, order.name));
                false
            }
            Outcome::Rests => {
                self.rest(seq, before, order);
                true
            }
        }
    }

    /// Records the resting row on an order's first bar and logs a stop transition for rewind.
    fn rest(&mut self, seq: usize, before: WorkingOrder, order: &mut WorkingOrder) {
        if !order.answered {
            self.fills.push(Fill::resting(self.time, order));
            order.answered = true;
        }
        // Only `stop_reached` can change on an order carried across bar boundaries; a newly
        // placed order's `answered` flag is reverted when `Undo::Placed` removes it.
        if order.stop_reached != before.stop_reached {
            self.undo.push(Undo::PutWorking { seq, order: before });
        }
    }
}

/// Builds the fills dataset for `fills`, with the orders' quantity metadata and the bars' open
/// price metadata.
fn fills_dataset(
    fills: &[Fill],
    bars: &Bars<'_>,
    orders: &Orders<'_>,
) -> Result<Dataset, NodeError> {
    let times = fills.iter().map(|fill| fill.time).collect();
    let order_times = fills.iter().map(|fill| fill.body.name.time).collect();
    let ids = fills.iter().map(|fill| fill.body.name.id).collect();
    let quantities = fills.iter().map(|fill| fill.body.quantity).collect();
    let prices: Vec<Option<f64>> = fills.iter().map(|fill| fill.body.price).collect();
    let remaining = fills.iter().map(|fill| fill.body.remaining).collect();
    let quantity_meta = orders.quantity.meta();
    let columns = vec![
        Column::new("time", ColumnValues::Timestamp(times)),
        Column::new("order", ColumnValues::Timestamp(order_times)),
        Column::new("id", ColumnValues::I64(ids)),
        Column::new("quantity", ColumnValues::F64(quantities)).with_meta(quantity_meta.clone()),
        optional_f64("price", &prices, bars.open.meta().clone()),
        Column::new("remaining", ColumnValues::F64(remaining)).with_meta(quantity_meta.clone()),
        Column::new("live", ColumnValues::Bool(vec![false; fills.len()])),
    ];
    keyed_by_time(columns, "fills")
}

/// Builds the positions dataset for `times` and `rows`.
fn positions_dataset(
    times: &[Timestamp],
    rows: &[PositionRow],
    bars: &Bars<'_>,
    orders: &Orders<'_>,
) -> Result<Dataset, NodeError> {
    let positions = rows.iter().map(|row| row.position).collect();
    let pnl: Vec<Option<f64>> = rows.iter().map(|row| row.pnl).collect();
    let columns = vec![
        Column::new("time", ColumnValues::Timestamp(times.to_vec())),
        Column::new("position", ColumnValues::F64(positions))
            .with_meta(orders.quantity.meta().clone()),
        optional_f64("pnl", &pnl, pnl_meta(bars, orders)),
    ];
    keyed_by_time(columns, "positions")
}

/// The profit's metadata: the close's unit and decimals, and a licence that allows only what
/// the opens, the closes and the quantities all allow.
fn pnl_meta(bars: &Bars<'_>, orders: &Orders<'_>) -> ColumnMeta {
    let mut meta = bars.close.meta().derived();
    meta.licence = meta
        .licence
        .and(bars.open.meta().licence)
        .and(orders.quantity.meta().licence);
    meta
}

#[cfg(test)]
mod incremental_tests;
#[cfg(test)]
mod resting_tests;
#[cfg(test)]
mod tests;
