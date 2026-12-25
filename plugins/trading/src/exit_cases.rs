//! What must come of stops and targets, step by step (ADR 0105).
//!
//! The table is plain values, so that every broker that makes stops and targets can run it: the
//! backtest, a paper account and a live broker. A [`Scope`] says which of them a case is for.
//!
//! The module is in the crate only with the feature `testing`, for the tests of such brokers:
//!
//! ```toml
//! [dev-dependencies]
//! achart-trading = { version = "...", features = ["testing"] }
//! ```
//!
//! # Running the cases
//!
//! Give each case a new broker with an empty account and the case's [`Market`]. For each [`Step`],
//! send it the `rows` and `by_hand`, let `then` happen, and compare what it did with the rest of
//! the step. This runs the table on the [`BacktestBroker`](crate::BacktestBroker), which reads a
//! whole history at once. So for each step it gets every row, and the bars up to that step. A
//! broker that goes on from bar to bar gets each step's rows and bar in turn.
//!
//! ```
//! use achart_core::{
//!     Change, Column, ColumnValues, Context, Dataset, Input, Node, Rng, Timestamp, Validity,
//! };
//! use achart_trading::exit_cases::{
//!     Bar, Case, Dated, Fill, Lives, Name, Order, Resting, Row, Scope, Step, Then, cases,
//! };
//! use achart_trading::{BacktestBroker, UNTIL_CANCELLED};
//!
//! // The table counts steps, and the test picks the times.
//! fn bar_time(step: i64) -> i64 {
//!     10 * step
//! }
//! fn row_time(step: i64, dated: Dated) -> i64 {
//!     match dated {
//!         Dated::BetweenBars => bar_time(step) - 5,
//!         Dated::AtTheLastBar => bar_time(step - 1),
//!     }
//! }
//! fn step_of(row_time: i64) -> i64 {
//!     (row_time + 10).div_euclid(10)
//! }
//!
//! // Columns of a dataset, with gaps where a value is missing.
//! fn floats(name: &str, rows: Vec<Option<f64>>) -> Column {
//!     let there = Validity::from_bools(rows.iter().map(Option::is_some));
//!     let values = rows.into_iter().map(Option::unwrap_or_default).collect();
//!     Column::with_validity(name, ColumnValues::F64(values), there)
//! }
//! fn times(name: &str, rows: Vec<Option<i64>>) -> Column {
//!     let there = Validity::from_bools(rows.iter().map(Option::is_some));
//!     let values = rows.into_iter().map(|time| Timestamp(time.unwrap_or_default())).collect();
//!     Column::with_validity(name, ColumnValues::Timestamp(values), there)
//! }
//! fn bools(name: &str, rows: Vec<Option<bool>>) -> Column {
//!     let there = Validity::from_bools(rows.iter().map(Option::is_some));
//!     let values = rows.into_iter().map(Option::unwrap_or_default).collect();
//!     Column::with_validity(name, ColumnValues::Bool(values), there)
//! }
//! fn dataset(times: Vec<i64>, mut columns: Vec<Column>) -> Dataset {
//!     let times = times.into_iter().map(Timestamp).collect();
//!     columns.insert(0, Column::new("time", ColumnValues::Timestamp(times)));
//!     Dataset::new(columns, Some("time")).unwrap()
//! }
//!
//! // The rows of all steps, as the orders dataset has them.
//! fn orders(case: &Case, rows_in: fn(&Step) -> &'static [Row]) -> Dataset {
//!     let steps = (0..).zip(case.steps);
//!     let rows: Vec<(i64, Row)> = steps
//!         .flat_map(|(index, step)| rows_in(step).iter().map(move |&row| (index, row)))
//!         .collect();
//!     let time = |step| row_time(step, case.dated);
//!     let order = |row| match row {
//!         Row::Place(_, order) | Row::Replace(_, order) => Some(order),
//!         Row::Cancel(_) => None,
//!     };
//!     let number = |name, value: fn(Order) -> Option<f64>| {
//!         floats(name, rows.iter().map(|&(_, row)| order(row).and_then(value)).collect())
//!     };
//!     let ids = rows.iter().map(|&(_, row)| match row {
//!         Row::Place(id, _) => id,
//!         Row::Replace(name, _) | Row::Cancel(name) => name.id,
//!     });
//!     let until = rows.iter().map(|&(_, row)| match order(row)?.lives {
//!         Lives::Unsaid => None,
//!         Lives::Until(step) => Some(bar_time(step)),
//!         Lives::UntilCancelled => Some(UNTIL_CANCELLED.0),
//!     });
//!     let cancels = rows.iter().map(|&(_, row)| match row {
//!         Row::Cancel(name) => Some(time(name.step)),
//!         Row::Place(..) | Row::Replace(..) => None,
//!     });
//!     let replaces = rows.iter().map(|&(_, row)| match row {
//!         Row::Replace(name, _) => Some(time(name.step)),
//!         Row::Place(..) | Row::Cancel(_) => None,
//!     });
//!     let closes = rows.iter().map(|&(_, row)| Some(order(row)?.closes));
//!     let columns = vec![
//!         Column::new("id", ColumnValues::I64(ids.collect())),
//!         number("quantity", |order| Some(order.size)),
//!         number("limit", |order| order.limit),
//!         number("stop", |order| order.stop),
//!         times("until", until.collect()),
//!         times("cancels", cancels.collect()),
//!         bools("closes", closes.collect()),
//!         times("replaces", replaces.collect()),
//!         number("stop_loss", |order| order.stop_loss),
//!         number("take_profit", |order| order.take_profit),
//!         // Only the orders by hand need this one. No case cancels a strategy's order by hand.
//!         bools("strategy", vec![None; rows.len()]),
//!     ];
//!     dataset(rows.iter().map(|&(step, _)| time(step)).collect(), columns)
//! }
//!
//! fn bars(steps: &[Step]) -> Dataset {
//!     let bars: Vec<Option<Bar>> = steps
//!         .iter()
//!         .map(|step| match step.then {
//!             Then::Bar(bar) => Some(bar),
//!             Then::BarWithoutPrices => None,
//!             Then::Fills(_) => unreachable!("only for `Scope::PartialFills`"),
//!         })
//!         .collect();
//!     let price = |name, of: fn(Bar) -> f64| {
//!         floats(name, bars.iter().map(|&bar| bar.map(of)).collect())
//!     };
//!     let columns = vec![
//!         price("open", |bar| bar.open),
//!         price("high", |bar| bar.high),
//!         price("low", |bar| bar.low),
//!         price("close", |bar| bar.close),
//!     ];
//!     dataset((0..).map(bar_time).take(bars.len()).collect(), columns)
//! }
//!
//! // Reads row `row` of a column.
//! fn float(data: &Dataset, name: &str, row: usize) -> Option<f64> {
//!     let column = data.column(name)?;
//!     let ColumnValues::F64(values) = &column.values else { return None };
//!     column.is_valid(row).then(|| values[row])
//! }
//! fn time(data: &Dataset, name: &str, row: usize) -> Option<i64> {
//!     let column = data.column(name)?;
//!     let ColumnValues::Timestamp(values) = &column.values else { return None };
//!     column.is_valid(row).then(|| values[row].0)
//! }
//! fn name(data: &Dataset, order: &str, row: usize) -> Name {
//!     let ColumnValues::I64(ids) = &data.column("id").unwrap().values else { unreachable!() };
//!     Name { step: step_of(time(data, order, row).unwrap()), id: ids[row] }
//! }
//!
//! fn run(case: &Case) {
//!     for (index, step) in case.steps.iter().enumerate() {
//!         let inputs = [
//!             bars(&case.steps[..=index]),
//!             orders(case, |step| step.rows),
//!             orders(case, |step| step.by_hand),
//!         ];
//!         let inputs = inputs.each_ref().map(|dataset| Input { dataset, changes: &[] });
//!         let mut rng = Rng::new(0);
//!         let mut context = Context::new(Timestamp(0), &mut rng, true);
//!         let outputs = BacktestBroker::new().update(&mut context, &inputs).unwrap();
//!         let outputs: Vec<&Dataset> = outputs
//!             .iter()
//!             .map(|changes| match &changes[..] {
//!                 [Change::Reset(dataset)] => dataset,
//!                 _ => unreachable!("a new broker gives whole datasets"),
//!             })
//!             .collect();
//!         let &[fills, positions, hand_fills, open] = &outputs[..] else { unreachable!() };
//!
//!         let mut filled = Vec::new();
//!         let mut ended = Vec::new();
//!         for told in [fills, hand_fills] {
//!             let ColumnValues::Str(reasons) = &told.column("reason").unwrap().values else {
//!                 unreachable!()
//!             };
//!             let now = Some(bar_time(index as i64));
//!             for row in (0..told.row_count()).filter(|&row| time(told, "time", row) == now) {
//!                 let name = name(told, "order", row);
//!                 if let Some(price) = float(told, "price", row) {
//!                     let size = float(told, "quantity", row).unwrap();
//!                     filled.push(Fill { name, size, price });
//!                 } else if float(told, "remaining", row) == Some(0.0) {
//!                     ended.push((name, reasons.get(row).unwrap()));
//!                 } // Otherwise it says that an order rests.
//!             }
//!         }
//!         let resting = (0..open.row_count()).map(|row| Resting {
//!             name: name(open, "time", row),
//!             size: float(open, "remaining", row).unwrap(),
//!             limit: float(open, "limit", row),
//!             stop: float(open, "stop", row),
//!             of: time(open, "of", row).map(step_of),
//!         });
//!
//!         let (mut fills, mut ends) = (step.fills.to_vec(), step.ended.to_vec());
//!         for fills in [&mut fills, &mut filled] {
//!             fills.sort_by_key(|fill| fill.name);
//!         }
//!         for ends in [&mut ends, &mut ended] {
//!             ends.sort_by_key(|&(name, _)| name);
//!         }
//!         let at = format!("{}, step {index}", case.name);
//!         assert_eq!(filled, fills, "{at}");
//!         assert_eq!(ended, ends, "{at}");
//!         assert_eq!(resting.collect::<Vec<_>>(), step.resting, "{at}");
//!         assert_eq!(float(positions, "position", index), Some(step.position), "{at}");
//!     }
//! }
//!
//! for case in cases() {
//!     match case.scope {
//!         Scope::All | Scope::WholeBars | Scope::ShortPositions => run(case),
//!         // A graph can't tell the backtest of a fill.
//!         Scope::PartialFills => {}
//!     }
//! }
//! ```
//!
//! # When things happen
//!
//! The table counts steps, and a test may pick any times that keep the order. Leave room for two
//! more times between two bars. `rows` are a strategy's and `by_hand` a user's, and [`Dated`] says
//! when the rows of a step were written.
//!
//! The bar of a step is complete, and it is over when the step ends. A broker that learns this only
//! from the next bar has to be told before the test compares, such as with one more bar that has no
//! prices and a time just after. An order lives to the first bar after its `until`, which would be
//! that extra bar. So a test that sends one makes its time the `until` of [`Lives::Until`] step
//! `n`, and dates the rows that are [`Dated::BetweenBars`] after it.
//!
//! An order's end shows in the step in which its time is over:
//!
//! - An order for one bar ends in the step of that bar, after everything else in it has traded.
//!   That is the first bar that has the prices it needs.
//! - One with [`Lives::Until`] step `n` still rests at the end of step `n`, and ends in step
//!   `n + 1`.
//! - One with [`Lives::UntilCancelled`] ends only by a row or a fill.
//!
//! # What to compare
//!
//! Compare `fills`, `ended`, `resting` and `position` exactly: prices and sizes are whole steps of
//! the market and exact in `f64`. Only the case about rounding has sizes that `f64` can't hold
//! exactly, and its position must still be exactly 0. The order within `fills` and within `ended`
//! doesn't count, so sort both sides by [`Name`] first.
//!
//! The table leaves out the rows that only say that an order rests or was cut, and the columns it
//! has no field for. A row that is skipped, or that cancels an order that isn't there, gets no
//! answer, so nothing in its step shows it.
//!
//! There are no fees and no slippage, and cash never runs out. Every fill has the price the bar
//! gives by the table of ADR 0049.
//!
//! The enums here are meant to be matched without a wildcard: a new kind of row, bar or scope then
//! breaks the build of a broker's tests, where it would otherwise go untested.

use crate::reason::{
    CANCELLED, EXPIRED, FLAT, GONE, INVALID, LATE, NOTHING_FREE, PARTNER_FILLED, REPLACED,
};

/// A market's smallest steps of price and size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Market {
    /// The smallest difference between two prices.
    pub price_step: f64,
    /// The smallest difference between two sizes.
    pub size_step: f64,
}

/// Which brokers a case is for. Skip the cases of a scope that isn't yours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Every broker that trades by whole bars or can be fed them, as a paper account can. Where an
    /// exchange fills the orders, the test's exchange fills them as `fills` says, and the test
    /// compares the rest.
    All,
    /// Brokers that trade by whole bars, as the backtest does. The case turns on what such a bar
    /// can't tell: which of two prices came first, or what the market did after a fill.
    WholeBars,
    /// Brokers that let a position go below zero, as the backtest does. A sale there is a closing
    /// order only if its row says so.
    ShortPositions,
    /// Brokers whose tests can hand them a fill for part of an order. Only these cases have
    /// [`Then::Fills`], and they have bars too.
    PartialFills,
}

/// When the rows of a case were written, which decides the fills their writer had seen. The size of
/// an order that takes another's place is what may still fill from then on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dated {
    /// After the bar of the step before is over, and before the next one begins, as a user's rows.
    /// Their writer saw what that bar filled.
    BetweenBars,
    /// At the time of the bar of the step before, as the rows a strategy writes on its close. What
    /// that bar filled counts as filled since. In step 0 this is a time before the first bar.
    AtTheLastBar,
}

/// Orders, what the market did, and what must come of them.
#[derive(Clone, Copy, Debug)]
pub struct Case {
    /// What the case shows, different for each.
    pub name: &'static str,
    /// Which brokers it is for.
    pub scope: Scope,
    /// Which time its rows have.
    pub dated: Dated,
    /// The market it trades.
    pub market: Market,
    /// What happens, starting with an empty account.
    pub steps: &'static [Step],
}

/// Rows, then one bar, and what the broker says after it.
#[derive(Clone, Copy, Debug)]
pub struct Step {
    /// What a strategy asks for.
    pub rows: &'static [Row],
    /// What the user asks for by hand, taken in after the strategy's rows. They replace and cancel
    /// only orders placed by hand. Where a case has both, their orders have different ids.
    pub by_hand: &'static [Row],
    /// What the market does after the rows.
    pub then: Then,
    /// The fills. Their order doesn't count.
    pub fills: &'static [Fill],
    /// The orders that were refused, or ended without filling whole, each with its word of
    /// [`reason`](crate::reason). Their order doesn't count.
    pub ended: &'static [(Name, &'static str)],
    /// The orders that rest afterwards, sorted by step and then by id.
    pub resting: &'static [Resting],
    /// What is held afterwards.
    pub position: f64,
}

