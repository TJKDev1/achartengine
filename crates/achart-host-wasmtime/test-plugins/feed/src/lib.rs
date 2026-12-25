//! A source plugin for the desktop host's tests of price feeds (ADR 0107).
//!
//! Only `achart-desktop/src/host/feeds/tests.rs` runs it.
//!
//! With the setting `url` it connects there when it's built, reports how the connection stands, and
//! makes a bar of each price the server sends, at the times 0, 1, 2 and so on. The price is the
//! close, and the bar opens 0.5 below it, with its high 2 above and its low 1 below. After the
//! connection closes it connects again. Some messages do something else: `trap` and `spin` do what
//! they say, and `fail` fails the update. Without `url` it makes no bars and has no connection.
//!
//! - `fails` says where it fails: `init` when it's built, `first` in its first update, and `trap`
//!   traps there.
//! - `claim` is a name that it claims in its store. The output `state` says whether it holds it.
//! - With `tradable` it has the output `market` of ADR 0107, for the market in the setting
//!   `market`.
//! - With `reads` it takes an input, so it is no source.
//! - With `reports` it reports when it's built that its command `pause` is on, and in its first
//!   update that the command is hidden. It fails if the host refuses either.
//!
//! The output `state` counts the updates too, and has one row, for the latest.
//! In its first update it stores something, whose answer wakes it once more. It fails if it can't.

use achart_sdk::commands::{Command, CommandFlags, Commands};
use achart_sdk::core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Schema, StrValues, Timestamp, Validity,
};
use achart_sdk::host::source::{ConnectionState, set_connection_state};
use achart_sdk::host::{HostError, SocketEvent, Token, command, net, storage};
use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
use achart_sdk::{Permission, Settings};

const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
    "Feed",
    &[
        Field::text("url", "Server", "").local(),
        Field::text("market", "Market", "none").not_local(),
        Field::text("claim", "Claim", "").not_local(),
        Field::text("fails", "Fails", "").not_local(),
        Field::bool("tradable", "Tradable", false),
        Field::bool("reads", "Reads", false),
        Field::bool("reports", "Reports", false),
    ],
)]);

const COMMANDS: Commands = Commands {
    commands: &[Command::new("pause", "Pause the feed").with_flags(CommandFlags::TOGGLE)],
    keybindings: &[],
    menu: &[],
};

#[derive(Debug)]
struct Feed {
    url: String,
    market: Option<String>,
    fails: String,
    reads: bool,
    reports: bool,
    socket: Option<net::Connection>,
    claim: Option<Token<bool>>,
    holds: bool,
    stored: Option<Token<()>>,
    updates: i64,
    times: Vec<Timestamp>,
    prices: Vec<f64>,
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "it is the function that `map_err` takes"
)]
fn failed(error: HostError) -> NodeError {
    said(&error.message)
}

fn said(message: &str) -> NodeError {
    NodeError {
        message: message.into(),
    }
}

#[expect(clippy::panic, reason = "a test tells the source to trap")]
fn stop_here() -> ! {
    panic!("trapped")
}

fn dataset(columns: Vec<Column>) -> Result<Dataset, NodeError> {
    Dataset::new(columns, Some("time")).map_err(|error| said(&error.to_string()))
}

