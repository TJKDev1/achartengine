//! A broker that fills orders against past bars (DESIGN §10, T8).

use achart_core::{
    Change, Column, ColumnMeta, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input,
    Node, NodeError, Schema, SentEnd, Timestamp, changes_from_row, first_changed_row,
};
use alloc::vec;
use alloc::vec::Vec;

use crate::datasets::{
    F64Column, f64_column, keyed_by_time, optional_bool, optional_f64, optional_timestamp,
    time_key, wrong_input_count,
};
use crate::schemas::{
    ORDERS_TAG, fills_schema, hand_orders_schema, open_orders_schema, positions_schema,
};
use book::{Book, BySource, Fill, FillBody, Mark, News, Source, WorkingOrder};
use in_bar::{BarPrices, Outcome};
use order_input::Orders;

mod book;
mod in_bar;
mod order_input;

/// Takes in each order at the first bar after it, fills it there or in a later bar while it
/// rests, and tracks the position and the profit or loss bar by bar (ADR 0049).
///
/// Input 0 is bars keyed by time with `open`, `high`, `low` and `close` columns. Input 1 is a
/// strategy's orders of [`orders_schema`](crate::orders_schema), which only an output tagged
/// [`ORDERS_TAG`](crate::ORDERS_TAG) can feed, and input 2 those placed by hand, of
/// [`hand_orders_schema`], which needs [`HAND_ORDERS_TAG`](crate::HAND_ORDERS_TAG) (ADR 0105). Both
/// orders inputs are optional.
///
/// Output 0 is fills of [`fills_schema`] that answer input 1, output 1 a row of
/// [`positions_schema`] for each bar, and output 2 fills that answer input 2. Every fill has `live`
/// false and the time of the bar it happened in, whichever way the bars arrive. Output 3 is the list
/// of [`open_orders_schema`] after the last bar. When it changes, only the rows from the first
/// change on go out, so a change that ends the list's first order replaces all of it. It is a reset
/// only when every output is.
///
/// At each bar the broker first takes in the order rows dated before it, in the order of their
/// times, so a strategy that decided on a bar's close can't trade at a price from before it. A
/// cancel closes the order it names if it rests, and does nothing if the order filled, closed, or
/// was never placed. A second order with the time and id of one taken in before on the same input is
/// skipped. Then each order it holds trades in the bar, in the order they came. An order that fills
/// fills in full: there are no partial fills, fees, slippage or limit on the position.
///
/// A row that replaces an order ends that one and takes its place. It is refused, and the old order
/// stays, if the old one trades the other way or isn't the row's own input's.
///
/// A closing order, with `closes` set, is cut down to what is held, and refused if nothing is. One
/// for one bar goes before the others and may close all of it, except that a strategy's leaves what
/// orders by hand claim. One that rests gets only what no other closing order claims. After an order
/// closes a part of the position, those claims are cut down to what is left: those of the order's
/// own input first, of each input's the stops last, and the newest first. When the position reaches zero or changes side, every closing
/// order ends. The broker allows a short position, so an order without `closes` is never a closing
/// one, whatever is held.
///
/// It makes no stops or targets yet, so it refuses an order with a `stop_loss` or a `take_profit`.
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
/// Each update reads the changes on every input and replays from the earliest bar that any
/// input's changes can reach, keeping the working orders, seen names, position and cash before
/// it. A new or forming bar replays only from that bar on, and a new order replays only bars
/// dated after it. A revise replays from the earliest bar or order it touches. A reset on bars
/// starts over, while a reset on orders with unchanged quantity metadata replays from the
/// earliest order time and emits only the rows that changed.
#[derive(Clone, Debug, Default)]
pub struct BacktestBroker {
    /// The times of both orders inputs after the last update.
    order_times: BySource<Vec<Timestamp>>,
    /// The `quantity` metadata of both orders inputs from the last reset, so an orders reset that
    /// changes it resets every output.
    quantity_meta: BySource<ColumnMeta>,
    /// Per-bar state and the order book, for rewinding to any bar.
    account: Account,
    /// The fills sent so far on each of the two outputs, in bar-row order.
    fills: BySource<SentFills>,
    /// The positions sent so far, one per bar.
    positions: SentPositions,
    /// The open orders sent last.
    open_orders: Vec<WorkingOrder>,
}

