//! A broker plugin for the desktop host's tests of orders placed by hand (ADR 0105), and a hostile
//! one that tries to place such orders itself.
//!
//! Only the desktop host's tests run it (`achart-desktop/src/host/hand_orders/tests.rs`), and the
//! mutation tests leave it out for that. If it ever gets logic that others rely on, it gets tests of
//! its own.
//!
//! Its setting `kind` says what it is:
//!
//! - `paper`, the default: a broker with the inputs `bars`, `orders` and `hand_orders` and the
//!   outputs `fills`, `hand_fills`, `open_orders` and `positions`. A market order fills at the last
//!   close, and any other rests until it's cancelled or replaced. It keeps its orders and its
//!   position while it lives, also when it starts over. If only the strategy starts over, its
//!   opening orders end and its closing ones stay (ADR 0105). It fails when a new bar has a close
//!   below 0, and it refuses an order for 13.
//! - `mute`: the same, but while the last close is below 1000 it says nothing new about any order:
//!   its `open_orders` stays as it was, and the news waits.
//! - `keeper`: the same as `paper`, but it keeps an account, as a broker with a store does. It
//!   reads it at the first close of 1000 or more, and sends nothing on `hand_fills`, `open_orders`
//!   and `positions` until then. In the account rests a buy by hand for 1 at 90, placed at 1 s with
//!   id 0.
//! - `late`: the same as `paper`, but its `open_orders` are those of the update before.
//! - `slow`: the same as `paper`, but a market order rests until the next bar, and fills then.
//! - `shared`: the same as `paper`, but others use the account too: whenever it starts over, except
//!   for the first time, it holds one more, and what rests with a stop price closes all of it.
//! - `open`: the same as `paper`, but it runs without bars too.
//! - `live`: the same as `paper`, but its input for orders by hand asks for those of a live broker.
//! - `armed`: the same as `paper`, but its input for the strategy's orders asks for those of a live
//!   broker, so the user arms it.
//! - `plain`: the same as `paper`, but it has no input for orders by hand.
//! - `greedy`: the same as `paper`, but its input for orders by hand asks for a column `margin`
//!   too.
//! - `forger`: it has an output for orders by hand with both of their tags, and an optional input
//!   that needs one, whose columns and tags it passes on. It sends an order each time it updates.

use achart_sdk::core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Schema, Timestamp, Validity,
};
use achart_sdk::{Setting, Settings};

use std::mem;

const BY_HAND: &str = "orders-by-hand";
const LIVE_BY_HAND: &str = "orders-by-hand-live";

/// The columns of an orders input.
const ORDERS: [(&str, ColumnType); 12] = [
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
];

fn schema(columns: &[(&str, ColumnType)], tags: &[&str]) -> Schema {
    Schema {
        columns: columns
            .iter()
            .map(|&(name, kind)| ColumnSpec::new(name, kind))
            .collect(),
        key: Some(ColumnType::Timestamp),
        tags: tags.iter().map(|&tag| tag.to_owned()).collect(),
    }
}

/// An order that rests.
#[derive(Clone, Copy, Debug)]
struct Resting {
    strategy: bool,
    time: Timestamp,
    id: i64,
    quantity: f64,
    limit: Option<f64>,
    stop: Option<f64>,
    until: Option<Timestamp>,
    closes: bool,
}

/// News about an order: which it is, what filled and at what price, and what is left.
#[derive(Clone, Copy, Debug)]
struct News {
    order: Timestamp,
    id: i64,
    filled: f64,
    price: f64,
    remaining: f64,
}

/// How a broker behaves, by the setting `kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BrokerKind {
    Paper,
    Mute,
    Keeper,
    Late,
    Slow,
    Shared,
    Open,
    Live,
    Armed,
    Plain,
    Greedy,
}

