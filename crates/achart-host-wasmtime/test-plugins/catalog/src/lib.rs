//! A source plugin for `achart-host-wasmtime`'s tests, with a catalog (ADR 0067).
//!
//! Its node outputs nothing, and tries to store `node` when it's built. Its setting `mode`
//! picks what the plugin is:
//!
//! - `symbols`: a source whose catalog lists the 300 symbols `SYM000` to `SYM299`. A query
//!   matches each symbol that holds it, in any case, and a cursor is the offset of the next
//!   page in decimal. Each entry loads its symbol in 1 or 5 minutes. The catalog stores
//!   `listed` when it's built, and a request whose query is `trap` makes it trap.
//! - `online`: a source whose catalog asks its setting `url`, `https://symbols.example.com/list`
//!   unless set, for each page. It answers `Denied` if the host refuses the request,
//!   `Unavailable` if it fails, and otherwise a page of the symbols in the response's body, one
//!   per line. A request whose query is `stream` opens an event stream to `url`
//!   instead, which the catalog keeps open, and gets an empty page.
//! - `filter`: a node with an input, which isn't a source, so the host opens no catalog for it.
//! - `stored`: a filter like `filter` whose node fails to start if the host refuses its store.
//!
//! In `symbols` and `online`, a request whose query is `deny` gets `Denied` at once, without a
//! host call, like a plugin that claims a refusal the host never made.
//!
//! It asks for `user-hosts`, so its `net` grant is the hosts the user approves, and a test can
//! grant it a server on `127.0.0.1`.

use achart_sdk::Settings;
use achart_sdk::catalog::{
    self, CatalogAnswer, CatalogRequest, Entry, EntryKind, Page, Problem, TimeUnit, Timeframe,
};
use achart_sdk::core::{Change, ColumnSpec, ColumnType, Context, Input, Node, NodeError, Schema};
use achart_sdk::host::net::EventStream;
use achart_sdk::host::service::{self, Serving};
use achart_sdk::host::{ErrorKind, HostError, HttpResponse, Token, net, storage};
use achart_sdk::services::{Provided, Services};
use achart_sdk::settings_schema::{Choice, Field, Group, SettingsSchema};

/// How many symbols the catalog lists.
const SYMBOLS: usize = 300;

const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
    "Market",
    &[
        Field::choice(
            "mode",
            "Mode",
            "symbols",
            &[
                Choice {
                    value: "symbols",
                    label: "Symbols",
                },
                Choice {
                    value: "online",
                    label: "Online",
                },
                Choice {
                    value: "filter",
                    label: "Filter",
                },
                Choice {
                    value: "stored",
                    label: "Stored",
                },
            ],
        )
        .not_local(),
        Field::text("symbol", "Symbol", "SYM000").not_local(),
        Field::text("url", "Symbol list", "https://symbols.example.com/list").local(),
        Field::int("minutes", "Minutes", 1, 1..=1440, 1),
    ],
)]);

const SERVICES: Services = Services {
    provides: &[Provided {
        name: catalog::SERVICE,
        version: catalog::VERSION,
    }],
    needs: &[],
};

fn bars() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("time", ColumnType::Timestamp),
            ColumnSpec::new("close", ColumnType::F64),
        ],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

/// The source's node, which outputs nothing, or a filter's.
#[derive(Debug)]
struct Bars {
    filter: bool,
}

impl Node for Bars {
    fn inputs(&self) -> Vec<Schema> {
        if self.filter {
            vec![bars()]
        } else {
            Vec::new()
        }
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars()]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![Vec::new()])
    }
}

fn mode(settings: &Settings) -> Result<&str, String> {
    settings.str("mode").map_err(|error| error.to_string())
}

fn node(settings: &Settings) -> Result<Bars, String> {
    // Dropping the token forgets the call: what matters is whether the host took it.
    let stored = storage::set("node", b"built");
    let mode = mode(settings)?;
    if mode == "stored" {
        let _forgotten = stored.map_err(|refused| refused.message)?;
    }
    Ok(Bars {
        filter: mode == "filter" || mode == "stored",
    })
}

/// The catalog: it answers each request when it arrives, or once its fetch does.
#[derive(Debug)]
struct Symbols {
    serving: Option<Serving>,
    /// The URL the online catalog fetches, or `None` for the one that lists 300 symbols.
    online: Option<String>,
    /// The fetches of the online catalog, with the request each answers.
    fetching: Vec<(u64, Token<HttpResponse>)>,
    /// The event streams the online catalog opened, kept open until the host closes it.
    streams: Vec<EventStream>,
}

