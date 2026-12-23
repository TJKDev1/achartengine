//! A source plugin for the hosts' tests, which quotes entries outside the graph (ADR 0102).
//!
//! Its node outputs nothing and its catalog lists nothing. Its setting `mode` picks how it
//! quotes:
//!
//! - `table`: from its settings, without a network. In every update it reports each entry of the
//!   set again with the update's time, at the price in the setting `price`, up 1 since the day
//!   before. Some ids do something else: `gone` is unknown, `keyed` is refused, `silent` gets no
//!   answer, `other` is answered under another id, `drop` gives up the entries, `loud` fails with
//!   an error of 2 MiB, and `trap`, `spin`, `hoard` (memory) and `fail` do what they say.
//!   When it's built, it stores `quotes`.
//! - `online`: over one WebSocket to the setting `url`. It sends `+` and an id for each entry
//!   that comes into the set and `-` and an id for each that leaves it. The server answers with
//!   messages of an id, a space and a price. A second after the connection closes, it connects
//!   again and subscribes to the whole set.
//!
//! It asks for `user-hosts`, so a test can grant it a server on `127.0.0.1`.

use std::collections::BTreeSet;

use achart_sdk::core::{
    Change, Context, Input, Licence, LicenceRule, Node, NodeError, Schema, Timestamp,
};
use achart_sdk::host::net::{self, Connection};
use achart_sdk::host::source::{ConnectionState, set_connection_state};
use achart_sdk::host::{HostError, SocketEvent, storage};
use achart_sdk::quotes::{
    self, EntryAnswer, Quote, QuoteAnswer, QuoteChange, QuoteSince, QuotedEntries,
};
use achart_sdk::services::{Provided, Services};
use achart_sdk::settings_schema::{Choice, Field, Group, SettingsSchema};
use achart_sdk::{Settings, catalog};

const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
    "Market",
    &[
        Field::choice(
            "mode",
            "Mode",
            "table",
            &[
                Choice {
                    value: "table",
                    label: "Table",
                },
                Choice {
                    value: "online",
                    label: "Online",
                },
            ],
        )
        .not_local(),
        Field::int("price", "Price", 100, 1..=1_000_000, 1),
        Field::text("url", "Server", "wss://quotes.example.com/").local(),
    ],
)]);

const SERVICES: Services = Services {
    provides: &[
        Provided {
            name: catalog::SERVICE,
            version: catalog::VERSION,
        },
        Provided {
            name: quotes::SERVICE,
            version: quotes::VERSION,
        },
    ],
    needs: &[],
};

/// What the online server's licence allows.
const FEED_LICENCE: Licence = Licence {
    export: LicenceRule::Allowed,
    redistribute: LicenceRule::Forbidden,
};

/// How long a closed connection waits before the next, in nanoseconds.
const RECONNECT_AFTER: i64 = 1_000_000_000;

/// The source's node, and its catalog, which lists nothing.
#[derive(Debug)]
struct Empty;

impl Node for Empty {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(Vec::new())
    }
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "`compute_plugin!` takes functions that can refuse the settings"
)]
fn empty(_settings: &Settings) -> Result<Empty, String> {
    Ok(Empty)
}

/// The quotes instance.
#[derive(Debug)]
struct Prices {
    entries: Option<QuotedEntries>,
    /// The newest set.
    asked: BTreeSet<String>,
    source: Source,
}

#[derive(Debug)]
enum Source {
    Table { price: f64 },
    Online(Feed),
}

fn prices(settings: &Settings) -> Result<Prices, String> {
    let text = |name| settings.str(name).map_err(|error| error.to_string());
    let source = if text("mode")? == "online" {
        Source::Online(Feed::connect(text("url")?)?)
    } else {
        let _stored = storage::set("quotes", b"built");
        let price = settings.int("price").map_err(|error| error.to_string())?;
        Source::Table {
            price: f64::from(i32::try_from(price).map_err(|error| error.to_string())?),
        }
    };
    Ok(Prices {
        // Natively there's no host, so the instance runs without entries.
        entries: quotes::entries().ok(),
        asked: BTreeSet::new(),
        source,
    })
}

impl Node for Prices {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let newest = self.entries.as_mut().and_then(QuotedEntries::newest);
        let before = self.asked.clone();
        if let Some(ids) = newest {
            self.asked = ids.map_err(node_error)?.into_iter().collect();
        }
        match &mut self.source {
            Source::Table { price } => {
                if self.asked.contains("drop") {
                    self.entries = None;
                }
                let price = *price;
                let answers: Vec<EntryAnswer> = self
                    .asked
                    .iter()
                    .filter_map(|id| from_table(id, price, context.now()).transpose())
                    .collect::<Result<_, _>>()?;
                quotes::report(Licence::default(), &answers).map_err(node_error)?;
            }
            Source::Online(feed) => feed.follow(&before, &self.asked, context.now())?,
        }
        Ok(Vec::new())
    }
}