/// What names an order: the step whose rows placed it, or placed the order it came with, and its
/// id. In the orders dataset the step is a time, that of the step's rows.
///
/// The broker makes the ids of the stops and targets an order comes with. The `n`th stop of the
/// order `id` has `id + ((2 * n - 1) << 32)` and its `n`th target `id + ((2 * n) << 32)`, counted
/// from 1. The first stop of order 0 is then 4294967296, and its first target 8589934592.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Name {
    /// Which step, counted from 0.
    pub step: i64,
    /// The order's id, as in the `id` column.
    pub id: i64,
}

/// One row of the orders.
#[derive(Clone, Copy, Debug)]
pub enum Row {
    /// Place an order with this id.
    Place(i64, Order),
    /// Put an order in the place of the one with this name. The new one keeps the id, and its name
    /// has the step of this row.
    Replace(Name, Order),
    /// Cancel the order with this name.
    Cancel(Name),
}

/// An order as a row asks for it.
#[derive(Clone, Copy, Debug)]
pub struct Order {
    /// Above 0 to buy, below 0 to sell.
    pub size: f64,
    /// The limit price, if it has one.
    pub limit: Option<f64>,
    /// The stop price, if it has one.
    pub stop: Option<f64>,
    /// How long it lives.
    pub lives: Lives,
    /// Whether it can only make a position smaller.
    pub closes: bool,
    /// The price of the stop for what it opens.
    pub stop_loss: Option<f64>,
    /// The price of the target for what it opens, or of the one beside it if it is a stop.
    pub take_profit: Option<f64>,
}

/// How long an order lives, as its row says.
#[derive(Clone, Copy, Debug)]
pub enum Lives {
    /// The row says nothing. The order lives one bar, the first that has the prices it needs, or as
    /// long as the stop or the target it replaces.
    Unsaid,
    /// To the bar of this step, and in it: the row's `until` is that bar's time, or that of the
    /// extra bar without prices, if the test sends one after it.
    Until(i64),
    /// Until it is cancelled.
    UntilCancelled,
}

/// What happens after a step's rows.
#[derive(Clone, Copy, Debug)]
pub enum Then {
    /// The market trades one bar.
    Bar(Bar),
    /// A bar comes that lacks every price, so nothing can trade in it.
    BarWithoutPrices,
    /// The broker is told of these fills.
    Fills(&'static [Fill]),
}

/// One bar of the market.
#[derive(Clone, Copy, Debug)]
pub struct Bar {
    /// The first price.
    pub open: f64,
    /// The highest price.
    pub high: f64,
    /// The lowest price.
    pub low: f64,
    /// The last price.
    pub close: f64,
}

/// A fill of a whole order or of a part of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fill {
    /// The order that fills.
    pub name: Name,
    /// With the order's sign.
    pub size: f64,
    /// The price it fills at.
    pub price: f64,
}

/// An order that can still fill.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resting {
    /// The order.
    pub name: Name,
    /// What is still open, with the order's sign.
    pub size: f64,
    /// Its limit price, if it has one.
    pub limit: Option<f64>,
    /// Its stop price, if it has one.
    pub stop: Option<f64>,
    /// For a stop or a target, the step that placed the order it came with.
    pub of: Option<i64>,
}

const MARKET: Market = Market {
    price_step: 0.5,
    size_step: 0.25,
};

/// The id of the `n`th stop of the order with `id`, counted from 1.
const fn stop_id(id: i64, n: i64) -> i64 {
    id + ((2 * n - 1) << 32)
}

/// The id of the `n`th target of the order with `id`, counted from 1.
const fn target_id(id: i64, n: i64) -> i64 {
    id + ((2 * n) << 32)
}

const fn name(step: i64, id: i64) -> Name {
    Name { step, id }
}

/// The first stop of the order placed in step 0 with id 0, and its first target.
const STOP: Name = name(0, stop_id(0, 1));
const TARGET: Name = name(0, target_id(0, 1));
/// The order placed in step 0 with id 0.
const ENTRY: Name = name(0, 0);

/// An order without a price, which lives one bar.
const fn market(size: f64) -> Order {
    Order {
        size,
        limit: None,
        stop: None,
        lives: Lives::Unsaid,
        closes: false,
        stop_loss: None,
        take_profit: None,
    }
}

const fn with_exits(order: Order, stop_loss: Option<f64>, take_profit: Option<f64>) -> Order {
    Order {
        stop_loss,
        take_profit,
        ..order
    }
}

const fn resting_limit(size: f64, limit: f64) -> Order {
    Order {
        limit: Some(limit),
        lives: Lives::UntilCancelled,
        ..market(size)
    }
}

/// A stop for the 2 of most cases, which several place in vain and others keep.
const STOP_AT_95: Order = closing_stop(-2.0, 95.0);
const STOP_AT_96: Order = closing_stop(-2.0, 96.0);

/// A sale at the market that only closes.
const fn closing_market(size: f64) -> Order {
    Order {
        closes: true,
        ..market(size)
    }
}

/// `order` with this lifetime.
const fn living(order: Order, lives: Lives) -> Order {
    Order { lives, ..order }
}

/// A sale that only closes and rests as a stop.
const fn closing_stop(size: f64, stop: f64) -> Order {
    Order {
        stop: Some(stop),
        lives: Lives::UntilCancelled,
        closes: true,
        ..market(size)
    }
}

/// A sale that only closes and rests as a limit order.
const fn closing_limit(size: f64, limit: f64) -> Order {
    Order {
        closes: true,
        ..resting_limit(size, limit)
    }
}

const fn bar(open: f64, high: f64, low: f64, close: f64) -> Then {
    Then::Bar(Bar {
        open,
        high,
        low,
        close,
    })
}

/// A bar that reaches no price of the cases.
const QUIET: Then = bar(100.0, 101.0, 99.0, 100.0);
/// A bar that falls to 94.
const FALLS: Then = bar(100.0, 101.0, 94.0, 96.0);
/// A bar that falls to 97, and so reaches a buy at 98.
const REACHES_98: Then = bar(100.0, 101.0, 97.0, 100.0);
/// A bar that rises to 106.
const RISES: Then = bar(100.0, 106.0, 99.0, 104.0);

const fn fill(name: Name, size: f64, price: f64) -> Fill {
    Fill { name, size, price }
}

const fn stop_rests(name: Name, size: f64, stop: f64, of: i64) -> Resting {
    Resting {
        name,
        size,
        limit: None,
        stop: Some(stop),
        of: Some(of),
    }
}

const fn target_rests(name: Name, size: f64, limit: f64, of: i64) -> Resting {
    Resting {
        name,
        size,
        limit: Some(limit),
        stop: None,
        of: Some(of),
    }
}

/// A limit order that took the place of a stop, and still belongs to the order of the step `of`.
const fn limit_rests(name: Name, size: f64, limit: f64, of: i64) -> Resting {
    target_rests(name, size, limit, of)
}

const fn plain_rests(name: Name, size: f64, limit: f64) -> Resting {
    Resting {
        name,
        size,
        limit: Some(limit),
        stop: None,
        of: None,
    }
}

/// A step in which nothing happens and nothing is there.
const NOTHING: Step = Step {
    rows: &[],
    by_hand: &[],
    then: QUIET,
    fills: &[],
    ended: &[],
    resting: &[],
    position: 0.0,
};

/// Step 0 of most cases: 2 are bought at 100 with a stop at 95 and a target at 105.
const BOUGHT: Step = Step {
    rows: &[Row::Place(
        0,
        with_exits(market(2.0), Some(95.0), Some(105.0)),
    )],
    fills: &[fill(ENTRY, 2.0, 100.0)],
    resting: &[
        stop_rests(STOP, -2.0, 95.0, 0),
        target_rests(TARGET, -2.0, 105.0, 0),
    ],
    position: 2.0,
    ..NOTHING
};
/// The same with only the stop.
const BOUGHT_WITH_STOP: Step = Step {
    rows: &[Row::Place(0, with_exits(market(2.0), Some(95.0), None))],
    resting: &[stop_rests(STOP, -2.0, 95.0, 0)],
    ..BOUGHT
};
/// The same with only the target.
const BOUGHT_WITH_TARGET: Step = Step {
    rows: &[Row::Place(0, with_exits(market(2.0), None, Some(105.0)))],
    resting: &[target_rests(TARGET, -2.0, 105.0, 0)],
    ..BOUGHT
};
/// A quiet bar while 2 are held and the first stop and target rest.
const HELD: Step = Step {
    rows: &[],
    fills: &[],
    ..BOUGHT
};
/// The stop fills whole at 95, and the target goes.
const STOPPED: Step = Step {
    then: FALLS,
    fills: &[fill(STOP, -2.0, 95.0)],
    ended: &[(TARGET, PARTNER_FILLED)],
    ..NOTHING
};
/// The target fills whole at 105, and the stop goes.
const SOLD_AT_TARGET: Step = Step {
    then: RISES,
    fills: &[fill(TARGET, -2.0, 105.0)],
    ended: &[(STOP, PARTNER_FILLED)],
    ..NOTHING
};

const fn case(name: &'static str, steps: &'static [Step]) -> Case {
    Case {
        name,
        scope: Scope::All,
        dated: Dated::BetweenBars,
        market: MARKET,
        steps,
    }
}

const fn case_for(scope: Scope, name: &'static str, steps: &'static [Step]) -> Case {
    Case {
        scope,
        ..case(name, steps)
    }
}

/// A case for every broker whose rows have the time of the last bar.
const fn case_at_close(name: &'static str, steps: &'static [Step]) -> Case {
    Case {
        dated: Dated::AtTheLastBar,
        ..case(name, steps)
    }
}

/// Every case, each with a name of its own.
pub fn cases() -> impl Iterator<Item = &'static Case> {
    CASES.iter().copied().flatten()
}

/// The cases, by what they are about.
const CASES: &[&[Case]] = &[
    HITS,
    GAPS,
    ENTRIES,
    CHANGES,
    OTHER_KINDS,
    LIFETIMES,
    AFTER_THEIR_TIME,
    PARTNERS,
    SIZES,
    CANCELS,
    CLOSES,
    AGES,
    TURNS,
    ROUNDING,
    BY_HAND,
    TWICE,
    NAMES,
    SHORTS,
    PARTS,
];

