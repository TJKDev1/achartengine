//! A broker that fills orders against past bars (DESIGN §10, T8).

use achart_core::{
    Change, Column, ColumnMeta, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input,
    Node, NodeError, Schema, SentEnd, Timestamp, changes_from_row, first_changed_row,
};
use alloc::vec;
use alloc::vec::Vec;

use crate::datasets::{
    F64Column, f64_column, keyed_by_time, missing_f64, optional_f64, optional_str,
    optional_timestamp, time_key, wrong_input_count,
};
use crate::schemas::{
    ORDERS_TAG, fills_schema, hand_orders_schema, open_orders_schema, positions_schema,
};
use account::{Account, PositionRow, Replay};
use book::{Asked, BySource, Fill, FillBody, Reason, Source};
use in_bar::BarPrices;
use open_orders::OpenRow;
use order_input::Orders;

mod account;
mod book;
mod in_bar;
mod open_orders;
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
/// false and the time of the bar it happened in, whichever way the bars arrive. Output 3 is the
/// list of [`open_orders_schema`] after the last bar. When it changes, only the rows from the first
/// change on go out, so a change that ends the list's first order replaces all of it. It is a reset
/// only when every output is.
///
/// It has no starting balance, only the sum of what its trades brought in and paid, so `cash` and
/// `free_cash` are missing. It has no fees and no exchange behind it either, so `fee` and `message`
/// are missing too, and it has no output of [`terms_schema`](crate::terms_schema).
///
/// At each bar the broker first takes in the order rows dated before it, in the order of their
/// times, so a strategy that decided on a bar's close can't trade at a price from before it. A
/// cancel ends the order it names if it rests, and does nothing if the order filled, ended, or was
/// never placed, nor to a closing order whose time is over. A second order with the time and id of
/// one taken in before on the same input is skipped. Then the orders it holds trade in the bar:
/// first the closing orders for one bar or without a price, those placed by hand before a
/// strategy's, then the others in the order they came, and targets last. An order that fills fills
/// in full: there are no partial fills, fees, slippage or limit on the position.
///
/// A row that replaces an order ends that one and takes its place. It is refused, and the old order
/// stays, if the old one trades the other way or came on the other input, or if the new order's
/// time is over by then. A closing order whose time is over can still be replaced by a row dated no
/// later than the last time it could fill, unless the position closed since, so a stop for one bar
/// can be moved on that bar's close. What replaces a closing order is one too, whether or not its
/// row says so.
/// Such a row always gets an answer, also when it gives no quantity.
///
/// A closing order, with `closes` set, is cut down to what it may close, and refused if that is
/// nothing:
///
/// - One for one bar may close all that is held. If a strategy placed it, it may not close what
///   resting closing orders placed by hand are there for, whichever came first. So it is cut again
///   when it trades, if it waited for a bar with prices.
/// - One that rests may close only what no other resting closing order is there for. An order whose
///   `until` is before the bar no longer counts.
///
/// After any order closes a part of the position, the closing orders are cut to what is left: those
/// of that order's own input first, of each input's the stops last, and the newest first. A stop or
/// a target is as old as the fill that made it, and what took the place of a closing order as that
/// one. When the position reaches zero or changes side, every closing order ends. What rounding
/// leaves of the largest position since then is zero. The broker allows a short position, so an
/// order without `closes` is never a closing one, whatever is held.
///
/// What an order with a `stop_loss` or a `take_profit` opens gets a stop order or a target, a limit
/// order, that only closes and rests until it is cancelled. They act from the bar after the fill. A
/// stop and its target claim the same: what one sells comes off the other, and the other ends once
/// nothing is left for it. If one bar reaches both, the stop fills. If a stop with a limit is
/// reached in a bar and can't fill there, its target doesn't fill in that bar either.
///
/// Both have the time of their order. Their ids are the lower 32 bits of its id and a multiple of
/// 2^32, odd for a stop and even for a target: the first that isn't taken. They can be cancelled
/// and replaced as any order. Every stop that rests, placed or replacing another order, may have a
/// `take_profit`: it moves the target beside the stop, or makes one that lives as long as the stop.
/// If the last close has already reached that price, the row is refused and nothing changes. Any
/// other closing order with a `take_profit` is refused, and so is every one with a `stop_loss`. A
/// row that would put a second stop beside one that still rests is refused too.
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
/// an end, or a row of quantity 0 whose `remaining` says it rests. A later row reports its
/// fill, its cancel, or its end at the first bar after its `until`.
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
    open_orders: Vec<OpenRow>,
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
        let open = self.open_rows();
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

    /// The orders that are open now, sorted by name.
    fn open_rows(&self) -> Vec<OpenRow> {
        let open = self.account.book.open_orders();
        open.iter().map(OpenRow::of).collect()
    }

    /// Diffs the orders that are open now against those sent last.
    fn diff_open_orders(&mut self, inputs: &Inputs<'_>) -> Result<Vec<Change>, NodeError> {
        let open = self.open_rows();
        let same = self
            .open_orders
            .iter()
            .zip(&open)
            .take_while(|(sent, now)| sent.same_bits(now))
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

/// Builds the fills dataset for `fills`, which answer the orders of `source`, with those orders'
/// quantity metadata and the bars' open price metadata.
fn fills_dataset(
    fills: &[Fill],
    source: Source,
    inputs: &Inputs<'_>,
) -> Result<Dataset, NodeError> {
    let times = fills.iter().map(|fill| fill.time).collect();
    let order_times = fills.iter().map(|fill| fill.body.order.name.time).collect();
    let ids = fills.iter().map(|fill| fill.body.order.name.id).collect();
    let quantities = fills.iter().map(|fill| fill.body.quantity).collect();
    let prices: Vec<Option<f64>> = fills.iter().map(|fill| fill.body.price).collect();
    let remaining = fills.iter().map(|fill| fill.body.remaining).collect();
    let of_order = |column: fn(&Asked) -> Option<f64>| -> Vec<Option<f64>> {
        fills.iter().map(|fill| column(&fill.body.order)).collect()
    };
    let closes = fills.iter().map(|fill| fill.body.order.closes).collect();
    let came_with: Vec<Option<Timestamp>> = fills.iter().map(|fill| fill.body.order.of).collect();
    let reasons = fills.iter().map(|fill| fill.body.reason.map(Reason::word));
    let quantity_meta = inputs.orders.get(source).quantity.meta();
    let price_meta = inputs.bars.open.meta();
    let columns = vec![
        Column::new("time", ColumnValues::Timestamp(times)),
        Column::new("order", ColumnValues::Timestamp(order_times)),
        Column::new("id", ColumnValues::I64(ids)),
        Column::new("quantity", ColumnValues::F64(quantities)).with_meta(quantity_meta.clone()),
        optional_f64("price", &prices, price_meta.clone()),
        Column::new("remaining", ColumnValues::F64(remaining)).with_meta(quantity_meta.clone()),
        Column::new("live", ColumnValues::Bool(vec![false; fills.len()])),
        optional_f64(
            "asked",
            &of_order(|order| order.size),
            quantity_meta.clone(),
        ),
        // There are no fees here, and no exchange that says anything.
        missing_f64("fee", fills.len()),
        optional_f64("limit", &of_order(|order| order.limit), price_meta.clone()),
        optional_f64("stop", &of_order(|order| order.stop), price_meta.clone()),
        Column::new("closes", ColumnValues::Bool(closes)),
        optional_timestamp("of", &came_with),
        optional_str("reason", reasons)?,
        optional_str("message", fills.iter().map(|_| None))?,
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
    let averages: Vec<Option<f64>> = rows.iter().map(|row| row.average).collect();
    let free = rows.iter().map(|row| row.free).collect();
    let quantity_meta = quantity_meta(&inputs.orders);
    let columns = vec![
        Column::new("time", ColumnValues::Timestamp(times.to_vec())),
        Column::new("position", ColumnValues::F64(positions)).with_meta(quantity_meta.clone()),
        optional_f64("pnl", &pnl, pnl_meta(inputs)),
        optional_f64("average", &averages, average_meta(inputs)),
        Column::new("free", ColumnValues::F64(free)).with_meta(quantity_meta),
        // It has no starting balance, only the sum of what its trades brought in and paid.
        missing_f64("cash", rows.len()),
        missing_f64("free_cash", rows.len()),
    ];
    keyed_by_time(columns, "positions")
}

/// Builds the open orders dataset for `open`, sorted by name.
fn open_orders_dataset(open: &[OpenRow], inputs: &Inputs<'_>) -> Result<Dataset, NodeError> {
    let price_meta = inputs.bars.open.meta();
    open_orders::dataset(open, quantity_meta(&inputs.orders), price_meta)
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

/// The metadata of the average price paid: the open's unit and decimals, and a licence that allows
/// only what the opens and the quantities both allow.
fn average_meta(inputs: &Inputs<'_>) -> ColumnMeta {
    let mut meta = inputs.bars.open.meta().derived();
    meta.licence = meta.licence.and(quantity_meta(&inputs.orders).licence);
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
mod claims_tests;
#[cfg(test)]
mod closing_tests;
#[cfg(test)]
mod columns_tests;
#[cfg(test)]
mod exit_tests;
#[cfg(test)]
mod hand_tests;
#[cfg(test)]
mod incremental_tests;
#[cfg(test)]
mod resting_tests;
#[cfg(test)]
mod test_rows;
#[cfg(test)]
mod tests;