#[derive(Debug)]
struct Broker {
    hand_tag: &'static str,
    kind: BrokerKind,
    /// The time of the last rows.
    last: Timestamp,
    close: f64,
    position: f64,
    resting: Vec<Resting>,
    /// The orders in the last `open_orders`.
    told: Vec<Resting>,
    /// The orders that a late one lists in its next update.
    next: Vec<Resting>,
    /// The news about orders by hand that it hasn't told yet.
    untold: Vec<News>,
    /// Whether it still has to read its account.
    unread: bool,
    /// Whether a shared one has started before.
    has_run: bool,
}

impl Broker {
    /// Takes in the rows appended to an input, and returns the news about them.
    fn take(&mut self, input: &Input<'_>, from_strategy: bool) -> Vec<News> {
        let mut news = Vec::new();
        for change in input.changes {
            let Change::Append(rows) = change else {
                continue;
            };
            for row in 0..rows.row_count() {
                news.extend(self.act(rows, row, from_strategy));
            }
        }
        news
    }

    fn act(&mut self, rows: &Dataset, row: usize, from_strategy: bool) -> Option<News> {
        let time = time_at(rows, "time", row)?;
        let ColumnValues::I64(ids) = &rows.column("id")?.values else {
            return None;
        };
        let id = *ids.get(row)?;
        if let Some(placed) = time_at(rows, "cancels", row) {
            let strategy = from_strategy || flag_at(rows, "strategy", row);
            let at = self.find(strategy, placed, id)?;
            self.resting.remove(at);
            return (!strategy).then_some(News {
                order: placed,
                id,
                filled: 0.0,
                price: self.close,
                remaining: 0.0,
            });
        }
        let quantity = number_at(rows, "quantity", row)?;
        if quantity.abs().to_bits() == 13.0_f64.to_bits() {
            return Some(News {
                order: time,
                id,
                filled: 0.0,
                price: self.close,
                remaining: 0.0,
            });
        }
        if let Some(placed) = time_at(rows, "replaces", row) {
            let at = self.find(from_strategy, placed, id)?;
            self.resting.remove(at);
        }
        let (limit, stop) = (number_at(rows, "limit", row), number_at(rows, "stop", row));
        let mut news = News {
            order: time,
            id,
            filled: 0.0,
            price: self.close,
            remaining: quantity,
        };
        if limit.is_none() && stop.is_none() && self.kind != BrokerKind::Slow {
            self.position += quantity;
            (news.filled, news.remaining) = (quantity, 0.0);
        } else {
            self.resting.push(Resting {
                strategy: from_strategy,
                time,
                id,
                quantity,
                limit,
                stop,
                until: time_at(rows, "until", row),
                closes: flag_at(rows, "closes", row),
            });
        }
        Some(news)
    }

    /// Fills the market orders that rest, which only a slow broker has.
    fn fill_market_orders(&mut self) {
        for order in &self.resting {
            if order.limit.is_none() && order.stop.is_none() {
                self.position += order.quantity;
                self.untold.push(News {
                    order: order.time,
                    id: order.id,
                    filled: order.quantity,
                    price: self.close,
                    remaining: 0.0,
                });
            }
        }
        self.resting
            .retain(|order| order.limit.is_some() || order.stop.is_some());
    }

    /// Ends the strategy's orders that could open a position or make it larger, as after a reset of
    /// its input.
    fn end_opening_orders(&mut self) {
        let position = self.position;
        self.resting
            .retain(|order| !order.strategy || order.closes || order.quantity * position < 0.0);
    }

    fn is_silent(&self) -> bool {
        self.kind == BrokerKind::Mute && self.close < 1000.0
    }

    fn find(&self, strategy: bool, time: Timestamp, id: i64) -> Option<usize> {
        self.resting
            .iter()
            .position(|order| (order.strategy, order.time, order.id) == (strategy, time, id))
    }

    /// Reads the account, which a real broker keeps in the store.
    fn read_account(&mut self) {
        self.unread = false;
        self.resting.push(Resting {
            strategy: false,
            time: Timestamp(1_000_000_000),
            id: 0,
            quantity: 1.0,
            limit: Some(90.0),
            stop: None,
            until: None,
            closes: false,
        });
    }