impl BacktestBroker {
    /// A backtest broker.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The earliest bar row that any input's changes can reach and the first changed row of each
    /// orders input, or `None` after a reset on bars or an orders reset that changed `quantity`
    /// metadata. An orders reset with unchanged `quantity` metadata is treated as changing from
    /// order row 0 without resetting the outputs, avoiding reset loops over feedback edges
    /// (ADR 0042).
    fn first_changed(&self, changes: Changes<'_>, inputs: &Inputs<'_>) -> Option<FirstChanged> {
        let first_bar = first_changed_row(self.positions.len(), changes.bars)?;
        let strategy = self.first_changed_order(Source::Strategy, changes.orders, inputs)?;
        let hand = self.first_changed_order(Source::Hand, changes.orders, inputs)?;
        let bars = &inputs.bars;
        // An order removed or moved later affects bars after its old time; one inserted or moved
        // earlier affects bars after its new time. Earlier bars see the same orders as before.
        let bar_from = |row: usize, source| {
            let old = self.order_times.get(source).get(row).copied();
            let new = inputs.orders.get(source).times.get(row).copied();
            let time = match (old, new) {
                (Some(old), Some(new)) => Some(old.min(new)),
                (old, new) => old.or(new),
            };
            time.map_or(bars.times.len(), |time| {
                bars.times.partition_point(|&bar_time| bar_time <= time)
            })
        };
        Some(FirstChanged {
            bar: first_bar
                .min(bar_from(strategy, Source::Strategy))
                .min(bar_from(hand, Source::Hand)),
            orders: BySource { strategy, hand },
        })
    }

    /// The first changed row of the orders of `source`, or `None` after a reset that changed their
    /// `quantity` metadata.
    fn first_changed_order(
        &self,
        source: Source,
        changes: BySource<&[Change]>,
        inputs: &Inputs<'_>,
    ) -> Option<usize> {
        let sent = self.order_times.get(source).len();
        first_changed_row(sent, changes.get(source)).or_else(|| {
            let meta = inputs.orders.get(source).quantity.meta();
            (self.quantity_meta.get(source) == meta).then_some(0)
        })
    }

    /// Replays from bar 0 and emits full resets of every output.
    fn reset_update(&mut self, inputs: &Inputs<'_>) -> Result<Vec<Vec<Change>>, NodeError> {
        for source in [Source::Strategy, Source::Hand] {
            let orders = inputs.orders.get(source);
            let times = self.order_times.get_mut(source);
            times.clear();
            times.extend_from_slice(orders.times);
            *self.quantity_meta.get_mut(source) = orders.quantity.meta().clone();
        }
        let replay = self.account.replay_from(0, inputs);
        let fills = fills_dataset(&replay.fills.strategy, Source::Strategy, inputs)?;
        let hand_fills = fills_dataset(&replay.fills.hand, Source::Hand, inputs)?;
        let positions = positions_dataset(inputs.bars.times, &replay.positions, inputs)?;
        let open = self.account.book.open_orders();
        let open_orders = open_orders_dataset(&open, inputs)?;
        self.fills.strategy.replace_from(0, &replay.fills.strategy);
        self.fills.hand.replace_from(0, &replay.fills.hand);
        self.positions
            .replace_from(0, inputs.bars.times, &replay.positions);
        self.open_orders = open;
        Ok([fills, positions, hand_fills, open_orders]
            .map(|dataset| vec![Change::Reset(dataset)])
            .into())
    }