impl Node for Symbols {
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
        let mut requests = Vec::new();
        if let Some(serving) = &mut self.serving {
            while let Some(request) = serving.next_request() {
                requests.push(request.map_err(node_error)?);
            }
        }
        for request in requests {
            let asked = CatalogRequest::decode(&request.request);
            let answer = match (asked, &self.online) {
                (Ok(asked), _) if asked.query == "deny" => CatalogAnswer::Problem {
                    problem: Problem::Denied,
                    message: "the plugin says so".into(),
                },
                (Ok(asked), Some(url)) if asked.query == "stream" => {
                    match net::event_stream(url, &[]) {
                        Ok(stream) => {
                            self.streams.push(stream);
                            CatalogAnswer::Page(Page {
                                entries: Vec::new(),
                                next: None,
                            })
                        }
                        Err(error) => refused(&error),
                    }
                }
                (Ok(_), Some(url)) => match net::get(url) {
                    Ok(token) => {
                        self.fetching.push((request.id, token));
                        continue;
                    }
                    Err(error) => refused(&error),
                },
                (Ok(asked), None) => page(&asked)?,
                (Err(error), _) => CatalogAnswer::Problem {
                    problem: Problem::Failed,
                    message: error.to_string(),
                },
            };
            respond(request.id, &answer)?;
        }
        let mut fetching = std::mem::take(&mut self.fetching);
        fetching.retain_mut(|(id, token)| {
            let Some(fetched) = token.take() else {
                return true;
            };
            let answer = match fetched {
                Ok(response) => listed(&response),
                Err(error) => refused(&error),
            };
            // A refused answer is lost; the app's timeout covers it.
            let _sent = respond(*id, &answer);
            false
        });
        self.fetching = fetching;
        Ok(Vec::new())
    }
}

/// The page of the symbols in `response`'s body, one per line.
fn listed(response: &HttpResponse) -> CatalogAnswer {
    let entries = String::from_utf8_lossy(&response.body)
        .lines()
        .filter(|line| !line.is_empty())
        .map(entry)
        .collect();
    CatalogAnswer::Page(Page {
        entries,
        next: None,
    })
}

/// The problem a refused or failed fetch gives.
fn refused(error: &HostError) -> CatalogAnswer {
    let problem = match error.kind {
        ErrorKind::Denied => Problem::Denied,
        ErrorKind::Failed | ErrorKind::Malformed | ErrorKind::TooLarge | ErrorKind::UnknownCall => {
            Problem::Unavailable
        }
    };
    CatalogAnswer::Problem {
        problem,
        message: error.message.clone(),
    }
}

fn respond(id: u64, answer: &CatalogAnswer) -> Result<(), NodeError> {
    let bytes = answer.encode().map_err(|error| NodeError {
        message: error.to_string(),
    })?;
    service::respond(id, &bytes).map_err(node_error)
}

/// The page of the symbols `request` asks for.
fn page(request: &CatalogRequest) -> Result<CatalogAnswer, NodeError> {
    if request.query == "trap" {
        trap();
    }
    let query = request.query.to_uppercase();
    let offset = match &request.after {
        Some(cursor) => std::str::from_utf8(cursor)
            .ok()
            .and_then(|text| text.parse::<usize>().ok())
            .ok_or_else(|| NodeError {
                message: "the cursor isn't an offset".into(),
            })?,
        None => 0,
    };
    let matching: Vec<String> = (0..SYMBOLS)
        .map(|index| format!("SYM{index:03}"))
        .filter(|symbol| symbol.contains(&query))
        .collect();
    let limit = usize::try_from(request.limit).unwrap_or(usize::MAX);
    let entries: Vec<Entry> = matching
        .iter()
        .skip(offset)
        .take(limit)
        .map(|symbol| entry(symbol))
        .collect();
    let end = offset.saturating_add(entries.len());
    let next = (end < matching.len()).then(|| end.to_string().into_bytes());
    Ok(CatalogAnswer::Page(Page { entries, next }))
}

#[expect(
    clippy::panic,
    reason = "the tests need a catalog that traps mid-request"
)]
fn trap() -> ! {
    panic!("the query asks for a trap");
}

fn entry(symbol: &str) -> Entry {
    let timeframe = |count: u32| Timeframe {
        count,
        unit: TimeUnit::Minutes,
        settings: Settings::new().with("minutes", i64::from(count)),
    };
    Entry {
        id: symbol.into(),
        title: format!("{symbol}/USD"),
        detail: "Test exchange".into(),
        kind: EntryKind::Symbol(symbol.into()),
        settings: Settings::new().with("symbol", symbol),
        timeframes: vec![timeframe(1), timeframe(5)],
    }
}

fn node_error(error: HostError) -> NodeError {
    NodeError {
        message: error.message,
    }
}

fn symbols(settings: &Settings) -> Result<Symbols, String> {
    let online = if mode(settings)? == "online" {
        Some(
            settings
                .str("url")
                .map_err(|error| error.to_string())?
                .to_owned(),
        )
    } else {
        None
    };
    let _stored = storage::set("listed", b"300 symbols");
    // Natively there's no host, so the catalog runs without serving.
    let serving = service::serve(catalog::SERVICE).ok();
    Ok(Symbols {
        serving,
        online,
        fetching: Vec::new(),
        streams: Vec::new(),
    })
}

achart_sdk::compute_plugin!(
    node,
    id = "test.catalog",
    settings = SETTINGS,
    services = SERVICES,
    catalog = symbols,
    permissions = [
        achart_sdk::Permission::Storage,
        achart_sdk::Permission::Net(&["symbols.example.com"]),
        achart_sdk::Permission::UserHosts,
    ],
);

#[cfg(test)]
mod tests;