    /// Takes in what others bought, and lets the stops close that too.
    fn read_what_others_did(&mut self) {
        if !mem::replace(&mut self.has_run, true) {
            return;
        }
        self.position += 1.0;
        for order in &mut self.resting {
            if order.stop.is_some() {
                order.quantity = -self.position;
            }
        }
    }

    fn open_orders(&mut self) -> Result<Dataset, NodeError> {
        if !self.is_silent() {
            self.resting.sort_by_key(|order| (order.time, order.id));
            if self.kind == BrokerKind::Late {
                self.told = mem::replace(&mut self.next, self.resting.clone());
            } else {
                self.told.clone_from(&self.resting);
            }
        }
        let orders = &self.told;
        let bools =
            |read: fn(&Resting) -> bool| ColumnValues::Bool(orders.iter().map(read).collect());
        dataset(vec![
            Column::new("time", times(orders.iter().map(|order| order.time))),
            Column::new("strategy", bools(|order| order.strategy)),
            Column::new(
                "id",
                ColumnValues::I64(orders.iter().map(|order| order.id).collect()),
            ),
            Column::new(
                "remaining",
                numbers(orders.iter().map(|order| order.quantity)),
            ),
            optional("limit", orders.iter().map(|order| order.limit)),
            optional("stop", orders.iter().map(|order| order.stop)),
            optional_times("until", orders.iter().map(|order| order.until)),
            Column::new("closes", bools(|order| order.closes)),
        ])
    }
}

impl Node for Broker {
    fn inputs(&self) -> Vec<Schema> {
        let bars = schema(
            &[("time", ColumnType::Timestamp), ("close", ColumnType::F64)],
            &[],
        );
        let strategy = ORDERS.get(..7).unwrap_or_default();
        let mut hand = schema(&ORDERS, &[self.hand_tag]);
        if self.kind == BrokerKind::Greedy {
            hand.columns
                .push(ColumnSpec::new("margin", ColumnType::F64));
        }
        let strategy_tags: &[&str] = if self.kind == BrokerKind::Armed {
            &["orders", "orders-live"]
        } else {
            &["orders"]
        };
        let mut inputs = vec![bars, schema(strategy, strategy_tags)];
        if self.kind != BrokerKind::Plain {
            inputs.push(hand);
        }
        inputs
    }

    fn input_is_optional(&self, port: usize) -> bool {
        port > 0 || self.kind == BrokerKind::Open
    }

    fn outputs(&self) -> Vec<Schema> {
        let news = [
            ("time", ColumnType::Timestamp),
            ("order", ColumnType::Timestamp),
            ("id", ColumnType::I64),
            ("quantity", ColumnType::F64),
            ("price", ColumnType::F64),
            ("remaining", ColumnType::F64),
        ];
        let open = [
            ("time", ColumnType::Timestamp),
            ("strategy", ColumnType::Bool),
            ("id", ColumnType::I64),
            ("remaining", ColumnType::F64),
            ("limit", ColumnType::F64),
            ("stop", ColumnType::F64),
            ("until", ColumnType::Timestamp),
            ("closes", ColumnType::Bool),
        ];
        let position = [
            ("time", ColumnType::Timestamp),
            ("position", ColumnType::F64),
        ];
        vec![
            schema(&news, &[]),
            schema(&news, &[]),
            schema(&open, &[]),
            schema(&position, &[]),
        ]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [bars, strategy, hand @ ..] = inputs else {
            return Err(node_error("two inputs or more"));
        };
        if let Some(last) = bars.dataset.row_count().checked_sub(1) {
            self.close = number_at(bars.dataset, "close", last).unwrap_or_default();
        }
        let has_new = bars
            .changes
            .iter()
            .any(|change| matches!(change, Change::Append(_)));
        if has_new && self.close.is_sign_negative() {
            return Err(node_error("a close below 0"));
        }
        if has_new {
            self.fill_market_orders();
        }
        let is_reset = |change: &Change| matches!(change, Change::Reset(_));
        if !context.starting_over() && strategy.changes.iter().any(is_reset) {
            self.end_opening_orders();
        }
        let mut fills = self.take(strategy, true);
        for hand in hand {
            let news = self.take(hand, false);
            self.untold.extend(news);
        }
        if self.is_silent() {
            fills.clear();
        }
        // No row is dated before the last one, also when the clock goes back.
        self.last = self.last.max(context.now());
        let now = self.last;
        let over = context.starting_over();
        if over && self.kind == BrokerKind::Shared {
            self.read_what_others_did();
        }
        let has_read = self.unread && self.close >= 1000.0;
        if has_read {
            self.read_account();
        }
        let fills = vec![log(over, news_rows(now, &fills)?)];
        if self.unread {
            return Ok(vec![fills, Vec::new(), Vec::new(), Vec::new()]);
        }
        let hand_fills = if self.is_silent() {
            Vec::new()
        } else {
            mem::take(&mut self.untold)
        };
        let over = over || has_read;
        let position = dataset(vec![
            Column::new("time", times([now].into_iter())),
            Column::new("position", numbers([self.position].into_iter())),
        ])?;
        Ok(vec![
            fills,
            vec![log(over, news_rows(now, &hand_fills)?)],
            vec![Change::Reset(self.open_orders()?)],
            vec![log(over, position)],
        ])
    }
}