    /// Replays from `first.bar`, updates cached state, and emits only the rows that changed.
    fn incremental_update(
        &mut self,
        first: FirstChanged,
        inputs: &Inputs<'_>,
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        for source in [Source::Strategy, Source::Hand] {
            let first_order = *first.orders.get(source);
            let new = inputs.orders.get(source).times.get(first_order..);
            let times = self.order_times.get_mut(source);
            times.truncate(first_order);
            times.extend_from_slice(new.unwrap_or_default());
        }
        let first_fill = self.account.fills_before(first.bar);
        let replay = self.account.replay_from(first.bar, inputs);
        Ok(vec![
            self.diff_fills(Source::Strategy, first_fill, &replay, inputs)?,
            self.diff_positions(first.bar, &replay.positions, inputs)?,
            self.diff_fills(Source::Hand, first_fill, &replay, inputs)?,
            self.diff_open_orders(inputs)?,
        ])
    }

    /// Diffs the replayed fills of `source`'s orders from `first_fill` against what was sent,
    /// updating cached fills.
    fn diff_fills(
        &mut self,
        source: Source,
        first_fill: BySource<usize>,
        replay: &Replay,
        inputs: &Inputs<'_>,
    ) -> Result<Vec<Change>, NodeError> {
        let (first_fill, replayed) = (*first_fill.get(source), replay.fills.get(source));
        let fills = self.fills.get_mut(source);
        let same = fills.common_prefix_from(first_fill, replayed);
        let sent = fills.len();
        let sent_end = fills.end();
        let first_diff = first_fill + same;
        let tail = replayed.get(same..).unwrap_or_default();
        if first_diff == sent && tail.is_empty() {
            return Ok(Vec::new());
        }
        let rows = fills_dataset(tail, source, inputs)?;
        fills.replace_from(first_diff, tail);
        Ok(changes_from_row(first_diff, sent, rows, sent_end))
    }

    /// Diffs `replayed` positions from `first_bar` against what was sent, updating cached rows.
    fn diff_positions(
        &mut self,
        first_bar: usize,
        replayed: &[PositionRow],
        inputs: &Inputs<'_>,
    ) -> Result<Vec<Change>, NodeError> {
        let new_times = inputs.bars.times.get(first_bar..).unwrap_or_default();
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
        let rows = positions_dataset(tail_times, tail_rows, inputs)?;
        self.positions
            .replace_from(first_diff, tail_times, tail_rows);
        Ok(changes_from_row(first_diff, sent, rows, sent_end))
    }