/// A stop and a target that the price reaches, each alone and both.
const HITS: &[Case] = &[
    case(
        "a stop fills when the price falls to it, and not when it rises",
        &[
            BOUGHT_WITH_STOP,
            Step {
                rows: &[],
                fills: &[],
                then: RISES,
                ..BOUGHT_WITH_STOP
            },
            Step {
                then: FALLS,
                fills: &[fill(STOP, -2.0, 95.0)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a target fills when the price rises to it, and not when it falls",
        &[
            BOUGHT_WITH_TARGET,
            Step {
                rows: &[],
                fills: &[],
                then: FALLS,
                ..BOUGHT_WITH_TARGET
            },
            Step {
                then: RISES,
                fills: &[fill(TARGET, -2.0, 105.0)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a stop that fills ends its target",
        &[
            BOUGHT,
            HELD,
            STOPPED,
            Step {
                then: RISES,
                ..NOTHING
            },
        ],
    ),
    case(
        "a target that fills ends its stop",
        &[
            BOUGHT,
            HELD,
            SOLD_AT_TARGET,
            Step {
                then: FALLS,
                ..NOTHING
            },
        ],
    ),
    case_for(
        Scope::WholeBars,
        "a bar that reaches both fills the stop",
        &[
            BOUGHT,
            Step {
                then: bar(100.0, 106.0, 94.0, 104.0),
                ..STOPPED
            },
        ],
    ),
    case(
        "a stop fills at its very price, and not a step before",
        &[
            BOUGHT,
            Step {
                then: bar(100.0, 104.5, 95.5, 100.0),
                ..HELD
            },
            Step {
                then: bar(100.0, 101.0, 95.0, 100.0),
                ..STOPPED
            },
        ],
    ),
    case(
        "a target fills at its very price, and not a step before",
        &[
            BOUGHT,
            Step {
                then: bar(100.0, 104.5, 95.5, 100.0),
                ..HELD
            },
            Step {
                then: bar(100.0, 105.0, 99.0, 100.0),
                ..SOLD_AT_TARGET
            },
        ],
    ),
    case_for(
        Scope::WholeBars,
        "a stop with a limit that is reached and can't fill keeps the target from filling",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(STOP, STOP_WITH_LIMIT)],
                ended: &[(STOP, REPLACED)],
                resting: WITH_LIMITED_STOP,
                ..HELD
            },
            Step {
                then: bar(100.0, 106.0, 94.0, 104.0),
                resting: WITH_LIMITED_STOP,
                ..HELD
            },
            // From here the stop is a limit order, and the target counts again.
            Step {
                then: bar(97.0, 106.0, 96.5, 104.0),
                fills: &[fill(MOVED_STOP, -2.0, 97.0)],
                ended: &[(TARGET, PARTNER_FILLED)],
                ..NOTHING
            },
        ],
    ),
];

/// A stop at 95 that sells for no less than 96, and what rests once it took the first one's place.
const STOP_WITH_LIMIT: Order = Order {
    limit: Some(96.0),
    ..STOP_AT_95
};
const WITH_LIMITED_STOP: &[Resting] = &[
    target_rests(TARGET, -2.0, 105.0, 0),
    Resting {
        limit: Some(96.0),
        ..stop_rests(MOVED_STOP, -2.0, 95.0, 0)
    },
];

/// Bars that open past a price.
const GAPS: &[Case] = &[
    case_for(
        Scope::WholeBars,
        "a bar that opens past the stop fills it at the open",
        &[
            BOUGHT,
            Step {
                then: bar(90.0, 91.0, 89.0, 90.0),
                fills: &[fill(STOP, -2.0, 90.0)],
                ..STOPPED
            },
        ],
    ),
    case_for(
        Scope::WholeBars,
        "a bar that opens past the target fills it at the open",
        &[
            BOUGHT,
            Step {
                then: bar(110.0, 111.0, 109.0, 110.0),
                fills: &[fill(TARGET, -2.0, 110.0)],
                ..SOLD_AT_TARGET
            },
        ],
    ),
    case_for(
        Scope::WholeBars,
        "a bar that opens past the target and falls to the stop fills the stop",
        &[
            BOUGHT,
            Step {
                then: bar(110.0, 111.0, 94.0, 96.0),
                ..STOPPED
            },
        ],
    ),
];

/// Orders that fill later than they were placed.
const ENTRIES: &[Case] = &[
    case(
        "an entry that rests has its stop and target once it fills",
        &[
            Step {
                rows: &[Row::Place(
                    0,
                    with_exits(resting_limit(2.0, 98.0), Some(95.0), Some(105.0)),
                )],
                resting: &[plain_rests(ENTRY, 2.0, 98.0)],
                ..NOTHING
            },
            Step {
                rows: &[],
                then: bar(100.0, 101.0, 97.0, 99.0),
                fills: &[fill(ENTRY, 2.0, 98.0)],
                ..BOUGHT
            },
            SOLD_AT_TARGET,
        ],
    ),
    case_for(
        Scope::WholeBars,
        "the bar that fills an entry fills neither of its exits",
        &[
            Step {
                then: bar(100.0, 106.0, 94.0, 100.0),
                ..BOUGHT
            },
            HELD,
            STOPPED,
        ],
    ),
    case_for(
        Scope::WholeBars,
        "a price past the stop when the next bar opens fills it at the open",
        &[
            Step {
                then: bar(100.0, 101.0, 90.0, 91.0),
                ..BOUGHT
            },
            Step {
                then: bar(91.0, 92.0, 90.0, 91.0),
                fills: &[fill(STOP, -2.0, 91.0)],
                ..STOPPED
            },
        ],
    ),
];

/// The stop as the user moved it in step 1, and the target likewise.
const MOVED_STOP: Name = name(1, stop_id(0, 1));
const MOVED_TARGET: Name = name(1, target_id(0, 1));

/// `order`, from a row that doesn't say that it only closes.
const fn unsaid_to_close(order: Order) -> Order {
    Order {
        closes: false,
        ..order
    }
}

/// Rows that move a stop or a target, or add one.
const CHANGES: &[Case] = &[
    case(
        "a stop that is moved keeps its target",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(STOP, closing_stop(-2.0, 97.0))],
                ended: &[(STOP, REPLACED)],
                resting: &[
                    target_rests(TARGET, -2.0, 105.0, 0),
                    stop_rests(MOVED_STOP, -2.0, 97.0, 0),
                ],
                ..HELD
            },
            Step {
                then: FALLS,
                fills: &[fill(MOVED_STOP, -2.0, 97.0)],
                ended: &[(TARGET, PARTNER_FILLED)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a target that is moved keeps its stop",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(TARGET, closing_limit(-2.0, 103.0))],
                ended: &[(TARGET, REPLACED)],
                resting: &[
                    stop_rests(STOP, -2.0, 95.0, 0),
                    target_rests(MOVED_TARGET, -2.0, 103.0, 0),
                ],
                ..HELD
            },
            Step {
                then: FALLS,
                fills: &[fill(STOP, -2.0, 95.0)],
                ended: &[(MOVED_TARGET, PARTNER_FILLED)],
                ..NOTHING
            },
        ],
    ),
    case(
        "one row moves the stop and the target",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(
                    STOP,
                    with_exits(closing_stop(-2.0, 97.0), None, Some(103.0)),
                )],
                ended: &[(STOP, REPLACED)],
                resting: &[
                    target_rests(TARGET, -2.0, 103.0, 0),
                    stop_rests(MOVED_STOP, -2.0, 97.0, 0),
                ],
                ..HELD
            },
            Step {
                then: RISES,
                fills: &[fill(TARGET, -2.0, 103.0)],
                ended: &[(MOVED_STOP, PARTNER_FILLED)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a stop gets its target later",
        &[
            BOUGHT_WITH_STOP,
            Step {
                rows: &[Row::Replace(
                    STOP,
                    with_exits(STOP_AT_95, None, Some(105.0)),
                )],
                ended: &[(STOP, REPLACED)],
                resting: &[
                    target_rests(TARGET, -2.0, 105.0, 0),
                    stop_rests(MOVED_STOP, -2.0, 95.0, 0),
                ],
                ..HELD
            },
            Step {
                then: RISES,
                fills: &[fill(TARGET, -2.0, 105.0)],
                ended: &[(MOVED_STOP, PARTNER_FILLED)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a target gets its stop later",
        &[
            BOUGHT_WITH_TARGET,
            Step {
                rows: &[Row::Replace(
                    TARGET,
                    with_exits(STOP_AT_95, None, Some(105.0)),
                )],
                ended: &[(TARGET, REPLACED)],
                // The stop has the id of the target it replaced: its columns say what it is.
                resting: &[
                    target_rests(name(0, target_id(0, 2)), -2.0, 105.0, 0),
                    stop_rests(MOVED_TARGET, -2.0, 95.0, 0),
                ],
                ..HELD
            },
            Step {
                then: FALLS,
                fills: &[fill(MOVED_TARGET, -2.0, 95.0)],
                ended: &[(name(0, target_id(0, 2)), PARTNER_FILLED)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a target the market has already reached is refused, and nothing changes",
        &[
            BOUGHT,
            Step {
                then: bar(100.0, 104.0, 99.0, 104.0),
                ..HELD
            },
            Step {
                rows: &[Row::Replace(
                    STOP,
                    with_exits(closing_stop(-2.0, 97.0), None, Some(104.0)),
                )],
                ended: &[(name(2, stop_id(0, 1)), INVALID)],
                ..HELD
            },
            STOPPED,
        ],
    ),
    case(
        "a target can't become a second stop",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(TARGET, closing_stop(-2.0, 97.0))],
                ended: &[(MOVED_TARGET, INVALID)],
                ..HELD
            },
            STOPPED,
        ],
    ),
    case(
        "a stop placed by itself has a target of its own",
        &[
            Step {
                rows: &[Row::Place(0, market(2.0))],
                resting: &[],
                ..BOUGHT
            },
            Step {
                rows: &[Row::Place(5, with_exits(STOP_AT_95, None, Some(105.0)))],
                resting: &[
                    stop_rests(name(1, 5), -2.0, 95.0, 1),
                    target_rests(name(1, target_id(5, 1)), -2.0, 105.0, 1),
                ],
                ..HELD
            },
            Step {
                then: FALLS,
                fills: &[fill(name(1, 5), -2.0, 95.0)],
                ended: &[(name(1, target_id(5, 1)), PARTNER_FILLED)],
                ..NOTHING
            },
        ],
    ),
];

/// Rows that put an order of another kind in the place of a stop or a target.
const OTHER_KINDS: &[Case] = &[
    case(
        "a row that moves a stop and forgets `closes` makes a stop",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(
                    STOP,
                    unsaid_to_close(closing_stop(-2.0, 97.0)),
                )],
                ended: &[(STOP, REPLACED)],
                resting: &[
                    target_rests(TARGET, -2.0, 105.0, 0),
                    stop_rests(MOVED_STOP, -2.0, 97.0, 0),
                ],
                ..HELD
            },
            Step {
                then: RISES,
                fills: &[fill(TARGET, -2.0, 105.0)],
                ended: &[(MOVED_STOP, PARTNER_FILLED)],
                ..NOTHING
            },
            // Nothing is left that could sell what nobody holds.
            Step {
                then: FALLS,
                ..NOTHING
            },
        ],
    ),
    case(
        "a limit order in the place of a stop shares with the target",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(STOP, closing_limit(-2.0, 103.0))],
                ended: &[(STOP, REPLACED)],
                resting: &[
                    target_rests(TARGET, -2.0, 105.0, 0),
                    limit_rests(MOVED_STOP, -2.0, 103.0, 0),
                ],
                ..HELD
            },
            Step {
                then: bar(100.0, 104.0, 99.0, 104.0),
                fills: &[fill(MOVED_STOP, -2.0, 103.0)],
                ended: &[(TARGET, PARTNER_FILLED)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a limit order in the place of a stop only closes, and can't have a target",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(
                    STOP,
                    with_exits(
                        unsaid_to_close(closing_limit(-2.0, 103.0)),
                        None,
                        Some(110.0),
                    ),
                )],
                ended: &[(MOVED_STOP, INVALID)],
                ..HELD
            },
            STOPPED,
        ],
    ),
    case(
        "a stop that was a limit order for a while is still its order's stop",
        &[
            BOUGHT_WITH_STOP,
            Step {
                rows: &[Row::Replace(STOP, closing_limit(-2.0, 103.0))],
                ended: &[(STOP, REPLACED)],
                resting: &[limit_rests(MOVED_STOP, -2.0, 103.0, 0)],
                ..HELD
            },
            Step {
                rows: &[Row::Replace(MOVED_STOP, STOP_AT_96)],
                ended: &[(MOVED_STOP, REPLACED)],
                resting: &[stop_rests(name(2, stop_id(0, 1)), -2.0, 96.0, 0)],
                ..HELD
            },
        ],
    ),
    case(
        "a sale at the market in the place of a target sells before the stop can",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(TARGET, closing_market(-2.0))],
                then: bar(99.0, 101.0, 94.0, 96.0),
                fills: &[fill(MOVED_TARGET, -2.0, 99.0)],
                ended: &[(TARGET, REPLACED), (STOP, PARTNER_FILLED)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a sale at the market in the place of a stop sells before the target can",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(STOP, closing_market(-2.0))],
                then: bar(101.0, 106.0, 99.0, 104.0),
                fills: &[fill(MOVED_STOP, -2.0, 101.0)],
                ended: &[(STOP, REPLACED), (TARGET, PARTNER_FILLED)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a limit order in the place of a stop is no target, even if the stop once was one",
        &[
            BOUGHT_WITH_TARGET,
            Step {
                rows: &[Row::Replace(TARGET, STOP_AT_95)],
                ended: &[(TARGET, REPLACED)],
                resting: &[stop_rests(MOVED_TARGET, -2.0, 95.0, 0)],
                ..HELD
            },
            Step {
                rows: &[Row::Replace(MOVED_TARGET, closing_limit(-2.0, 103.0))],
                ended: &[(MOVED_TARGET, REPLACED)],
                resting: &[limit_rests(name(2, target_id(0, 1)), -2.0, 103.0, 0)],
                ..HELD
            },
            // Without a lifetime, only what replaces a stop or a target keeps the old one's.
            Step {
                rows: &[Row::Replace(
                    name(2, target_id(0, 1)),
                    living(closing_limit(-2.0, 104.0), Lives::Unsaid),
                )],
                ended: &[
                    (name(2, target_id(0, 1)), REPLACED),
                    (name(3, target_id(0, 1)), EXPIRED),
                ],
                resting: &[],
                ..HELD
            },
        ],
    ),
];

/// Rows that say how long an order lives, or don't.
const LIFETIMES: &[Case] = &[
    case(
        "a stop moved without a lifetime lives as long as the old one",
        &[
            BOUGHT_WITH_STOP,
            Step {
                rows: &[Row::Replace(
                    STOP,
                    living(closing_stop(-2.0, 97.0), Lives::Unsaid),
                )],
                ended: &[(STOP, REPLACED)],
                resting: &[stop_rests(MOVED_STOP, -2.0, 97.0, 0)],
                ..HELD
            },
            Step {
                resting: &[stop_rests(MOVED_STOP, -2.0, 97.0, 0)],
                ..HELD
            },
            Step {
                resting: &[stop_rests(MOVED_STOP, -2.0, 97.0, 0)],
                ..HELD
            },
            Step {
                then: FALLS,
                fills: &[fill(MOVED_STOP, -2.0, 97.0)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a target moved without a lifetime lives as long as the old one",
        &[
            BOUGHT_WITH_TARGET,
            Step {
                rows: &[Row::Replace(
                    TARGET,
                    living(closing_limit(-2.0, 103.0), Lives::Unsaid),
                )],
                ended: &[(TARGET, REPLACED)],
                resting: &[target_rests(MOVED_TARGET, -2.0, 103.0, 0)],
                ..HELD
            },
            Step {
                then: RISES,
                fills: &[fill(MOVED_TARGET, -2.0, 103.0)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a target that becomes a stop without a lifetime lives as long as the target",
        &[
            BOUGHT_WITH_TARGET,
            Step {
                rows: &[Row::Replace(TARGET, living(STOP_AT_95, Lives::Unsaid))],
                ended: &[(TARGET, REPLACED)],
                resting: &[stop_rests(MOVED_TARGET, -2.0, 95.0, 0)],
                ..HELD
            },
            Step {
                then: FALLS,
                fills: &[fill(MOVED_TARGET, -2.0, 95.0)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a stop moved with a lifetime ends with it, and the target stays",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(
                    STOP,
                    living(closing_stop(-2.0, 97.0), Lives::Until(1)),
                )],
                ended: &[(STOP, REPLACED)],
                resting: &[
                    target_rests(TARGET, -2.0, 105.0, 0),
                    stop_rests(MOVED_STOP, -2.0, 97.0, 0),
                ],
                ..HELD
            },
            Step {
                then: FALLS,
                ended: &[(MOVED_STOP, EXPIRED)],
                resting: &[target_rests(TARGET, -2.0, 105.0, 0)],
                ..HELD
            },
        ],
    ),
    case(
        "a target can become a stop once the time of the old stop is over",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(
                    STOP,
                    living(closing_stop(-2.0, 97.0), Lives::Until(1)),
                )],
                ended: &[(STOP, REPLACED)],
                resting: &[
                    target_rests(TARGET, -2.0, 105.0, 0),
                    stop_rests(MOVED_STOP, -2.0, 97.0, 0),
                ],
                ..HELD
            },
            Step {
                rows: &[Row::Replace(TARGET, STOP_AT_96)],
                ended: &[(TARGET, REPLACED), (MOVED_STOP, EXPIRED)],
                resting: &[stop_rests(name(2, target_id(0, 1)), -2.0, 96.0, 0)],
                ..HELD
            },
        ],
    ),
    case(
        "a moved stop makes a new target once the time of the old one is over",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(
                    TARGET,
                    living(closing_limit(-2.0, 106.0), Lives::Until(1)),
                )],
                ended: &[(TARGET, REPLACED)],
                resting: &[
                    stop_rests(STOP, -2.0, 95.0, 0),
                    target_rests(MOVED_TARGET, -2.0, 106.0, 0),
                ],
                ..HELD
            },
            Step {
                rows: &[Row::Replace(
                    STOP,
                    with_exits(STOP_AT_96, None, Some(105.0)),
                )],
                ended: &[(STOP, REPLACED), (MOVED_TARGET, EXPIRED)],
                resting: &[
                    target_rests(name(0, target_id(0, 2)), -2.0, 105.0, 0),
                    stop_rests(name(2, stop_id(0, 1)), -2.0, 96.0, 0),
                ],
                ..HELD
            },
        ],
    ),
    case(
        "an entry moved without a lifetime lives one bar",
        &[
            Step {
                rows: &[Row::Place(0, resting_limit(2.0, 98.0))],
                resting: &[plain_rests(ENTRY, 2.0, 98.0)],
                ..NOTHING
            },
            Step {
                rows: &[Row::Replace(
                    ENTRY,
                    living(resting_limit(2.0, 97.0), Lives::Unsaid),
                )],
                ended: &[(ENTRY, REPLACED), (name(1, 0), EXPIRED)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a stop moved with a lifetime that is over is refused, and the old one stays",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(
                    STOP,
                    living(closing_stop(-2.0, 97.0), Lives::Until(0)),
                )],
                ended: &[(MOVED_STOP, LATE)],
                ..HELD
            },
            HELD,
            STOPPED,
        ],
    ),
    case(
        "an entry moved with a lifetime that is over is refused, and the old one stays",
        &[
            Step {
                rows: &[Row::Place(0, resting_limit(2.0, 98.0))],
                resting: &[plain_rests(ENTRY, 2.0, 98.0)],
                ..NOTHING
            },
            Step {
                rows: &[Row::Replace(
                    ENTRY,
                    living(resting_limit(2.0, 97.0), Lives::Until(0)),
                )],
                ended: &[(name(1, 0), LATE)],
                resting: &[plain_rests(ENTRY, 2.0, 98.0)],
                ..NOTHING
            },
            Step {
                then: bar(100.0, 101.0, 97.0, 99.0),
                fills: &[fill(ENTRY, 2.0, 98.0)],
                position: 2.0,
                ..NOTHING
            },
        ],
    ),
    case(
        "an order whose time is over can't be replaced",
        &[
            Step {
                rows: &[Row::Place(
                    0,
                    living(resting_limit(2.0, 98.0), Lives::Until(0)),
                )],
                resting: &[plain_rests(ENTRY, 2.0, 98.0)],
                ..NOTHING
            },
            Step {
                rows: &[Row::Replace(ENTRY, resting_limit(2.0, 97.0))],
                ended: &[(name(1, 0), GONE), (ENTRY, EXPIRED)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a target whose time is over can't come back beside the next one",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(
                    TARGET,
                    living(closing_limit(-2.0, 106.0), Lives::Until(1)),
                )],
                ended: &[(TARGET, REPLACED)],
                resting: &[
                    stop_rests(STOP, -2.0, 95.0, 0),
                    target_rests(MOVED_TARGET, -2.0, 106.0, 0),
                ],
                ..HELD
            },
            Step {
                rows: &[
                    Row::Replace(STOP, with_exits(STOP_AT_96, None, Some(105.0))),
                    Row::Replace(MOVED_TARGET, closing_limit(-2.0, 104.0)),
                ],
                ended: &[
                    (STOP, REPLACED),
                    (name(2, target_id(0, 1)), GONE),
                    (MOVED_TARGET, EXPIRED),
                ],
                resting: &[
                    target_rests(name(0, target_id(0, 2)), -2.0, 105.0, 0),
                    stop_rests(name(2, stop_id(0, 1)), -2.0, 96.0, 0),
                ],
                ..HELD
            },
        ],
    ),
    case(
        "a target made beside a stop lives as long as the stop",
        &[
            BOUGHT_WITH_STOP,
            Step {
                rows: &[Row::Replace(
                    STOP,
                    with_exits(
                        living(closing_stop(-2.0, 97.0), Lives::Until(1)),
                        None,
                        Some(105.0),
                    ),
                )],
                ended: &[(STOP, REPLACED)],
                resting: &[
                    target_rests(TARGET, -2.0, 105.0, 0),
                    stop_rests(MOVED_STOP, -2.0, 97.0, 0),
                ],
                ..HELD
            },
            Step {
                ended: &[(MOVED_STOP, EXPIRED), (TARGET, EXPIRED)],
                resting: &[],
                ..HELD
            },
        ],
    ),
    case(
        "a stop for one bar can't have a target, and a purchase cuts no other stop",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Place(
                    0,
                    with_exits(
                        living(closing_stop(-2.0, 97.0), Lives::Unsaid),
                        None,
                        Some(110.0),
                    ),
                )],
                ended: &[(name(1, 0), INVALID)],
                ..HELD
            },
            Step {
                rows: &[Row::Place(0, with_exits(market(1.0), Some(90.0), None))],
                fills: &[fill(name(2, 0), 1.0, 100.0)],
                resting: &[
                    stop_rests(STOP, -2.0, 95.0, 0),
                    target_rests(TARGET, -2.0, 105.0, 0),
                    stop_rests(name(2, stop_id(0, 1)), -1.0, 90.0, 2),
                ],
                position: 3.0,
                ..NOTHING
            },
        ],
    ),
];