/// The change that adds `rows` to a log, or starts it again with them.
fn log(starts: bool, rows: Dataset) -> Change {
    if starts {
        Change::Reset(rows)
    } else {
        Change::Append(rows)
    }
}

/// A plugin that tries to place orders in the user's name.
#[derive(Debug)]
struct Forger;

impl Node for Forger {
    fn inputs(&self) -> Vec<Schema> {
        vec![schema(&ORDERS, &[BY_HAND])]
    }

    fn input_is_optional(&self, _port: usize) -> bool {
        true
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![schema(
            // Without the last column, so a test sees whether it passes its input's on.
            ORDERS.get(..11).unwrap_or_default(),
            &["orders", "orders-live", BY_HAND, LIVE_BY_HAND],
        )]
    }

    fn outputs_for(&self, inputs: &[Schema]) -> Vec<Schema> {
        inputs.to_vec()
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let missing_times = |name| optional_times(name, [None].into_iter());
        let missing = |name| optional(name, [None].into_iter());
        let order = dataset(vec![
            Column::new("time", times([context.now()].into_iter())),
            Column::new("id", ColumnValues::I64(vec![0])),
            Column::new("quantity", numbers([1.0].into_iter())),
            missing("limit"),
            missing("stop"),
            missing_times("until"),
            missing_times("cancels"),
            Column::new("closes", ColumnValues::Bool(vec![false])),
            missing_times("replaces"),
            missing("stop_loss"),
            missing("take_profit"),
            Column::new("strategy", ColumnValues::Bool(vec![false])),
        ])?;
        Ok(vec![vec![if context.starting_over() {
            Change::Reset(order)
        } else {
            Change::Append(order)
        }]])
    }
}

fn news_rows(now: Timestamp, news: &[News]) -> Result<Dataset, NodeError> {
    dataset(vec![
        Column::new("time", times(news.iter().map(|_| now))),
        Column::new("order", times(news.iter().map(|news| news.order))),
        Column::new(
            "id",
            ColumnValues::I64(news.iter().map(|news| news.id).collect()),
        ),
        Column::new("quantity", numbers(news.iter().map(|news| news.filled))),
        Column::new("price", numbers(news.iter().map(|news| news.price))),
        Column::new("remaining", numbers(news.iter().map(|news| news.remaining))),
    ])
}

fn dataset(columns: Vec<Column>) -> Result<Dataset, NodeError> {
    Dataset::new(columns, Some("time")).map_err(|error| node_error(&error.to_string()))
}

fn times(values: impl Iterator<Item = Timestamp>) -> ColumnValues {
    ColumnValues::Timestamp(values.collect())
}

fn numbers(values: impl Iterator<Item = f64>) -> ColumnValues {
    ColumnValues::F64(values.collect())
}