    /// Diffs the orders that are open now against those sent last.
    fn diff_open_orders(&mut self, inputs: &Inputs<'_>) -> Result<Vec<Change>, NodeError> {
        let open = self.account.book.open_orders();
        let same = self
            .open_orders
            .iter()
            .zip(&open)
            .take_while(|(sent, now)| sent.shows_same(now))
            .count();
        let sent = self.open_orders.len();
        let tail = open.get(same..).unwrap_or_default();
        if same == sent && tail.is_empty() {
            return Ok(Vec::new());
        }
        let rows = open_orders_dataset(tail, inputs)?;
        let times: Vec<Timestamp> = self.open_orders.iter().map(|o| o.name.time).collect();
        self.open_orders = open;
        Ok(changes_from_row(
            same,
            sent,
            rows,
            SentEnd::of_times(&times),
        ))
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
        // Without the columns of ADR 0105, so a strategy that doesn't have them still connects.
        let orders = Schema {
            columns: vec![
                ColumnSpec::new("time", ColumnType::Timestamp),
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
        vec![bars, orders, hand_orders_schema()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![
            fills_schema(),
            positions_schema(),
            fills_schema(),
            open_orders_schema(),
        ]
    }

    /// Both orders inputs are optional: the broker runs without a strategy, and without orders
    /// placed by hand.
    fn input_is_optional(&self, port: usize) -> bool {
        port > 0
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [bars, strategy, hand] = inputs else {
            return Err(wrong_input_count("a backtest broker", 3, inputs.len()));
        };
        let batches = Changes {
            bars: bars.changes,
            orders: BySource {
                strategy: strategy.changes,
                hand: hand.changes,
            },
        };
        let inputs = Inputs {
            bars: Bars::read(bars.dataset)?,
            orders: BySource {
                strategy: Orders::read(strategy.dataset, Source::Strategy)?,
                hand: Orders::read(hand.dataset, Source::Hand)?,
            },
        };
        let changed = if context.starting_over() {
            None
        } else {
            self.first_changed(batches, &inputs)
        };
        match changed {
            None => self.reset_update(&inputs),
            Some(first) => self.incremental_update(first, &inputs),
        }
    }
}

/// What the broker's inputs hold.
struct Inputs<'a> {
    bars: Bars<'a>,
    orders: BySource<Orders<'a>>,
}

/// What changed on the broker's inputs.
#[derive(Clone, Copy)]
struct Changes<'a> {
    bars: &'a [Change],
    orders: BySource<&'a [Change]>,
}

/// The earliest bar row to replay and the first changed row of each orders input.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FirstChanged {
    bar: usize,
    orders: BySource<usize>,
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
    /// The first row of each orders input not yet taken in after this bar.
    next_row: BySource<usize>,
    /// Where the book was after this bar.
    book: Mark,
    /// Total fills emitted on each output through this bar.
    fills_end: BySource<usize>,
}

/// The fills and positions produced while replaying a tail of bars.
struct Replay {
    fills: News,
    positions: Vec<PositionRow>,
}

/// What the broker has done so far, bar by bar.
#[derive(Clone, Debug, Default)]
struct Account {
    /// The first row of each orders input not yet taken in.
    next_row: BySource<usize>,
    book: Book,
    /// State recorded after each bar processed so far.
    bars: Vec<BarState>,
    /// The orders of the bar being traded, kept so each bar doesn't need new room for them.
    trading: Vec<usize>,
}

impl Account {
    /// The state after `bar_count` bars, or `None` before bar 0.
    fn state_after(&self, bar_count: usize) -> Option<BarState> {
        self.bars.get(bar_count.checked_sub(1)?).copied()
    }

    /// Total fills emitted on each output by bars before `first_bar`.
    fn fills_before(&self, first_bar: usize) -> BySource<usize> {
        self.state_after(first_bar)
            .map(|state| state.fills_end)
            .unwrap_or_default()
    }

    /// Restores the account to its state after `bar_count` bars (before bar `bar_count`).
    fn rewind_to(&mut self, bar_count: usize) {
        let state = self.state_after(bar_count);
        self.book
            .rewind_to(state.map(|state| state.book).unwrap_or_default());
        self.next_row = state.map(|state| state.next_row).unwrap_or_default();
        self.bars.truncate(bar_count);
    }

    /// Rewinds to before `first_bar` and runs bars `first_bar..`, returning the fills and
    /// positions emitted there.
    fn replay_from(&mut self, first_bar: usize, inputs: &Inputs<'_>) -> Replay {
        self.rewind_to(first_bar);
        let before = self.fills_before(first_bar);
        let bars = &inputs.bars;
        let remaining = bars.times.len().saturating_sub(first_bar);
        let mut fills = News::default();
        let mut positions = Vec::with_capacity(remaining);
        for (row, &time) in bars.times.iter().enumerate().skip(first_bar) {
            self.take_in_orders_before(time, &inputs.orders, &mut fills);
            self.trade_bar(time, bars.prices(row), &mut fills);
            let position = self.book.position();
            let pnl = bars
                .close
                .get(row)
                .map(|close| self.book.cash() + position * close);
            positions.push(PositionRow { position, pnl });
            self.bars.push(BarState {
                next_row: self.next_row,
                book: self.book.mark(),
                fills_end: BySource {
                    strategy: before.strategy + fills.strategy.len(),
                    hand: before.hand + fills.hand.len(),
                },
            });
        }
        Replay { fills, positions }
    }