/// The table's answer for `id`, or `None` for an entry it stays silent about.
fn from_table(id: &str, price: f64, now: Timestamp) -> Result<Option<EntryAnswer>, NodeError> {
    let answer = match id {
        "silent" | "drop" => return Ok(None),
        "gone" => QuoteAnswer::Unknown,
        "keyed" => QuoteAnswer::Refused {
            message: "needs a key".into(),
        },
        _ => {
            misbehave(id)?;
            QuoteAnswer::Quote(quote(price, Some(now)))
        }
    };
    let named = if id == "other" { "nobody asked" } else { id };
    Ok(Some(EntryAnswer::new(named, answer)))
}

/// Does what the ids `trap`, `spin`, `hoard`, `loud` and `fail` say.
fn misbehave(id: &str) -> Result<(), NodeError> {
    match id {
        "trap" => trap(),
        "hoard" => {
            // 1 GiB on wasm32, more than a host gives a plugin.
            std::hint::black_box(vec![1_u8; usize::MAX / 4]);
            Ok(())
        }
        "spin" => loop {
            std::hint::black_box(());
        },
        "loud" => Err(NodeError {
            message: "é".repeat(1 << 20),
        }),
        "fail" => Err(NodeError {
            message: "the entry asks for an error".into(),
        }),
        _ => Ok(()),
    }
}

#[expect(clippy::panic, reason = "the tests need an instance that traps")]
fn trap() -> ! {
    panic!("the entry asks for a trap");
}

fn quote(price: f64, traded_at: Option<Timestamp>) -> Quote {
    Quote {
        price,
        decimals: 2,
        change: Some(QuoteChange {
            amount: 1.0,
            since: QuoteSince::DayBefore,
        }),
        traded_at,
    }
}

/// The online server's connection.
#[derive(Debug)]
struct Feed {
    url: String,
    /// The connection, or `None` while it waits to connect again.
    connection: Option<Connection>,
    /// Whether the connection has opened, so it takes messages.
    open: bool,
    /// When to connect again.
    retry_at: Option<Timestamp>,
}

impl Feed {
    fn connect(url: &str) -> Result<Self, String> {
        let _reported = set_connection_state(ConnectionState::Connecting);
        Ok(Self {
            url: url.into(),
            connection: Some(net::connect(url, &[]).map_err(|error| error.message)?),
            open: false,
            retry_at: None,
        })
    }

    /// Reports the prices that arrived, and tells the server how the set went from `before` to
    /// `asked`.
    fn follow(
        &mut self,
        before: &BTreeSet<String>,
        asked: &BTreeSet<String>,
        now: Timestamp,
    ) -> Result<(), NodeError> {
        if self.connection.is_none() && self.retry_at.is_some_and(|at| at <= now) {
            self.connection = Some(net::connect(&self.url, &[]).map_err(node_error)?);
            self.retry_at = None;
        }
        // The server knows the set before this update, unless the connection opens in it.
        let mut known = before.clone();
        let mut answers = Vec::new();
        while let Some(event) = self.connection.as_mut().and_then(Connection::next_event) {
            match event {
                Ok(SocketEvent::Opened { .. }) => {
                    self.open = true;
                    known.clear();
                    let _reported = set_connection_state(ConnectionState::Connected);
                }
                Ok(SocketEvent::Text(text)) => answers.extend(priced(&text)),
                Ok(SocketEvent::Binary(_) | SocketEvent::ServerEvent { .. }) => {}
                Ok(SocketEvent::Closed { .. }) | Err(_) => {
                    self.connection = None;
                    self.open = false;
                    self.retry_at = Some(Timestamp(now.0.saturating_add(RECONNECT_AFTER)));
                    let _reported = set_connection_state(ConnectionState::Reconnecting);
                }
            }
        }
        quotes::report(FEED_LICENCE, &answers).map_err(node_error)?;
        if self.open
            && let Some(connection) = &mut self.connection
        {
            let added = asked.difference(&known).map(|id| format!("+{id}"));
            let removed = known.difference(asked).map(|id| format!("-{id}"));
            for message in added.chain(removed) {
                connection.send_text(&message).map_err(node_error)?;
            }
        }
        Ok(())
    }
}

/// The answer in a message of an id, a space and a price.
fn priced(message: &str) -> Option<EntryAnswer> {
    let (id, price) = message.split_once(' ')?;
    let quote = quote(price.parse().ok()?, None);
    Some(EntryAnswer::new(id, QuoteAnswer::Quote(quote)))
}

fn node_error(error: HostError) -> NodeError {
    NodeError {
        message: error.message,
    }
}

achart_sdk::compute_plugin!(
    empty,
    id = "test.quotes",
    settings = SETTINGS,
    services = SERVICES,
    catalog = empty,
    quotes = prices,
    permissions = [
        achart_sdk::Permission::Storage,
        achart_sdk::Permission::Net(&["quotes.example.com"]),
        achart_sdk::Permission::UserHosts,
    ],
);