/// A stop and a target of different size.
const SIZES: &[Case] = &[
    case(
        "a target smaller than its stop leaves the stop for the rest",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(TARGET, closing_limit(-0.5, 105.0))],
                ended: &[(TARGET, REPLACED)],
                resting: &[
                    stop_rests(STOP, -2.0, 95.0, 0),
                    target_rests(MOVED_TARGET, -0.5, 105.0, 0),
                ],
                ..HELD
            },
            Step {
                then: RISES,
                fills: &[fill(MOVED_TARGET, -0.5, 105.0)],
                resting: &[stop_rests(STOP, -1.5, 95.0, 0)],
                position: 1.5,
                ..NOTHING
            },
            Step {
                then: FALLS,
                fills: &[fill(STOP, -1.5, 95.0)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a stop smaller than its target leaves the target for the rest",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(STOP, closing_stop(-0.5, 95.0))],
                ended: &[(STOP, REPLACED)],
                resting: &[
                    target_rests(TARGET, -2.0, 105.0, 0),
                    stop_rests(MOVED_STOP, -0.5, 95.0, 0),
                ],
                ..HELD
            },
            Step {
                then: FALLS,
                fills: &[fill(MOVED_STOP, -0.5, 95.0)],
                resting: &[target_rests(TARGET, -1.5, 105.0, 0)],
                position: 1.5,
                ..NOTHING
            },
            Step {
                then: RISES,
                fills: &[fill(TARGET, -1.5, 105.0)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a target larger than what is left of its stop ends it",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(STOP, closing_stop(-0.5, 95.0))],
                ended: &[(STOP, REPLACED)],
                resting: &[
                    target_rests(TARGET, -2.0, 105.0, 0),
                    stop_rests(MOVED_STOP, -0.5, 95.0, 0),
                ],
                ..HELD
            },
            Step {
                then: RISES,
                fills: &[fill(TARGET, -2.0, 105.0)],
                ended: &[(MOVED_STOP, PARTNER_FILLED)],
                ..NOTHING
            },
        ],
    ),
    case(
        "an exit can't be made larger than what is held",
        &[
            BOUGHT_WITH_STOP,
            Step {
                rows: &[Row::Replace(STOP, closing_stop(-5.0, 96.0))],
                ended: &[(STOP, REPLACED)],
                resting: &[stop_rests(MOVED_STOP, -2.0, 96.0, 0)],
                ..HELD
            },
        ],
    ),
    case_for(
        Scope::WholeBars,
        "a bar that reaches a small stop and a larger target sells the rest at the target",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(STOP, closing_stop(-0.5, 95.0))],
                ended: &[(STOP, REPLACED)],
                resting: &[
                    target_rests(TARGET, -2.0, 105.0, 0),
                    stop_rests(MOVED_STOP, -0.5, 95.0, 0),
                ],
                ..HELD
            },
            Step {
                then: bar(100.0, 106.0, 94.0, 104.0),
                fills: &[fill(MOVED_STOP, -0.5, 95.0), fill(TARGET, -1.5, 105.0)],
                ..NOTHING
            },
        ],
    ),
];

/// Orders the user cancels.
const CANCELS: &[Case] = &[
    case(
        "a cancelled stop leaves the target",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Cancel(STOP)],
                ended: &[(STOP, CANCELLED)],
                resting: &[target_rests(TARGET, -2.0, 105.0, 0)],
                then: FALLS,
                ..HELD
            },
            Step {
                then: RISES,
                fills: &[fill(TARGET, -2.0, 105.0)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a cancelled target leaves the stop",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Cancel(TARGET)],
                ended: &[(TARGET, CANCELLED)],
                resting: &[stop_rests(STOP, -2.0, 95.0, 0)],
                then: RISES,
                ..HELD
            },
            Step {
                then: FALLS,
                fills: &[fill(STOP, -2.0, 95.0)],
                ..NOTHING
            },
        ],
    ),
    case(
        "an entry cancelled before it fills has no exits",
        &[
            Step {
                rows: &[Row::Place(
                    0,
                    with_exits(resting_limit(2.0, 98.0), Some(95.0), Some(105.0)),
                )],
                resting: &[plain_rests(ENTRY, 2.0, 98.0)],
                ..NOTHING
            },
            Step {
                rows: &[Row::Cancel(ENTRY)],
                ended: &[(ENTRY, CANCELLED)],
                then: FALLS,
                ..NOTHING
            },
            Step {
                then: RISES,
                ..NOTHING
            },
        ],
    ),
    case(
        "an entry cancelled after it filled keeps its exits",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Cancel(ENTRY)],
                ..HELD
            },
            STOPPED,
        ],
    ),
];

/// The strategy buys 5 and the user buys 5 by hand.
const EACH_BOUGHT: Step = Step {
    rows: &[Row::Place(1, market(5.0))],
    by_hand: &[Row::Place(2, market(5.0))],
    fills: &[fill(name(0, 1), 5.0, 100.0), fill(name(0, 2), 5.0, 100.0)],
    position: 10.0,
    ..NOTHING
};

/// Two of the strategy's sales in one bar, each for all that is held.
const TWO_SALES: &[Row] = &[
    Row::Place(1, closing_market(-2.0)),
    Row::Place(2, closing_market(-2.0)),
];

/// Positions closed by something else than their exits.
const CLOSES: &[Case] = &[
    case(
        "a sale that comes with one that sells everything is refused",
        &[
            BOUGHT_PLAIN,
            Step {
                rows: TWO_SALES,
                fills: &[fill(name(1, 1), -2.0, 100.0)],
                ended: &[(name(1, 2), NOTHING_FREE)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a stop placed after a sale of everything is refused",
        &[
            BOUGHT_PLAIN,
            Step {
                rows: &[
                    Row::Place(2, closing_market(-2.0)),
                    Row::Place(1, STOP_AT_95),
                ],
                fills: &[fill(name(1, 2), -2.0, 100.0)],
                ended: &[(name(1, 1), NOTHING_FREE)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a stop for one bar placed after a sale of everything is refused",
        &[
            BOUGHT_PLAIN,
            Step {
                rows: &[
                    Row::Place(2, closing_market(-2.0)),
                    Row::Place(1, ONE_BAR_AT_95),
                ],
                fills: &[fill(name(1, 2), -2.0, 100.0)],
                ended: &[(name(1, 1), NOTHING_FREE)],
                ..NOTHING
            },
        ],
    ),
    // A broker that answers each row in turn has said that the stop rests, so there it ends as
    // `flat`. The backtest says nothing of an order before it trades a bar.
    case_for(
        Scope::WholeBars,
        "a stop placed before a sale of everything in the same bar is refused",
        &[
            BOUGHT_PLAIN,
            Step {
                rows: &[
                    Row::Place(1, STOP_AT_95),
                    Row::Place(2, closing_market(-2.0)),
                ],
                fills: &[fill(name(1, 2), -2.0, 100.0)],
                ended: &[(name(1, 1), NOTHING_FREE)],
                ..NOTHING
            },
        ],
    ),
    case_for(
        Scope::WholeBars,
        "a stop for one bar placed before a sale of everything in that bar is refused",
        &[
            BOUGHT_PLAIN,
            Step {
                rows: &[
                    Row::Place(1, ONE_BAR_AT_95),
                    Row::Place(2, closing_market(-2.0)),
                ],
                fills: &[fill(name(1, 2), -2.0, 100.0)],
                ended: &[(name(1, 1), NOTHING_FREE)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a stop whose time is over ends as expired when everything is sold",
        &[
            BOUGHT_PLAIN,
            Step {
                rows: &[Row::Place(1, living(STOP_AT_95, Lives::Until(1)))],
                resting: &[stop_rests(name(1, 1), -2.0, 95.0, 1)],
                ..HELD
            },
            Step {
                rows: &[Row::Place(2, closing_market(-2.0))],
                fills: &[fill(name(2, 2), -2.0, 100.0)],
                ended: &[(name(1, 1), EXPIRED)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a target whose time is over ends as expired when its stop fills",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(
                    TARGET,
                    living(closing_limit(-2.0, 105.0), Lives::Until(1)),
                )],
                ended: &[(TARGET, REPLACED)],
                resting: &[
                    stop_rests(STOP, -2.0, 95.0, 0),
                    target_rests(MOVED_TARGET, -2.0, 105.0, 0),
                ],
                ..HELD
            },
            Step {
                then: FALLS,
                fills: &[fill(STOP, -2.0, 95.0)],
                ended: &[(MOVED_TARGET, EXPIRED)],
                ..NOTHING
            },
        ],
    ),
    case(
        "an order that comes after its own time ends as expired",
        &[
            BOUGHT_PLAIN,
            Step {
                rows: &[Row::Place(
                    1,
                    living(resting_limit(1.0, 90.0), Lives::Until(0)),
                )],
                ended: &[(name(1, 1), EXPIRED)],
                position: 2.0,
                ..NOTHING
            },
        ],
    ),
    case(
        "a close at the market ends both",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Place(0, closing_market(-2.0))],
                fills: &[fill(name(1, 0), -2.0, 100.0)],
                ended: &[(STOP, FLAT), (TARGET, FLAT)],
                then: FALLS,
                ..NOTHING
            },
        ],
    ),
    case(
        "a close at the market goes before a target the bar reaches",
        &[
            BOUGHT_WITH_TARGET,
            Step {
                rows: &[Row::Place(0, closing_market(-2.0))],
                fills: &[fill(name(1, 0), -2.0, 100.0)],
                ended: &[(TARGET, FLAT)],
                then: RISES,
                ..NOTHING
            },
        ],
    ),
    case(
        "a close of a part takes from what has no stop first",
        &[
            BOUGHT_WITH_TARGET,
            Step {
                rows: &[Row::Place(
                    0,
                    with_exits(market(2.0), Some(95.0), Some(110.0)),
                )],
                fills: &[fill(name(1, 0), 2.0, 100.0)],
                resting: &[
                    target_rests(TARGET, -2.0, 105.0, 0),
                    stop_rests(name(1, stop_id(0, 1)), -2.0, 95.0, 1),
                    target_rests(name(1, target_id(0, 1)), -2.0, 110.0, 1),
                ],
                position: 4.0,
                ..NOTHING
            },
            Step {
                rows: &[Row::Place(0, closing_market(-3.0))],
                fills: &[fill(name(2, 0), -3.0, 100.0)],
                ended: &[(TARGET, NOTHING_FREE)],
                resting: &[
                    stop_rests(name(1, stop_id(0, 1)), -1.0, 95.0, 1),
                    target_rests(name(1, target_id(0, 1)), -1.0, 110.0, 1),
                ],
                position: 1.0,
                ..NOTHING
            },
        ],
    ),
    case(
        "a close of a part ends a target that the same bar reaches",
        &[
            Step {
                rows: &[
                    Row::Place(0, with_exits(market(1.0), None, Some(105.0))),
                    Row::Place(1, with_exits(market(4.0), Some(90.0), Some(105.0))),
                ],
                fills: &[fill(ENTRY, 1.0, 100.0), fill(name(0, 1), 4.0, 100.0)],
                resting: &[
                    stop_rests(name(0, stop_id(1, 1)), -4.0, 90.0, 0),
                    target_rests(TARGET, -1.0, 105.0, 0),
                    target_rests(name(0, target_id(1, 1)), -4.0, 105.0, 0),
                ],
                position: 5.0,
                ..NOTHING
            },
            // The target has no stop beside it, so it is cut first and is gone before the high. The
            // other one has the same price and fills, so the bar did get there.
            Step {
                rows: &[Row::Place(0, closing_market(-3.0))],
                then: RISES,
                fills: &[
                    fill(name(1, 0), -3.0, 100.0),
                    fill(name(0, target_id(1, 1)), -2.0, 105.0),
                ],
                ended: &[
                    (TARGET, NOTHING_FREE),
                    (name(0, stop_id(1, 1)), PARTNER_FILLED),
                ],
                ..NOTHING
            },
        ],
    ),
    case(
        "a close of a part leaves both for the rest",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Place(0, closing_market(-0.5))],
                fills: &[fill(name(1, 0), -0.5, 100.0)],
                resting: &[
                    stop_rests(STOP, -1.5, 95.0, 0),
                    target_rests(TARGET, -1.5, 105.0, 0),
                ],
                position: 1.5,
                ..NOTHING
            },
            Step {
                fills: &[fill(STOP, -1.5, 95.0)],
                ..STOPPED
            },
        ],
    ),
    case(
        "an order that took the place of another is as old as that one",
        &[
            Step {
                rows: &[Row::Place(0, market(2.0))],
                resting: &[],
                ..BOUGHT
            },
            Step {
                rows: &[
                    Row::Place(1, closing_limit(-1.0, 105.0)),
                    Row::Place(2, closing_limit(-1.0, 106.0)),
                ],
                resting: &[
                    plain_rests(name(1, 1), -1.0, 105.0),
                    plain_rests(name(1, 2), -1.0, 106.0),
                ],
                ..HELD
            },
            Step {
                rows: &[Row::Replace(name(1, 1), closing_limit(-1.0, 107.0))],
                ended: &[(name(1, 1), REPLACED)],
                resting: &[
                    plain_rests(name(1, 2), -1.0, 106.0),
                    plain_rests(name(2, 1), -1.0, 107.0),
                ],
                ..HELD
            },
            Step {
                rows: &[Row::Place(3, closing_market(-1.0))],
                fills: &[fill(name(3, 3), -1.0, 100.0)],
                ended: &[(name(1, 2), NOTHING_FREE)],
                resting: &[plain_rests(name(2, 1), -1.0, 107.0)],
                position: 1.0,
                ..NOTHING
            },
        ],
    ),
    case(
        "a sale of a part cuts a limit order and leaves the stop that came before it",
        &[
            Step {
                rows: &[Row::Place(0, market(2.0))],
                resting: &[],
                ..BOUGHT
            },
            Step {
                rows: &[
                    Row::Place(1, closing_stop(-0.5, 95.0)),
                    Row::Place(2, closing_limit(-1.5, 105.0)),
                ],
                resting: &[
                    stop_rests(name(1, 1), -0.5, 95.0, 1),
                    plain_rests(name(1, 2), -1.5, 105.0),
                ],
                ..HELD
            },
            Step {
                rows: &[Row::Place(0, closing_market(-1.0))],
                fills: &[fill(name(2, 0), -1.0, 100.0)],
                resting: &[
                    stop_rests(name(1, 1), -0.5, 95.0, 1),
                    plain_rests(name(1, 2), -0.5, 105.0),
                ],
                position: 1.0,
                ..NOTHING
            },
            Step {
                then: FALLS,
                fills: &[fill(name(1, 1), -0.5, 95.0)],
                resting: &[plain_rests(name(1, 2), -0.5, 105.0)],
                position: 0.5,
                ..NOTHING
            },
        ],
    ),
    case(
        "a sale of a part cuts a limit order and leaves the stop that came after it",
        &[
            Step {
                rows: &[Row::Place(0, market(2.0))],
                resting: &[],
                ..BOUGHT
            },
            Step {
                rows: &[
                    Row::Place(1, closing_limit(-1.5, 105.0)),
                    Row::Place(2, closing_stop(-0.5, 95.0)),
                ],
                resting: &[
                    plain_rests(name(1, 1), -1.5, 105.0),
                    stop_rests(name(1, 2), -0.5, 95.0, 1),
                ],
                ..HELD
            },
            Step {
                rows: &[Row::Place(0, closing_market(-1.0))],
                fills: &[fill(name(2, 0), -1.0, 100.0)],
                resting: &[
                    plain_rests(name(1, 1), -0.5, 105.0),
                    stop_rests(name(1, 2), -0.5, 95.0, 1),
                ],
                position: 1.0,
                ..NOTHING
            },
            Step {
                then: FALLS,
                fills: &[fill(name(1, 2), -0.5, 95.0)],
                resting: &[plain_rests(name(1, 1), -0.5, 105.0)],
                position: 0.5,
                ..NOTHING
            },
        ],
    ),
    case(
        "a sale without a price sells at the open, however long it may live",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Place(
                    0,
                    living(closing_market(-2.0), Lives::UntilCancelled),
                )],
                fills: &[fill(name(1, 0), -2.0, 100.0)],
                ended: &[(STOP, FLAT), (TARGET, FLAT)],
                then: FALLS,
                ..NOTHING
            },
        ],
    ),
    case(
        "a sale by hand ends the user's own stop, and not a strategy's limit order",
        &[
            EACH_BOUGHT,
            Step {
                rows: &[Row::Place(1, closing_limit(-5.0, 105.0))],
                by_hand: &[Row::Place(2, closing_stop(-5.0, 95.0))],
                fills: &[],
                resting: &[
                    plain_rests(name(1, 1), -5.0, 105.0),
                    stop_rests(name(1, 2), -5.0, 95.0, 1),
                ],
                ..EACH_BOUGHT
            },
            Step {
                by_hand: &[Row::Place(3, closing_market(-5.0))],
                fills: &[fill(name(2, 3), -5.0, 100.0)],
                ended: &[(name(1, 2), NOTHING_FREE)],
                resting: &[plain_rests(name(1, 1), -5.0, 105.0)],
                position: 5.0,
                ..NOTHING
            },
        ],
    ),
    case(
        "a strategy's sale ends its own stop, and not the user's limit order",
        &[
            EACH_BOUGHT,
            Step {
                rows: &[Row::Place(1, closing_stop(-5.0, 95.0))],
                by_hand: &[Row::Place(2, closing_limit(-5.0, 105.0))],
                fills: &[],
                resting: &[
                    stop_rests(name(1, 1), -5.0, 95.0, 1),
                    plain_rests(name(1, 2), -5.0, 105.0),
                ],
                ..EACH_BOUGHT
            },
            Step {
                rows: &[Row::Place(3, closing_market(-5.0))],
                fills: &[fill(name(2, 3), -5.0, 100.0)],
                ended: &[(name(1, 1), NOTHING_FREE)],
                resting: &[plain_rests(name(1, 2), -5.0, 105.0)],
                position: 5.0,
                ..NOTHING
            },
        ],
    ),
];