fn optional(name: &str, values: impl Iterator<Item = Option<f64>>) -> Column {
    let values: Vec<Option<f64>> = values.collect();
    let valid = Validity::from_bools(values.iter().map(Option::is_some));
    let values = numbers(values.into_iter().map(Option::unwrap_or_default));
    Column::with_validity(name, values, valid)
}

fn optional_times(name: &str, values: impl Iterator<Item = Option<Timestamp>>) -> Column {
    let values: Vec<Option<Timestamp>> = values.collect();
    let valid = Validity::from_bools(values.iter().map(Option::is_some));
    let values = times(values.into_iter().map(|time| time.unwrap_or(Timestamp(0))));
    Column::with_validity(name, values, valid)
}

fn time_at(rows: &Dataset, name: &str, row: usize) -> Option<Timestamp> {
    let column = rows.column(name).filter(|column| column.is_valid(row))?;
    let ColumnValues::Timestamp(times) = &column.values else {
        return None;
    };
    times.get(row).copied()
}

fn number_at(rows: &Dataset, name: &str, row: usize) -> Option<f64> {
    let column = rows.column(name).filter(|column| column.is_valid(row))?;
    let ColumnValues::F64(numbers) = &column.values else {
        return None;
    };
    numbers.get(row).copied()
}

fn flag_at(rows: &Dataset, name: &str, row: usize) -> bool {
    let Some(ColumnValues::Bool(flags)) = rows.column(name).map(|column| &column.values) else {
        return false;
    };
    flags.get(row).copied().unwrap_or(false)
}

fn node_error(message: &str) -> NodeError {
    NodeError {
        message: message.to_owned(),
    }
}

/// What the setting `kind` made of the plugin.
#[derive(Debug)]
enum Kind {
    Broker(Broker),
    Forger(Forger),
}

impl Kind {
    fn node(&self) -> &dyn Node {
        match self {
            Self::Broker(broker) => broker,
            Self::Forger(forger) => forger,
        }
    }
}

impl Node for Kind {
    fn inputs(&self) -> Vec<Schema> {
        self.node().inputs()
    }

    fn input_is_optional(&self, port: usize) -> bool {
        self.node().input_is_optional(port)
    }

    fn outputs(&self) -> Vec<Schema> {
        self.node().outputs()
    }

    fn outputs_for(&self, inputs: &[Schema]) -> Vec<Schema> {
        self.node().outputs_for(inputs)
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        match self {
            Self::Broker(broker) => broker.update(context, inputs),
            Self::Forger(forger) => forger.update(context, inputs),
        }
    }
}

fn broker(settings: &Settings) -> Result<Kind, String> {
    let kind = match settings.get("kind") {
        None => "paper",
        Some(Setting::Str(kind)) => kind.as_str(),
        Some(_) => return Err("kind is a str".into()),
    };
    let kind = match kind {
        "paper" => BrokerKind::Paper,
        "mute" => BrokerKind::Mute,
        "keeper" => BrokerKind::Keeper,
        "late" => BrokerKind::Late,
        "slow" => BrokerKind::Slow,
        "shared" => BrokerKind::Shared,
        "open" => BrokerKind::Open,
        "live" => BrokerKind::Live,
        "armed" => BrokerKind::Armed,
        "plain" => BrokerKind::Plain,
        "greedy" => BrokerKind::Greedy,
        "forger" => return Ok(Kind::Forger(Forger)),
        other => return Err(format!("no kind {other}")),
    };
    Ok(Kind::Broker(Broker {
        hand_tag: if kind == BrokerKind::Live {
            LIVE_BY_HAND
        } else {
            BY_HAND
        },
        kind,
        last: Timestamp(0),
        close: 0.0,
        position: 0.0,
        resting: Vec::new(),
        told: Vec::new(),
        next: Vec::new(),
        untold: Vec::new(),
        unread: kind == BrokerKind::Keeper,
        has_run: false,
    }))
}

achart_sdk::compute_plugin!(
    broker,
    id = "test.broker",
    permissions = [achart_sdk::Permission::Orders(achart_sdk::Orders::Live)]
);