    /// Trades the working orders in the bar at `time`, which traded at `bar`, and writes a row for
    /// each that fills, ends, or rests with no row about it yet.
    fn trade_bar(&mut self, time: Timestamp, bar: BarPrices, news: &mut News) {
        // Most orders rest on as they were. No other order's fill changes that, since what becomes of
        // an order doesn't depend on its size.
        let has_news = |order: &WorkingOrder| {
            let stop_reached = order.stop_reached;
            !order.answered || order.trade(time, bar) != Outcome::Rests { stop_reached }
        };
        self.book.put_in_trading_order(has_news, &mut self.trading);
        for &seq in &self.trading {
            // Another order's fill may have ended or cut it.
            let Some(order) = self.book.order(seq) else {
                continue;
            };
            match order.trade(time, bar) {
                Outcome::Filled(price) => {
                    self.book.fill(seq, (order.quantity, price), time, news);
                }
                Outcome::Closed => self.book.end(seq, time, news),
                Outcome::Rests { stop_reached } => {
                    self.book.rest(seq, stop_reached, time, news);
                }
            }
        }
    }

    /// Takes in the rows of both orders inputs dated before the bar at `time`, in the order of their
    /// times. Of two rows with one time the strategy's comes first, so a user can cancel an order
    /// placed at the time of the cancel.
    fn take_in_orders_before(
        &mut self,
        time: Timestamp,
        orders: &BySource<Orders<'_>>,
        news: &mut News,
    ) {
        let due = |source| {
            let times = orders.get(source).times;
            let unread = times.get(*self.next_row.get(source)..).unwrap_or_default();
            unread.iter().take_while(|&&order| order < time).count()
        };
        for _ in 0..due(Source::Strategy) + due(Source::Hand) {
            let next = |source| {
                let row = *self.next_row.get(source);
                Some((*orders.get(source).times.get(row)?, source, row))
            };
            let both = next(Source::Strategy).into_iter().chain(next(Source::Hand));
            let Some((_, source, row)) = both.min() else {
                return;
            };
            if let Some(instruction) = orders.get(source).instruction(row) {
                self.book.follow(&instruction, time, news);
            }
            *self.next_row.get_mut(source) += 1;
        }
    }
}

/// Builds the fills dataset for `fills`, which answer the orders of `source`, with those orders'
/// quantity metadata and the bars' open price metadata.
fn fills_dataset(
    fills: &[Fill],
    source: Source,
    inputs: &Inputs<'_>,
) -> Result<Dataset, NodeError> {
    let times = fills.iter().map(|fill| fill.time).collect();
    let order_times = fills.iter().map(|fill| fill.body.name.time).collect();
    let ids = fills.iter().map(|fill| fill.body.name.id).collect();
    let quantities = fills.iter().map(|fill| fill.body.quantity).collect();
    let prices: Vec<Option<f64>> = fills.iter().map(|fill| fill.body.price).collect();
    let remaining = fills.iter().map(|fill| fill.body.remaining).collect();
    let quantity_meta = inputs.orders.get(source).quantity.meta();
    let columns = vec![
        Column::new("time", ColumnValues::Timestamp(times)),
        Column::new("order", ColumnValues::Timestamp(order_times)),
        Column::new("id", ColumnValues::I64(ids)),
        Column::new("quantity", ColumnValues::F64(quantities)).with_meta(quantity_meta.clone()),
        optional_f64("price", &prices, inputs.bars.open.meta().clone()),
        Column::new("remaining", ColumnValues::F64(remaining)).with_meta(quantity_meta.clone()),
        Column::new("live", ColumnValues::Bool(vec![false; fills.len()])),
    ];
    keyed_by_time(columns, "fills")
}