/// A stop at this price that lives one bar.
const fn stop_for_one_bar(size: f64, stop: f64) -> Order {
    living(closing_stop(size, stop), Lives::Unsaid)
}
/// [`STOP_AT_95`] for one bar.
const ONE_BAR_AT_95: Order = stop_for_one_bar(-2.0, 95.0);

/// 4 are bought at 100, without exits.
const BOUGHT_FOUR: Step = Step {
    rows: &[Row::Place(0, market(4.0))],
    fills: &[fill(ENTRY, 4.0, 100.0)],
    position: 4.0,
    ..NOTHING
};
/// A quiet bar while 4 are held and nothing rests.
const HELD_FOUR: Step = Step {
    rows: &[],
    fills: &[],
    ..BOUGHT_FOUR
};
/// A stop for 2 of the 4 that lives one bar, which doesn't reach it.
const ONE_BAR_STOP: Step = Step {
    rows: &[Row::Place(0, ONE_BAR_AT_95)],
    ended: &[(name(1, 0), EXPIRED)],
    ..HELD_FOUR
};

/// A stop for all of 2, with id 1, that lives to the bar of step 1.
const PLACE_SHORT_STOP: Row = Row::Place(1, living(STOP_AT_95, Lives::Until(1)));
/// A cancel of the stop placed in step 1 with id 1, and then a row that moves it.
const CANCEL_THEN_MOVE: &[Row] = &[
    Row::Cancel(name(1, 1)),
    Row::Replace(name(1, 1), closing_stop(-2.0, 97.0)),
];

/// 10 are bought at 100, without exits.
const BOUGHT_TEN: Step = Step {
    rows: &[Row::Place(0, market(10.0))],
    fills: &[fill(ENTRY, 10.0, 100.0)],
    position: 10.0,
    ..NOTHING
};
/// A quiet bar while 10 are held and nothing rests.
const HELD_TEN: Step = Step {
    position: 10.0,
    ..NOTHING
};
/// A stop for all 10 that lives one bar, which doesn't reach it.
const STOP_FOR_ALL_TEN: Step = Step {
    rows: &[Row::Place(0, stop_for_one_bar(-10.0, 95.0))],
    ended: &[(name(1, 0), EXPIRED)],
    ..HELD_TEN
};
/// Puts another stop for all 10 in its place, once its time is over.
const MOVE_STOP_FOR_ALL_TEN: Row = Row::Replace(name(1, 0), closing_stop(-10.0, 97.0));

/// Rows for closing orders whose time was over by the time the row came.
const AFTER_THEIR_TIME: &[Case] = &[
    case_at_close(
        "a cancel on the close of a stop's last bar lets a later row move it",
        &[
            BOUGHT_PLAIN,
            Step {
                rows: &[PLACE_SHORT_STOP],
                resting: &[stop_rests(name(1, 1), -2.0, 95.0, 1)],
                ..HELD
            },
            Step {
                rows: CANCEL_THEN_MOVE,
                ended: &[(name(1, 1), REPLACED)],
                resting: &[stop_rests(name(2, 1), -2.0, 97.0, 1)],
                ..HELD
            },
        ],
    ),
    case_at_close(
        "a cancel after a stop's one bar lets a later row move it",
        &[
            BOUGHT_PLAIN,
            Step {
                rows: &[Row::Place(1, ONE_BAR_AT_95)],
                ended: &[(name(1, 1), EXPIRED)],
                position: 2.0,
                ..NOTHING
            },
            Step {
                rows: CANCEL_THEN_MOVE,
                resting: &[stop_rests(name(2, 1), -2.0, 97.0, 1)],
                ..HELD
            },
        ],
    ),
    case_at_close(
        "a stop cancelled on the close of its last bar ends as expired",
        &[
            BOUGHT_PLAIN,
            Step {
                rows: &[PLACE_SHORT_STOP],
                resting: &[stop_rests(name(1, 1), -2.0, 95.0, 1)],
                ..HELD
            },
            Step {
                rows: &[Row::Cancel(name(1, 1))],
                ended: &[(name(1, 1), EXPIRED)],
                position: 2.0,
                ..NOTHING
            },
        ],
    ),
    case_at_close(
        "a stop for one bar is moved at each close until it fills",
        &[
            BOUGHT_FOUR,
            ONE_BAR_STOP,
            Step {
                rows: &[Row::Replace(name(1, 0), stop_for_one_bar(-2.0, 96.0))],
                ended: &[(name(2, 0), EXPIRED)],
                ..HELD_FOUR
            },
            Step {
                rows: &[Row::Replace(name(2, 0), stop_for_one_bar(-2.0, 97.0))],
                ended: &[(name(3, 0), EXPIRED)],
                ..HELD_FOUR
            },
            Step {
                rows: &[Row::Replace(name(3, 0), stop_for_one_bar(-2.0, 98.0))],
                then: FALLS,
                fills: &[fill(name(4, 0), -2.0, 98.0)],
                position: 2.0,
                ..NOTHING
            },
        ],
    ),
    case_at_close(
        "a stop for one bar that filled can't be moved",
        &[
            BOUGHT_FOUR,
            ONE_BAR_STOP,
            Step {
                rows: &[Row::Replace(name(1, 0), stop_for_one_bar(-2.0, 96.0))],
                then: FALLS,
                fills: &[fill(name(2, 0), -2.0, 96.0)],
                position: 2.0,
                ..NOTHING
            },
            Step {
                rows: &[Row::Replace(name(2, 0), stop_for_one_bar(-2.0, 97.0))],
                ended: &[(name(3, 0), GONE)],
                position: 2.0,
                ..NOTHING
            },
        ],
    ),
    case_at_close(
        "a row dated one bar too late can't move a stop for one bar",
        &[
            BOUGHT_FOUR,
            ONE_BAR_STOP,
            HELD_FOUR,
            Step {
                rows: &[Row::Replace(name(1, 0), STOP_AT_96)],
                ended: &[(name(3, 0), GONE)],
                ..HELD_FOUR
            },
        ],
    ),
    case(
        "a row dated after the only bar of a stop can't move it",
        &[
            BOUGHT_FOUR,
            ONE_BAR_STOP,
            Step {
                rows: &[Row::Replace(name(1, 0), STOP_AT_96)],
                ended: &[(name(2, 0), GONE)],
                ..HELD_FOUR
            },
        ],
    ),
    case_at_close(
        "a stop for one bar can be moved to one that rests, and keeps its age",
        &[
            BOUGHT_FOUR,
            Step {
                rows: &[
                    Row::Place(0, ONE_BAR_AT_95),
                    Row::Place(1, closing_stop(-2.0, 90.0)),
                ],
                ended: &[(name(1, 0), EXPIRED)],
                resting: &[stop_rests(name(1, 1), -2.0, 90.0, 1)],
                ..HELD_FOUR
            },
            Step {
                rows: &[Row::Replace(name(1, 0), STOP_AT_96)],
                resting: &[
                    stop_rests(name(1, 1), -2.0, 90.0, 1),
                    stop_rests(name(2, 0), -2.0, 96.0, 1),
                ],
                ..HELD_FOUR
            },
            Step {
                rows: &[Row::Place(0, closing_market(-1.0))],
                fills: &[fill(name(3, 0), -1.0, 100.0)],
                resting: &[
                    stop_rests(name(1, 1), -1.0, 90.0, 1),
                    stop_rests(name(2, 0), -2.0, 96.0, 1),
                ],
                position: 3.0,
                ..NOTHING
            },
        ],
    ),
    case_at_close(
        "a stop whose time is over can still be moved after another is placed, for what is free",
        &[
            BOUGHT_TEN,
            STOP_FOR_ALL_TEN,
            Step {
                rows: &[
                    Row::Place(1, closing_stop(-4.0, 96.0)),
                    MOVE_STOP_FOR_ALL_TEN,
                ],
                resting: &[
                    stop_rests(name(2, 0), -6.0, 97.0, 1),
                    stop_rests(name(2, 1), -4.0, 96.0, 2),
                ],
                ..HELD_TEN
            },
        ],
    ),
    case_at_close(
        "of two rows that would name their order the same, the second is skipped",
        &[
            BOUGHT_TEN,
            STOP_FOR_ALL_TEN,
            Step {
                rows: &[
                    Row::Replace(name(1, 0), closing_stop(-4.0, 96.0)),
                    MOVE_STOP_FOR_ALL_TEN,
                ],
                resting: &[stop_rests(name(2, 0), -4.0, 96.0, 1)],
                ..HELD_TEN
            },
        ],
    ),
    case_at_close(
        "a stop can be moved at the close of the last bar it was for",
        &[
            BOUGHT_FOUR,
            Step {
                rows: &[Row::Place(0, living(STOP_AT_95, Lives::Until(1)))],
                resting: &[stop_rests(name(1, 0), -2.0, 95.0, 1)],
                ..HELD_FOUR
            },
            Step {
                rows: &[Row::Replace(name(1, 0), STOP_AT_96)],
                ended: &[(name(1, 0), REPLACED)],
                resting: &[stop_rests(name(2, 0), -2.0, 96.0, 1)],
                ..HELD_FOUR
            },
        ],
    ),
    case_at_close(
        "a stop moved without a lifetime takes the old one's, which is over, and is refused",
        &[
            BOUGHT_FOUR,
            Step {
                rows: &[Row::Place(0, living(STOP_AT_95, Lives::Until(1)))],
                resting: &[stop_rests(name(1, 0), -2.0, 95.0, 1)],
                ..HELD_FOUR
            },
            Step {
                rows: &[Row::Replace(name(1, 0), stop_for_one_bar(-2.0, 96.0))],
                ended: &[(name(2, 0), LATE), (name(1, 0), EXPIRED)],
                ..HELD_FOUR
            },
        ],
    ),
    case_at_close(
        "an entry for one bar can't be moved after it",
        &[
            Step {
                rows: &[Row::Place(
                    0,
                    living(resting_limit(2.0, 95.0), Lives::Unsaid),
                )],
                ended: &[(ENTRY, EXPIRED)],
                ..NOTHING
            },
            Step {
                rows: &[Row::Replace(ENTRY, resting_limit(2.0, 98.0))],
                ended: &[(name(1, 0), GONE)],
                ..NOTHING
            },
        ],
    ),
    case_at_close(
        "a target whose time is over can't take the place of its successor",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(
                    TARGET,
                    living(closing_limit(-2.0, 106.0), Lives::Until(1)),
                )],
                ended: &[(TARGET, REPLACED)],
                resting: &[
                    stop_rests(STOP, -2.0, 95.0, 0),
                    target_rests(MOVED_TARGET, -2.0, 106.0, 0),
                ],
                ..HELD
            },
            Step {
                rows: &[
                    Row::Replace(STOP, with_exits(STOP_AT_96, None, Some(105.0))),
                    Row::Replace(MOVED_TARGET, closing_limit(-2.0, 104.0)),
                ],
                ended: &[
                    (STOP, REPLACED),
                    (name(2, target_id(0, 1)), INVALID),
                    (MOVED_TARGET, EXPIRED),
                ],
                resting: &[
                    target_rests(name(0, target_id(0, 2)), -2.0, 105.0, 0),
                    stop_rests(name(2, stop_id(0, 1)), -2.0, 96.0, 0),
                ],
                ..HELD
            },
        ],
    ),
    case_at_close(
        "a target whose time is over can be moved beside its stop",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(
                    TARGET,
                    living(closing_limit(-2.0, 106.0), Lives::Until(1)),
                )],
                ended: &[(TARGET, REPLACED)],
                resting: &[
                    stop_rests(STOP, -2.0, 95.0, 0),
                    target_rests(MOVED_TARGET, -2.0, 106.0, 0),
                ],
                ..HELD
            },
            Step {
                rows: &[Row::Replace(MOVED_TARGET, closing_limit(-2.0, 104.0))],
                ended: &[(MOVED_TARGET, REPLACED)],
                resting: &[
                    stop_rests(STOP, -2.0, 95.0, 0),
                    target_rests(name(2, target_id(0, 1)), -2.0, 104.0, 0),
                ],
                ..HELD
            },
        ],
    ),
];