fn schema(columns: &[(&str, ColumnType)]) -> Schema {
    Schema {
        columns: columns
            .iter()
            .map(|&(name, kind)| ColumnSpec::new(name, kind))
            .collect(),
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

impl Feed {
    fn connect(&mut self) -> Result<(), HostError> {
        set_connection_state(ConnectionState::Connecting)?;
        self.socket = Some(net::connect(&self.url, &[])?);
        Ok(())
    }

    /// Reads what the server sent, and opens a closed connection again.
    #[expect(clippy::empty_loop, reason = "a test tells the source to spin")]
    fn listen(&mut self) -> Result<(), NodeError> {
        let mut is_closed = false;
        while let Some(event) = self.socket.as_mut().and_then(net::Connection::next_event) {
            match event {
                Ok(SocketEvent::Opened { .. }) => {
                    set_connection_state(ConnectionState::Connected).map_err(failed)?;
                }
                Ok(SocketEvent::Text(text)) => match text.as_str() {
                    "trap" => stop_here(),
                    "spin" => loop {},
                    "fail" => return Err(said("the server said so")),
                    price => {
                        // Several can come in one step, and each bar needs a time of its own.
                        let count = i64::try_from(self.times.len()).unwrap_or(i64::MAX);
                        self.times.push(Timestamp(count));
                        self.prices.push(price.parse().unwrap_or(f64::NAN));
                    }
                },
                Ok(SocketEvent::Closed { .. }) | Err(_) => is_closed = true,
                Ok(SocketEvent::Binary(_) | SocketEvent::ServerEvent { .. }) => {}
            }
        }
        if is_closed {
            self.connect().map_err(failed)?;
        }
        Ok(())
    }

    fn bars(&self, from: usize) -> Result<Dataset, NodeError> {
        let times = self.times.get(from..).unwrap_or_default().to_vec();
        let prices = self.prices.get(from..).unwrap_or_default().to_vec();
        let price = |name, above: f64| {
            let prices = prices.iter().map(|close| close + above);
            Column::new(name, ColumnValues::F64(prices.collect()))
        };
        dataset(vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            price("open", -0.5),
            price("high", 2.0),
            price("low", -1.0),
            price("close", 0.0),
        ])
    }

    fn state(&self, now: Timestamp) -> Result<Dataset, NodeError> {
        dataset(vec![
            Column::new("time", ColumnValues::Timestamp(vec![now])),
            Column::new("holds", ColumnValues::Bool(vec![self.holds])),
            Column::new("updates", ColumnValues::I64(vec![self.updates])),
        ])
    }
}

fn market_row(now: Timestamp, market: &str) -> Result<Dataset, NodeError> {
    let texts = |name: &str, text: &str| {
        let values = StrValues::from_strs([text]).unwrap_or_default();
        Column::new(name, ColumnValues::Str(values))
    };
    let number = |name: &str| {
        let none = Validity::from_bools([false]);
        Column::with_validity(name, ColumnValues::F64(vec![0.0]), none)
    };
    let (base, quote) = market.split_once('/').unwrap_or((market, ""));
    dataset(vec![
        Column::new("time", ColumnValues::Timestamp(vec![now])),
        texts("market", market),
        texts("base", base),
        texts("quote", quote),
        number("size_step"),
        number("price_step"),
        number("min_size"),
        number("min_value"),
        Column::with_validity(
            "exits",
            ColumnValues::I64(vec![0]),
            Validity::from_bools([false]),
        ),
        Column::with_validity(
            "complete_to",
            ColumnValues::Timestamp(vec![now]),
            Validity::from_bools([false]),
        ),
    ])
}

impl Node for Feed {
    fn inputs(&self) -> Vec<Schema> {
        let bars = schema(&[("time", ColumnType::Timestamp), ("close", ColumnType::F64)]);
        self.reads.then_some(bars).into_iter().collect()
    }

    fn outputs(&self) -> Vec<Schema> {
        let price = |name| (name, ColumnType::F64);
        let time = ("time", ColumnType::Timestamp);
        let state = schema(&[
            time,
            ("holds", ColumnType::Bool),
            ("updates", ColumnType::I64),
        ]);
        let bars = schema(&[
            time,
            price("open"),
            price("high"),
            price("low"),
            price("close"),
        ]);
        let market = schema(&[
            time,
            ("market", ColumnType::Str),
            ("base", ColumnType::Str),
            ("quote", ColumnType::Str),
            price("size_step"),
            price("price_step"),
            price("min_size"),
            price("min_value"),
            ("exits", ColumnType::I64),
            ("complete_to", ColumnType::Timestamp),
        ]);
        let market = self.market.is_some().then_some(market);
        // The bars don't come first, so the host has to look for them.
        [state, bars].into_iter().chain(market).collect()
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        match self.fails.as_str() {
            "first" => return Err(said("the first update")),
            "trap" => stop_here(),
            _ => {}
        }
        let now = context.now();
        self.updates += 1;
        if self.updates == 1 {
            if self.reports {
                let hidden = command::Availability::Hidden;
                command::set_availability("pause", hidden).map_err(failed)?;
            }
            self.stored = Some(storage::set("started", &now.0.to_le_bytes()).map_err(failed)?);
        }
        if let Some(stored) = self.stored.as_mut().and_then(Token::take) {
            stored.map_err(failed)?;
        }
        if let Some(answer) = self.claim.as_mut().and_then(Token::take) {
            self.holds = answer.map_err(failed)?;
        }
        let from = self.times.len();
        self.listen()?;
        let bars = if context.starting_over() {
            vec![Change::Reset(self.bars(0)?)]
        } else if self.times.len() == from {
            Vec::new()
        } else {
            vec![Change::Append(self.bars(from)?)]
        };
        let mut outputs = vec![vec![Change::Reset(self.state(now)?)], bars];
        if let Some(market) = &self.market {
            outputs.push(vec![Change::Reset(market_row(now, market)?)]);
        }
        Ok(outputs)
    }
}

fn feed(settings: &Settings) -> Result<Feed, String> {
    let fails = settings.str("fails")?.to_owned();
    if fails == "init" {
        return Err("the start".into());
    }
    let claim = match settings.str("claim")? {
        "" => None,
        name => Some(storage::claim(name).map_err(|error| error.message)?),
    };
    let market = settings.str("market")?.to_owned();
    let mut feed = Feed {
        url: settings.str("url")?.to_owned(),
        market: settings.bool("tradable")?.then_some(market),
        fails,
        reads: settings.bool("reads")?,
        reports: settings.bool("reports")?,
        socket: None,
        claim,
        holds: false,
        stored: None,
        updates: 0,
        times: Vec::new(),
        prices: Vec::new(),
    };
    if feed.reports {
        command::set_state("pause", true).map_err(|error| error.message)?;
    }
    if !feed.url.is_empty() {
        feed.connect().map_err(|error| error.message)?;
    }
    Ok(feed)
}

achart_sdk::compute_plugin!(
    feed,
    id = "test.feed",
    settings = SETTINGS,
    commands = COMMANDS,
    permissions = [
        Permission::Storage,
        Permission::Net(&["feed.example.com"]),
        Permission::UserHosts,
    ]
);