/// Builds the positions dataset for `times` and `rows`.
fn positions_dataset(
    times: &[Timestamp],
    rows: &[PositionRow],
    inputs: &Inputs<'_>,
) -> Result<Dataset, NodeError> {
    let positions = rows.iter().map(|row| row.position).collect();
    let pnl: Vec<Option<f64>> = rows.iter().map(|row| row.pnl).collect();
    let columns = vec![
        Column::new("time", ColumnValues::Timestamp(times.to_vec())),
        Column::new("position", ColumnValues::F64(positions))
            .with_meta(quantity_meta(&inputs.orders)),
        optional_f64("pnl", &pnl, pnl_meta(inputs)),
    ];
    keyed_by_time(columns, "positions")
}

/// Builds the open orders dataset for `open`, sorted by name.
fn open_orders_dataset(open: &[WorkingOrder], inputs: &Inputs<'_>) -> Result<Dataset, NodeError> {
    let prices =
        |price: fn(&WorkingOrder) -> Option<f64>| -> Vec<_> { open.iter().map(price).collect() };
    let is_strategys = |order: &WorkingOrder| order.name.source == Source::Strategy;
    let until: Vec<Option<Timestamp>> = open.iter().map(WorkingOrder::until).collect();
    let price_meta = inputs.bars.open.meta();
    let remaining = open.iter().map(|order| order.quantity).collect();
    let columns = vec![
        Column::new(
            "time",
            ColumnValues::Timestamp(open.iter().map(|order| order.name.time).collect()),
        ),
        Column::new(
            "strategy",
            ColumnValues::Bool(open.iter().map(is_strategys).collect()),
        ),
        Column::new(
            "id",
            ColumnValues::I64(open.iter().map(|order| order.name.id).collect()),
        ),
        Column::new("remaining", ColumnValues::F64(remaining))
            .with_meta(quantity_meta(&inputs.orders)),
        optional_f64("limit", &prices(|order| order.limit), price_meta.clone()),
        optional_f64("stop", &prices(|order| order.stop), price_meta.clone()),
        optional_timestamp("until", &until),
        Column::new(
            "closes",
            ColumnValues::Bool(open.iter().map(|order| order.closes).collect()),
        ),
        optional_f64("stop_loss", &prices(|_| None), price_meta.clone()),
        optional_f64("take_profit", &prices(|_| None), price_meta.clone()),
        optional_timestamp("of", &vec![None; open.len()]),
        optional_bool("kept", &vec![None; open.len()]),
    ];
    keyed_by_time(columns, "open orders")
}

/// The metadata of quantities that both orders inputs make: the unit and decimals of the
/// strategy's, or of those placed by hand if the strategy's say nothing, and a licence that allows
/// only what both allow.
fn quantity_meta(orders: &BySource<Orders<'_>>) -> ColumnMeta {
    let (strategy, hand) = (orders.strategy.quantity.meta(), orders.hand.quantity.meta());
    let base = if *strategy == ColumnMeta::default() {
        hand
    } else {
        strategy
    };
    let mut meta = base.clone();
    meta.licence = strategy.licence.and(hand.licence);
    meta
}

/// The profit's metadata: the close's unit and decimals, and a licence that allows only what
/// the opens, the closes and the quantities all allow.
fn pnl_meta(inputs: &Inputs<'_>) -> ColumnMeta {
    let mut meta = inputs.bars.close.meta().derived();
    meta.licence = meta
        .licence
        .and(inputs.bars.open.meta().licence)
        .and(quantity_meta(&inputs.orders).licence);
    meta
}

#[cfg(test)]
mod closing_tests;
#[cfg(test)]
mod hand_tests;
#[cfg(test)]
mod incremental_tests;
#[cfg(test)]
mod resting_tests;
#[cfg(test)]
mod tests;