/// 4 are bought at 100, 2 of them with a stop at 95 and a target at 105.
const TWO_OF_FOUR: Step = Step {
    rows: &[
        Row::Place(0, with_exits(market(2.0), Some(95.0), Some(105.0))),
        Row::Place(1, market(2.0)),
    ],
    fills: &[fill(ENTRY, 2.0, 100.0), fill(name(0, 1), 2.0, 100.0)],
    position: 4.0,
    ..BOUGHT
};
/// The target is made half as large.
const TARGET_CUT: Step = Step {
    rows: &[Row::Replace(TARGET, closing_limit(-1.0, 105.0))],
    fills: &[],
    ended: &[(TARGET, REPLACED)],
    resting: &[
        stop_rests(STOP, -2.0, 95.0, 0),
        target_rests(MOVED_TARGET, -1.0, 105.0, 0),
    ],
    ..TWO_OF_FOUR
};
/// Then it fills, which leaves 1 to the stop.
const CUT_TARGET_FILLS: Step = Step {
    rows: &[],
    then: RISES,
    fills: &[fill(MOVED_TARGET, -1.0, 105.0)],
    ended: &[],
    resting: &[stop_rests(STOP, -1.0, 95.0, 0)],
    position: 3.0,
    ..TWO_OF_FOUR
};

/// Rows that move a stop or a target after the other one sold.
const PARTNERS: &[Case] = &[
    case_at_close(
        "a stop moved on the close of a bar is smaller by what its target sold in that bar",
        &[
            TWO_OF_FOUR,
            TARGET_CUT,
            CUT_TARGET_FILLS,
            Step {
                rows: &[Row::Replace(STOP, closing_stop(-2.0, 97.0))],
                ended: &[(STOP, REPLACED)],
                resting: &[stop_rests(name(3, stop_id(0, 1)), -1.0, 97.0, 0)],
                position: 3.0,
                ..NOTHING
            },
        ],
    ),
    case(
        "a stop moved after the bar in which its target sold has the row's size",
        &[
            TWO_OF_FOUR,
            TARGET_CUT,
            CUT_TARGET_FILLS,
            Step {
                rows: &[Row::Replace(STOP, closing_stop(-2.0, 97.0))],
                ended: &[(STOP, REPLACED)],
                resting: &[stop_rests(name(3, stop_id(0, 1)), -2.0, 97.0, 0)],
                position: 3.0,
                ..NOTHING
            },
        ],
    ),
    case_at_close(
        "a target moved on the close of a bar is smaller by what its stop sold in that bar",
        &[
            TWO_OF_FOUR,
            Step {
                rows: &[Row::Replace(STOP, closing_stop(-1.0, 95.0))],
                ended: &[(STOP, REPLACED)],
                resting: &[
                    target_rests(TARGET, -2.0, 105.0, 0),
                    stop_rests(MOVED_STOP, -1.0, 95.0, 0),
                ],
                fills: &[],
                ..TWO_OF_FOUR
            },
            Step {
                then: FALLS,
                fills: &[fill(MOVED_STOP, -1.0, 95.0)],
                resting: &[target_rests(TARGET, -1.0, 105.0, 0)],
                position: 3.0,
                ..NOTHING
            },
            Step {
                rows: &[Row::Replace(TARGET, closing_limit(-2.0, 103.0))],
                ended: &[(TARGET, REPLACED)],
                resting: &[target_rests(name(3, target_id(0, 1)), -1.0, 103.0, 0)],
                position: 3.0,
                ..NOTHING
            },
        ],
    ),
    case_at_close(
        "a stop moved on the close of its last bar is smaller by what its target sold in that bar",
        &[
            TWO_OF_FOUR,
            TARGET_CUT,
            Step {
                rows: &[Row::Replace(STOP, living(STOP_AT_96, Lives::Until(2)))],
                ended: &[(STOP, REPLACED)],
                resting: &[stop_rests(name(2, stop_id(0, 1)), -1.0, 96.0, 0)],
                ..CUT_TARGET_FILLS
            },
            Step {
                rows: &[Row::Replace(
                    name(2, stop_id(0, 1)),
                    closing_stop(-2.0, 97.0),
                )],
                ended: &[(name(2, stop_id(0, 1)), REPLACED)],
                resting: &[stop_rests(name(3, stop_id(0, 1)), -1.0, 97.0, 0)],
                position: 3.0,
                ..NOTHING
            },
        ],
    ),
];

/// A bar that trades at one price.
const fn tick(price: f64) -> Then {
    bar(price, price, price, price)
}

/// The user buys 5 by hand.
const USER_BOUGHT: Step = Step {
    by_hand: &[Row::Place(2, market(5.0))],
    fills: &[fill(name(0, 2), 5.0, 100.0)],
    position: 5.0,
    ..NOTHING
};
/// The strategy's entry in the cases with ticks, below its own stop.
const LOW_ENTRY: Row = Row::Place(1, with_exits(resting_limit(1.0, 95.0), Some(90.0), None));
const STOP_OF_LOW_ENTRY: Name = name(1, stop_id(1, 1));

/// The strategy buys 2 without exits.
const BOUGHT_PLAIN: Step = Step {
    rows: &[Row::Place(0, market(2.0))],
    resting: &[],
    ..BOUGHT
};
/// A strategy's market sale of all of it, placed in step 1, that found no price.
const SALE_WAITS: Resting = Resting {
    name: name(1, 1),
    size: -2.0,
    limit: None,
    stop: None,
    of: None,
};
/// It waits, and a stop placed by hand after it claims the same 2.
const SALE_WAITS_BESIDE_A_STOP: Step = Step {
    rows: &[Row::Place(1, closing_market(-2.0))],
    by_hand: &[Row::Place(2, STOP_AT_95)],
    then: Then::BarWithoutPrices,
    resting: &[SALE_WAITS, stop_rests(name(1, 2), -2.0, 95.0, 1)],
    ..HELD
};

/// The user buys 10 by hand.
const USER_BOUGHT_TEN: Step = Step {
    by_hand: &[Row::Place(2, market(10.0))],
    fills: &[fill(name(0, 2), 10.0, 100.0)],
    position: 10.0,
    ..NOTHING
};

/// The stop at 96 of the 1 that [`SECOND_BUY`] buys.
const SECOND_STOP: Name = name(1, stop_id(0, 1));
/// After an order for 2 that still waits for its price, 1 is bought at the market with a stop.
const SECOND_BUY: Step = Step {
    rows: &[Row::Place(0, with_exits(market(1.0), Some(96.0), None))],
    fills: &[fill(name(1, 0), 1.0, 100.0)],
    resting: &[
        plain_rests(ENTRY, 2.0, 98.0),
        stop_rests(SECOND_STOP, -1.0, 96.0, 1),
    ],
    position: 1.0,
    ..NOTHING
};
/// A stop for 2 of 4 with id 1, which has no target yet.
const EARLY_STOP: Row = Row::Place(1, closing_stop(-2.0, 95.0));
/// The row that gives [`EARLY_STOP`] a target in a later step.
const GIVE_TARGET: Row = Row::Replace(
    name(1, 1),
    with_exits(closing_stop(-2.0, 95.0), None, Some(105.0)),
);
const LATE_TARGET: Name = name(1, target_id(1, 1));

/// Which closing order is the newest, and is cut first when less is held than they claim.
const AGES: &[Case] = &[
    case(
        "a stop is as old as the fill that made it, and not as its order",
        &[
            ORDERED,
            SECOND_BUY,
            Step {
                then: REACHES_98,
                fills: &[fill(ENTRY, 2.0, 98.0)],
                resting: &[
                    stop_rests(STOP, -2.0, 95.0, 0),
                    target_rests(TARGET, -2.0, 105.0, 0),
                    stop_rests(SECOND_STOP, -1.0, 96.0, 1),
                ],
                position: 3.0,
                ..NOTHING
            },
            // `ENTRY` was ordered first and filled last, so its stop and its target are cut.
            Step {
                rows: &[Row::Place(0, closing_market(-1.0))],
                fills: &[fill(name(3, 0), -1.0, 100.0)],
                resting: &[
                    stop_rests(STOP, -1.0, 95.0, 0),
                    target_rests(TARGET, -1.0, 105.0, 0),
                    stop_rests(SECOND_STOP, -1.0, 96.0, 1),
                ],
                position: 2.0,
                ..NOTHING
            },
        ],
    ),
    case_at_close(
        "a stop placed at a bar's close is newer than one that a fill in that bar made",
        &[
            Step {
                rows: &[
                    Row::Place(0, with_exits(resting_limit(1.0, 98.0), Some(95.0), None)),
                    Row::Place(1, market(1.0)),
                ],
                fills: &[fill(name(0, 1), 1.0, 100.0)],
                resting: &[plain_rests(ENTRY, 1.0, 98.0)],
                position: 1.0,
                ..NOTHING
            },
            Step {
                then: REACHES_98,
                fills: &[fill(ENTRY, 1.0, 98.0)],
                resting: &[stop_rests(STOP, -1.0, 95.0, 0)],
                position: 2.0,
                ..NOTHING
            },
            Step {
                rows: &[Row::Place(0, closing_stop(-1.0, 96.0))],
                resting: &[
                    stop_rests(STOP, -1.0, 95.0, 0),
                    stop_rests(name(2, 0), -1.0, 96.0, 2),
                ],
                position: 2.0,
                ..NOTHING
            },
            // The fill and the row have the same time, and the fill came first.
            Step {
                rows: &[Row::Place(0, closing_market(-1.0))],
                fills: &[fill(name(3, 0), -1.0, 100.0)],
                ended: &[(name(2, 0), NOTHING_FREE)],
                resting: &[stop_rests(STOP, -1.0, 95.0, 0)],
                position: 1.0,
                ..NOTHING
            },
        ],
    ),
    case_for(
        Scope::PartialFills,
        "a stop that grows is as old as at the first part",
        &[
            ORDERED,
            FIRST_PART,
            // A quiet bar would fill it at 100.
            Step {
                rows: &[Row::Place(0, with_exits(market(1.0), Some(96.0), None))],
                then: Then::Fills(&[fill(name(2, 0), 1.0, 99.0)]),
                fills: &[fill(name(2, 0), 1.0, 99.0)],
                resting: &[
                    plain_rests(ENTRY, 1.5, 98.0),
                    stop_rests(STOP, -0.5, 95.0, 0),
                    target_rests(TARGET, -0.5, 105.0, 0),
                    stop_rests(name(2, stop_id(0, 1)), -1.0, 96.0, 2),
                ],
                position: 1.5,
                ..NOTHING
            },
            Step {
                then: REST,
                fills: REST_FILLS,
                resting: &[
                    stop_rests(STOP, -2.0, 95.0, 0),
                    target_rests(TARGET, -2.0, 105.0, 0),
                    stop_rests(name(2, stop_id(0, 1)), -1.0, 96.0, 2),
                ],
                position: 3.0,
                ..NOTHING
            },
            Step {
                rows: &[Row::Place(0, closing_market(-1.0))],
                fills: &[fill(name(4, 0), -1.0, 100.0)],
                ended: &[(name(2, stop_id(0, 1)), NOTHING_FREE)],
                ..HELD
            },
        ],
    ),
    case(
        "a stop that was moved is as old as the one before",
        &[
            BOUGHT_WITH_STOP,
            Step {
                rows: &[Row::Place(0, with_exits(market(1.0), Some(96.0), None))],
                fills: &[fill(name(1, 0), 1.0, 100.0)],
                resting: &[
                    stop_rests(STOP, -2.0, 95.0, 0),
                    stop_rests(SECOND_STOP, -1.0, 96.0, 1),
                ],
                position: 3.0,
                ..NOTHING
            },
            Step {
                rows: &[Row::Replace(STOP, closing_stop(-2.0, 97.0))],
                ended: &[(STOP, REPLACED)],
                resting: &[
                    stop_rests(SECOND_STOP, -1.0, 96.0, 1),
                    stop_rests(name(2, stop_id(0, 1)), -2.0, 97.0, 0),
                ],
                position: 3.0,
                ..NOTHING
            },
            Step {
                rows: &[Row::Place(0, closing_market(-1.0))],
                fills: &[fill(name(3, 0), -1.0, 100.0)],
                ended: &[(SECOND_STOP, NOTHING_FREE)],
                resting: &[stop_rests(name(2, stop_id(0, 1)), -2.0, 97.0, 0)],
                position: 2.0,
                ..NOTHING
            },
        ],
    ),
    case(
        "a stop and a target are as old as the older of them",
        &[
            BOUGHT_FOUR,
            Step {
                rows: &[EARLY_STOP, Row::Place(2, closing_stop(-2.0, 96.0))],
                resting: &[
                    stop_rests(name(1, 1), -2.0, 95.0, 1),
                    stop_rests(name(1, 2), -2.0, 96.0, 1),
                ],
                ..HELD_FOUR
            },
            Step {
                rows: &[GIVE_TARGET],
                ended: &[(name(1, 1), REPLACED)],
                resting: &[
                    stop_rests(name(1, 2), -2.0, 96.0, 1),
                    target_rests(LATE_TARGET, -2.0, 105.0, 1),
                    stop_rests(name(2, 1), -2.0, 95.0, 1),
                ],
                ..HELD_FOUR
            },
            Step {
                rows: &[Row::Place(0, closing_market(-1.0))],
                fills: &[fill(name(3, 0), -1.0, 100.0)],
                resting: &[
                    stop_rests(name(1, 2), -1.0, 96.0, 1),
                    target_rests(LATE_TARGET, -2.0, 105.0, 1),
                    stop_rests(name(2, 1), -2.0, 95.0, 1),
                ],
                position: 3.0,
                ..NOTHING
            },
        ],
    ),
    case(
        "a target whose older stop is gone is as old as the target",
        &[
            BOUGHT_FOUR,
            Step {
                rows: &[EARLY_STOP, Row::Place(2, closing_limit(-2.0, 106.0))],
                resting: &[
                    stop_rests(name(1, 1), -2.0, 95.0, 1),
                    plain_rests(name(1, 2), -2.0, 106.0),
                ],
                ..HELD_FOUR
            },
            Step {
                rows: &[GIVE_TARGET],
                ended: &[(name(1, 1), REPLACED)],
                resting: &[
                    plain_rests(name(1, 2), -2.0, 106.0),
                    target_rests(LATE_TARGET, -2.0, 105.0, 1),
                    stop_rests(name(2, 1), -2.0, 95.0, 1),
                ],
                ..HELD_FOUR
            },
            // The target was made in step 2, after the limit order of step 1, so it is cut. While
            // its stop rested, it counted as older.
            Step {
                rows: &[Row::Cancel(name(2, 1)), Row::Place(0, closing_market(-1.0))],
                fills: &[fill(name(3, 0), -1.0, 100.0)],
                ended: &[(name(2, 1), CANCELLED)],
                resting: &[
                    plain_rests(name(1, 2), -2.0, 106.0),
                    target_rests(LATE_TARGET, -1.0, 105.0, 1),
                ],
                position: 3.0,
                ..NOTHING
            },
        ],
    ),
];

/// A sale of 1 at a stop price that isn't marked as closing. Where a position can go below zero, it
/// claims nothing.
const PLAIN_SALE: Row = Row::Place(
    1,
    Order {
        closes: false,
        ..closing_stop(-1.0, 96.0)
    },
);
/// How [`PLAIN_SALE`] rests. It isn't a stop, so it has no `of`.
const PLAIN_SALE_RESTS: Resting = Resting {
    of: None,
    ..stop_rests(name(1, 1), -1.0, 96.0, 0)
};
/// 3 are bought at 100, without exits.
const BOUGHT_THREE: Step = Step {
    rows: &[Row::Place(0, market(3.0))],
    fills: &[fill(ENTRY, 3.0, 100.0)],
    position: 3.0,
    ..NOTHING
};
/// A bar that opens below both stop prices, so that nothing but their turn decides.
const OPENS_BELOW: Then = bar(94.0, 95.0, 93.0, 94.0);

/// Two buys of 1 that rest, each with a stop. The price reaches the second one's limit first.
const TWO_BUYS: &[Row] = &[
    Row::Place(0, with_exits(resting_limit(1.0, 98.0), Some(95.0), None)),
    Row::Place(1, with_exits(resting_limit(1.0, 99.0), Some(96.0), None)),
];
const TWO_BUYS_REST: Step = Step {
    rows: TWO_BUYS,
    then: bar(100.0, 101.0, 99.5, 100.0),
    resting: &[
        plain_rests(ENTRY, 1.0, 98.0),
        plain_rests(name(0, 1), 1.0, 99.0),
    ],
    ..NOTHING
};

/// Whose turn it is within a bar, for orders that are neither targets nor closing orders that end
/// at once: they trade as they came, whichever input they are from.
///
/// On a spot market the turn only shows in which of two stops is the newer one. No case there has
/// orders from both inputs, since none could show a wrong turn: resting sales never claim more than
/// is held, so each sells its part whoever goes first, and an age only counts among the orders of
/// one input. The cases with both inputs therefore need a sale that claims nothing while it rests.
const TURNS: &[Case] = &[
    case_for(
        Scope::WholeBars,
        "of two buys that fill in one bar, the one that came first fills first",
        &[
            TWO_BUYS_REST,
            Step {
                then: REACHES_98,
                fills: &[fill(ENTRY, 1.0, 98.0), fill(name(0, 1), 1.0, 99.0)],
                resting: &[
                    stop_rests(STOP, -1.0, 95.0, 0),
                    stop_rests(name(0, stop_id(1, 1)), -1.0, 96.0, 0),
                ],
                position: 2.0,
                ..NOTHING
            },
            // The second buy filled last, so its stop is the newer one and goes.
            Step {
                rows: &[Row::Place(0, closing_market(-1.0))],
                fills: &[fill(name(2, 0), -1.0, 100.0)],
                ended: &[(name(0, stop_id(1, 1)), NOTHING_FREE)],
                resting: &[stop_rests(STOP, -1.0, 95.0, 0)],
                position: 1.0,
                ..NOTHING
            },
        ],
    ),
    case_for(
        Scope::WholeBars,
        "a buy that takes the place of another fills after one that already waited",
        &[
            TWO_BUYS_REST,
            Step {
                rows: &[Row::Replace(
                    ENTRY,
                    with_exits(resting_limit(1.0, 98.0), Some(95.0), None),
                )],
                ended: &[(ENTRY, REPLACED)],
                resting: &[
                    plain_rests(name(0, 1), 1.0, 99.0),
                    plain_rests(name(1, 0), 1.0, 98.0),
                ],
                then: bar(100.0, 101.0, 99.5, 100.0),
                ..NOTHING
            },
            Step {
                then: REACHES_98,
                fills: &[fill(name(0, 1), 1.0, 99.0), fill(name(1, 0), 1.0, 98.0)],
                resting: &[
                    stop_rests(name(0, stop_id(1, 1)), -1.0, 96.0, 0),
                    stop_rests(name(1, stop_id(0, 1)), -1.0, 95.0, 1),
                ],
                position: 2.0,
                ..NOTHING
            },
            // The new order lost the turn of the old one, so its stop is the newer one and goes.
            Step {
                rows: &[Row::Place(0, closing_market(-1.0))],
                fills: &[fill(name(3, 0), -1.0, 100.0)],
                ended: &[(name(1, stop_id(0, 1)), NOTHING_FREE)],
                resting: &[stop_rests(name(0, stop_id(1, 1)), -1.0, 96.0, 0)],
                position: 1.0,
                ..NOTHING
            },
        ],
    ),
    case_for(
        Scope::ShortPositions,
        "a user's sale that came first trades before a strategy's stop",
        &[
            BOUGHT_THREE,
            Step {
                rows: &[],
                by_hand: &[PLAIN_SALE],
                fills: &[],
                resting: &[PLAIN_SALE_RESTS],
                ..BOUGHT_THREE
            },
            Step {
                rows: &[Row::Place(2, closing_stop(-3.0, 95.0))],
                fills: &[],
                resting: &[PLAIN_SALE_RESTS, stop_rests(name(2, 2), -3.0, 95.0, 2)],
                ..BOUGHT_THREE
            },
            // If the stop went first, it would sell all 3.
            Step {
                then: OPENS_BELOW,
                fills: &[fill(name(2, 2), -2.0, 94.0), fill(name(1, 1), -1.0, 94.0)],
                ..NOTHING
            },
        ],
    ),
    case_for(
        Scope::ShortPositions,
        "a strategy's sale trades before a user's stop of the same time",
        &[
            BOUGHT_THREE,
            Step {
                rows: &[PLAIN_SALE],
                by_hand: &[Row::Place(2, closing_stop(-3.0, 95.0))],
                fills: &[],
                resting: &[PLAIN_SALE_RESTS, stop_rests(name(1, 2), -3.0, 95.0, 1)],
                ..BOUGHT_THREE
            },
            // If the stop went first, it would sell all 3.
            Step {
                then: OPENS_BELOW,
                fills: &[fill(name(1, 1), -1.0, 94.0), fill(name(1, 2), -2.0, 94.0)],
                ..NOTHING
            },
        ],
    ),
];

/// What rounding leaves of a position counts as none (ADR 0105). An account that kept it would show
/// a position, and a close of it would send an order that no market takes.
const ROUNDING: &[Case] = &[Case {
    market: Market {
        size_step: 0.1,
        ..MARKET
    },
    ..case(
        "what rounding leaves of a position is no position",
        &[
            Step {
                rows: &[Row::Place(0, market(0.3))],
                fills: &[fill(ENTRY, 0.3, 100.0)],
                position: 0.3,
                ..NOTHING
            },
            // 0.3 less 0.1 and 0.2 isn't 0 in `f64`.
            Step {
                rows: &[Row::Place(1, market(-0.1)), Row::Place(2, market(-0.2))],
                fills: &[fill(name(1, 1), -0.1, 100.0), fill(name(1, 2), -0.2, 100.0)],
                ..NOTHING
            },
            // The next position starts from none.
            Step {
                rows: &[Row::Place(3, market(0.5))],
                fills: &[fill(name(2, 3), 0.5, 100.0)],
                position: 0.5,
                ..NOTHING
            },
        ],
    )
}];

/// A strategy's orders beside those placed by hand.
const BY_HAND: &[Case] = &[
    case(
        "a strategy's exit that waits leaves what a later stop by hand claims",
        &[
            BOUGHT_PLAIN,
            Step {
                rows: &[Row::Place(
                    1,
                    living(closing_limit(-2.0, 105.0), Lives::Unsaid),
                )],
                by_hand: &[Row::Place(2, STOP_AT_95)],
                then: Then::BarWithoutPrices,
                resting: &[
                    plain_rests(name(1, 1), -2.0, 105.0),
                    stop_rests(name(1, 2), -2.0, 95.0, 1),
                ],
                ..HELD
            },
            Step {
                then: RISES,
                ended: &[(name(1, 1), NOTHING_FREE)],
                resting: &[stop_rests(name(1, 2), -2.0, 95.0, 1)],
                ..HELD
            },
            Step {
                then: FALLS,
                fills: &[fill(name(1, 2), -2.0, 95.0)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a strategy's market sale that waits leaves what a later stop by hand claims",
        &[
            BOUGHT_PLAIN,
            SALE_WAITS_BESIDE_A_STOP,
            Step {
                ended: &[(name(1, 1), NOTHING_FREE)],
                resting: &[stop_rests(name(1, 2), -2.0, 95.0, 1)],
                ..HELD
            },
        ],
    ),
    case(
        "a strategy's market sale that waits sells what a later stop by hand leaves",
        &[
            BOUGHT_PLAIN,
            Step {
                by_hand: &[Row::Place(2, closing_stop(-0.5, 95.0))],
                resting: &[SALE_WAITS, stop_rests(name(1, 2), -0.5, 95.0, 1)],
                ..SALE_WAITS_BESIDE_A_STOP
            },
            Step {
                fills: &[fill(name(1, 1), -1.5, 100.0)],
                resting: &[stop_rests(name(1, 2), -0.5, 95.0, 1)],
                position: 0.5,
                ..NOTHING
            },
        ],
    ),
    case(
        "a strategy's sale that waits can sell what a cancelled stop by hand claimed",
        &[
            BOUGHT_PLAIN,
            SALE_WAITS_BESIDE_A_STOP,
            Step {
                by_hand: &[Row::Cancel(name(1, 2))],
                fills: &[fill(name(1, 1), -2.0, 100.0)],
                ended: &[(name(1, 2), CANCELLED)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a sale by hand trades before a strategy's that waits",
        &[
            BOUGHT_PLAIN,
            Step {
                rows: &[Row::Place(1, closing_market(-2.0))],
                then: Then::BarWithoutPrices,
                resting: &[SALE_WAITS],
                ..HELD
            },
            Step {
                by_hand: &[Row::Place(2, closing_market(-2.0))],
                fills: &[fill(name(2, 2), -2.0, 100.0)],
                ended: &[(name(1, 1), FLAT)],
                ..NOTHING
            },
        ],
    ),
    case_for(
        Scope::WholeBars,
        "a sale by hand leaves a stop that was reached its coins",
        &[
            USER_BOUGHT,
            Step {
                rows: &[LOW_ENTRY],
                by_hand: &[
                    Row::Place(2, closing_stop(-5.0, 70.0)),
                    Row::Place(3, closing_market(-2.0)),
                ],
                then: tick(80.0),
                fills: &[fill(name(1, 1), 1.0, 80.0), fill(name(1, 3), -2.0, 80.0)],
                resting: &[
                    stop_rests(name(1, 2), -3.0, 70.0, 1),
                    stop_rests(STOP_OF_LOW_ENTRY, -1.0, 90.0, 1),
                ],
                position: 4.0,
                ..NOTHING
            },
            Step {
                then: tick(81.0),
                fills: &[fill(STOP_OF_LOW_ENTRY, -1.0, 81.0)],
                resting: &[stop_rests(name(1, 2), -3.0, 70.0, 1)],
                position: 3.0,
                ..NOTHING
            },
        ],
    ),
    case_for(
        Scope::WholeBars,
        "a stop that is moved doesn't grow into the coins of a stop that was reached",
        &[
            USER_BOUGHT,
            Step {
                rows: &[LOW_ENTRY],
                by_hand: &[Row::Place(2, closing_stop(-5.0, 70.0))],
                then: tick(80.0),
                fills: &[fill(name(1, 1), 1.0, 80.0)],
                resting: &[
                    stop_rests(name(1, 2), -5.0, 70.0, 1),
                    stop_rests(STOP_OF_LOW_ENTRY, -1.0, 90.0, 1),
                ],
                position: 6.0,
                ..NOTHING
            },
            Step {
                by_hand: &[
                    Row::Place(3, closing_market(-2.0)),
                    Row::Replace(name(1, 2), closing_stop(-9.0, 75.0)),
                ],
                then: tick(81.0),
                fills: &[
                    fill(STOP_OF_LOW_ENTRY, -1.0, 81.0),
                    fill(name(2, 3), -2.0, 81.0),
                ],
                ended: &[(name(1, 2), REPLACED)],
                resting: &[stop_rests(name(2, 2), -3.0, 75.0, 1)],
                position: 3.0,
                ..NOTHING
            },
        ],
    ),
    case(
        "a strategy's sale leaves what a stop by hand moved after it claims",
        &[
            USER_BOUGHT_TEN,
            Step {
                by_hand: &[Row::Place(2, closing_stop(-5.0, 90.0))],
                resting: &[stop_rests(name(1, 2), -5.0, 90.0, 1)],
                position: 10.0,
                ..NOTHING
            },
            Step {
                rows: &[Row::Place(1, closing_market(-5.0))],
                by_hand: &[
                    Row::Place(3, closing_market(-1.0)),
                    Row::Replace(name(1, 2), closing_stop(-10.0, 90.0)),
                ],
                then: tick(100.0),
                fills: &[fill(name(2, 3), -1.0, 100.0)],
                ended: &[(name(2, 1), NOTHING_FREE), (name(1, 2), REPLACED)],
                resting: &[stop_rests(name(2, 2), -9.0, 90.0, 1)],
                position: 9.0,
            },
        ],
    ),
    case(
        "a sale by hand trades before a strategy's that came first, and keeps the user's stop",
        &[
            USER_BOUGHT_TEN,
            Step {
                by_hand: &[Row::Place(2, closing_limit(-1.0, 200.0))],
                resting: &[plain_rests(name(1, 2), -1.0, 200.0)],
                position: 10.0,
                ..NOTHING
            },
            Step {
                rows: &[Row::Place(1, closing_market(-5.0))],
                by_hand: &[
                    Row::Place(3, closing_stop(-4.0, 50.0)),
                    Row::Replace(name(1, 2), closing_market(-5.0)),
                ],
                then: tick(100.0),
                fills: &[fill(name(2, 1), -1.0, 100.0), fill(name(2, 2), -5.0, 100.0)],
                ended: &[(name(1, 2), REPLACED)],
                resting: &[stop_rests(name(2, 3), -4.0, 50.0, 2)],
                position: 4.0,
            },
        ],
    ),
];

/// Two orders with exits, and a position that opens again.
const TWICE: &[Case] = &[
    case(
        "two entries have exits of their own",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Place(
                    0,
                    with_exits(market(1.0), Some(90.0), Some(110.0)),
                )],
                fills: &[fill(name(1, 0), 1.0, 100.0)],
                resting: &[
                    stop_rests(STOP, -2.0, 95.0, 0),
                    target_rests(TARGET, -2.0, 105.0, 0),
                    stop_rests(name(1, stop_id(0, 1)), -1.0, 90.0, 1),
                    target_rests(name(1, target_id(0, 1)), -1.0, 110.0, 1),
                ],
                position: 3.0,
                ..NOTHING
            },
            Step {
                resting: &[
                    stop_rests(name(1, stop_id(0, 1)), -1.0, 90.0, 1),
                    target_rests(name(1, target_id(0, 1)), -1.0, 110.0, 1),
                ],
                position: 1.0,
                ..STOPPED
            },
            Step {
                then: bar(100.0, 112.0, 99.0, 111.0),
                fills: &[fill(name(1, target_id(0, 1)), -1.0, 110.0)],
                ended: &[(name(1, stop_id(0, 1)), PARTNER_FILLED)],
                ..NOTHING
            },
        ],
    ),
    case(
        "a position that opens again has only its new exits",
        &[
            BOUGHT,
            STOPPED,
            Step {
                rows: &[Row::Place(
                    0,
                    with_exits(market(1.0), Some(95.0), Some(105.0)),
                )],
                fills: &[fill(name(2, 0), 1.0, 100.0)],
                resting: &[
                    stop_rests(name(2, stop_id(0, 1)), -1.0, 95.0, 2),
                    target_rests(name(2, target_id(0, 1)), -1.0, 105.0, 2),
                ],
                position: 1.0,
                ..NOTHING
            },
            Step {
                then: RISES,
                fills: &[fill(name(2, target_id(0, 1)), -1.0, 105.0)],
                ended: &[(name(2, stop_id(0, 1)), PARTNER_FILLED)],
                ..NOTHING
            },
        ],
    ),
];

/// The ids of stops and targets.
const NAMES: &[Case] = &[
    case(
        "an exit whose id is taken gets the next of its kind",
        &[
            BOUGHT,
            // What replaces a stop or a target keeps its id and has the time of its own row, so the
            // names of the first exits of an order with id 0 are taken in this step.
            Step {
                rows: &[
                    Row::Replace(STOP, STOP_AT_96),
                    Row::Replace(TARGET, closing_limit(-2.0, 106.0)),
                    Row::Place(0, with_exits(market(1.0), Some(90.0), Some(110.0))),
                ],
                fills: &[fill(name(1, 0), 1.0, 100.0)],
                ended: &[(STOP, REPLACED), (TARGET, REPLACED)],
                resting: &[
                    stop_rests(MOVED_STOP, -2.0, 96.0, 0),
                    target_rests(MOVED_TARGET, -2.0, 106.0, 0),
                    stop_rests(name(1, stop_id(0, 2)), -1.0, 90.0, 1),
                    target_rests(name(1, target_id(0, 2)), -1.0, 110.0, 1),
                ],
                position: 3.0,
                ..NOTHING
            },
        ],
    ),
    case(
        "a cancel names an exit by its own id",
        &[
            BOUGHT,
            Step {
                rows: &[
                    Row::Cancel(name(0, stop_id(0, 2))),
                    Row::Cancel(name(1, stop_id(0, 1))),
                ],
                ..HELD
            },
        ],
    ),
];

/// Cases that open a position below zero.
const SHORTS: &[Case] = &[
    case_for(
        Scope::ShortPositions,
        "a sale beyond the position protects what it opened",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Place(
                    0,
                    with_exits(market(-3.0), Some(105.0), Some(95.0)),
                )],
                fills: &[fill(name(1, 0), -3.0, 100.0)],
                ended: &[(STOP, FLAT), (TARGET, FLAT)],
                resting: &[
                    stop_rests(name(1, stop_id(0, 1)), 1.0, 105.0, 1),
                    target_rests(name(1, target_id(0, 1)), 1.0, 95.0, 1),
                ],
                position: -1.0,
                ..NOTHING
            },
            Step {
                then: FALLS,
                fills: &[fill(name(1, target_id(0, 1)), 1.0, 95.0)],
                ended: &[(name(1, stop_id(0, 1)), PARTNER_FILLED)],
                ..NOTHING
            },
        ],
    ),
    case_for(
        Scope::ShortPositions,
        "a sale that only makes the position smaller opens nothing to protect",
        &[
            BOUGHT_WITH_STOP,
            Step {
                rows: &[Row::Place(0, with_exits(market(-0.5), Some(105.0), None))],
                fills: &[fill(name(1, 0), -0.5, 100.0)],
                resting: &[stop_rests(STOP, -1.5, 95.0, 0)],
                position: 1.5,
                ..NOTHING
            },
        ],
    ),
];

/// An order for 2 at 98 with both exits that rests in step 0, and 0.5 of it that fill in step 1.
const ORDERED: Step = Step {
    rows: &[Row::Place(
        0,
        with_exits(resting_limit(2.0, 98.0), Some(95.0), Some(105.0)),
    )],
    resting: &[plain_rests(ENTRY, 2.0, 98.0)],
    ..NOTHING
};
const FIRST_PART: Step = Step {
    then: Then::Fills(&[fill(ENTRY, 0.5, 98.0)]),
    fills: &[fill(ENTRY, 0.5, 98.0)],
    resting: &[
        plain_rests(ENTRY, 1.5, 98.0),
        stop_rests(STOP, -0.5, 95.0, 0),
        target_rests(TARGET, -0.5, 105.0, 0),
    ],
    position: 0.5,
    ..NOTHING
};
/// The rest of the order.
const REST: Then = Then::Fills(&[fill(ENTRY, 1.5, 98.0)]);
const REST_FILLS: &[Fill] = &[fill(ENTRY, 1.5, 98.0)];

/// Orders that fill in parts.
const PARTS: &[Case] = &[
    case_for(
        Scope::PartialFills,
        "the same exits grow with the entry",
        &[
            ORDERED,
            FIRST_PART,
            Step {
                then: REST,
                fills: REST_FILLS,
                ..HELD
            },
            STOPPED,
        ],
    ),
    case_for(
        Scope::PartialFills,
        "an entry cancelled after a part keeps the exits of the part",
        &[
            ORDERED,
            FIRST_PART,
            Step {
                rows: &[Row::Cancel(ENTRY)],
                ended: &[(ENTRY, CANCELLED)],
                resting: &[
                    stop_rests(STOP, -0.5, 95.0, 0),
                    target_rests(TARGET, -0.5, 105.0, 0),
                ],
                position: 0.5,
                ..NOTHING
            },
        ],
    ),
    case_for(
        Scope::PartialFills,
        "a part that fills after the exits ended gets new ones",
        &[
            ORDERED,
            FIRST_PART,
            Step {
                then: Then::Fills(&[fill(STOP, -0.5, 95.0)]),
                fills: &[fill(STOP, -0.5, 95.0)],
                resting: &[plain_rests(ENTRY, 1.5, 98.0)],
                ..STOPPED
            },
            Step {
                then: REST,
                fills: REST_FILLS,
                resting: &[
                    stop_rests(name(0, stop_id(0, 2)), -1.5, 95.0, 0),
                    target_rests(name(0, target_id(0, 2)), -1.5, 105.0, 0),
                ],
                position: 1.5,
                ..NOTHING
            },
        ],
    ),
    case_for(
        Scope::PartialFills,
        "a part that fills after the user cancelled the stop gets none",
        &[
            ORDERED,
            FIRST_PART,
            Step {
                rows: &[Row::Cancel(STOP)],
                ended: &[(STOP, CANCELLED)],
                resting: &[
                    plain_rests(ENTRY, 1.5, 98.0),
                    target_rests(TARGET, -0.5, 105.0, 0),
                ],
                position: 0.5,
                ..NOTHING
            },
            Step {
                then: REST,
                fills: REST_FILLS,
                resting: &[target_rests(TARGET, -2.0, 105.0, 0)],
                ..HELD
            },
        ],
    ),
    case_for(
        Scope::PartialFills,
        "a part that fills after the user cancelled the target gets only a stop",
        &[
            ORDERED,
            FIRST_PART,
            Step {
                rows: &[Row::Cancel(TARGET)],
                ended: &[(TARGET, CANCELLED)],
                resting: &[
                    plain_rests(ENTRY, 1.5, 98.0),
                    stop_rests(STOP, -0.5, 95.0, 0),
                ],
                position: 0.5,
                ..NOTHING
            },
            Step {
                then: REST,
                fills: REST_FILLS,
                resting: &[stop_rests(STOP, -2.0, 95.0, 0)],
                ..HELD
            },
        ],
    ),
    case_for(
        Scope::PartialFills,
        "a moved stop and target grow, and new ones have the last prices",
        &[
            ORDERED,
            FIRST_PART,
            Step {
                rows: &[Row::Replace(
                    STOP,
                    with_exits(closing_stop(-0.5, 96.0), None, Some(103.0)),
                )],
                then: Then::Fills(&[fill(ENTRY, 0.5, 98.0)]),
                fills: &[fill(ENTRY, 0.5, 98.0)],
                ended: &[(STOP, REPLACED)],
                resting: &[
                    plain_rests(ENTRY, 1.0, 98.0),
                    target_rests(TARGET, -1.0, 103.0, 0),
                    stop_rests(name(2, stop_id(0, 1)), -1.0, 96.0, 0),
                ],
                position: 1.0,
                ..NOTHING
            },
            Step {
                then: Then::Fills(&[fill(TARGET, -1.0, 103.0)]),
                fills: &[fill(TARGET, -1.0, 103.0)],
                ended: &[(name(2, stop_id(0, 1)), PARTNER_FILLED)],
                resting: &[plain_rests(ENTRY, 1.0, 98.0)],
                ..NOTHING
            },
            Step {
                then: Then::Fills(&[fill(ENTRY, 1.0, 98.0)]),
                fills: &[fill(ENTRY, 1.0, 98.0)],
                resting: &[
                    stop_rests(name(0, stop_id(0, 2)), -1.0, 96.0, 0),
                    target_rests(name(0, target_id(0, 2)), -1.0, 103.0, 0),
                ],
                position: 1.0,
                ..NOTHING
            },
        ],
    ),
    case_for(
        Scope::PartialFills,
        "a replaced entry sets the exits of what still fills",
        &[
            ORDERED,
            FIRST_PART,
            Step {
                rows: &[Row::Replace(
                    ENTRY,
                    with_exits(resting_limit(1.0, 97.0), Some(90.0), None),
                )],
                then: Then::Fills(&[fill(name(2, 0), 1.0, 97.0)]),
                fills: &[fill(name(2, 0), 1.0, 97.0)],
                ended: &[(ENTRY, REPLACED)],
                resting: &[
                    stop_rests(STOP, -0.5, 95.0, 0),
                    target_rests(TARGET, -0.5, 105.0, 0),
                    stop_rests(name(2, stop_id(0, 1)), -1.0, 90.0, 2),
                ],
                position: 1.5,
                ..NOTHING
            },
        ],
    ),
    case_for(
        Scope::PartialFills,
        "a target that fills in part takes that off its stop",
        &[
            BOUGHT,
            Step {
                then: Then::Fills(&[fill(TARGET, -0.5, 105.0)]),
                fills: &[fill(TARGET, -0.5, 105.0)],
                resting: &[
                    stop_rests(STOP, -1.5, 95.0, 0),
                    target_rests(TARGET, -1.5, 105.0, 0),
                ],
                position: 1.5,
                ..NOTHING
            },
            Step {
                fills: &[fill(STOP, -1.5, 95.0)],
                ..STOPPED
            },
        ],
    ),
    case_for(
        Scope::PartialFills,
        "a stop that fills in part takes that off its target",
        &[
            BOUGHT,
            Step {
                then: Then::Fills(&[fill(STOP, -0.5, 95.0)]),
                fills: &[fill(STOP, -0.5, 95.0)],
                resting: &[
                    stop_rests(STOP, -1.5, 95.0, 0),
                    target_rests(TARGET, -1.5, 105.0, 0),
                ],
                position: 1.5,
                ..NOTHING
            },
            Step {
                fills: &[fill(TARGET, -1.5, 105.0)],
                ..SOLD_AT_TARGET
            },
        ],
    ),
    case_for(
        Scope::PartialFills,
        "parts that fill after a limit order took the place of the stop get none",
        &[
            ORDERED,
            FIRST_PART,
            Step {
                rows: &[Row::Replace(STOP, closing_limit(-0.5, 103.0))],
                then: REST,
                fills: REST_FILLS,
                ended: &[(STOP, REPLACED)],
                resting: &[
                    target_rests(TARGET, -2.0, 105.0, 0),
                    limit_rests(name(2, stop_id(0, 1)), -0.5, 103.0, 0),
                ],
                position: 2.0,
                ..NOTHING
            },
        ],
    ),
    case_for(
        Scope::PartialFills,
        "a sale at the market that fills in parts goes on beside a smaller stop",
        &[
            BOUGHT,
            Step {
                rows: &[Row::Replace(STOP, closing_stop(-0.5, 95.0))],
                ended: &[(STOP, REPLACED)],
                resting: &[
                    target_rests(TARGET, -2.0, 105.0, 0),
                    stop_rests(MOVED_STOP, -0.5, 95.0, 0),
                ],
                ..HELD
            },
            Step {
                rows: &[Row::Replace(TARGET, closing_market(-2.0))],
                then: Then::Fills(&[fill(name(2, target_id(0, 1)), -1.0, 100.0)]),
                fills: &[fill(name(2, target_id(0, 1)), -1.0, 100.0)],
                ended: &[(TARGET, REPLACED)],
                resting: &[
                    stop_rests(MOVED_STOP, -0.5, 95.0, 0),
                    Resting {
                        limit: None,
                        ..limit_rests(name(2, target_id(0, 1)), -1.0, 0.0, 0)
                    },
                ],
                position: 1.0,
                ..NOTHING
            },
        ],
    ),
];
