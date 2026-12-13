//! A source plugin for `achart-host-wasmtime`'s tests, with a catalog (ADR 0067).
//!
//! Its node outputs nothing, and tries to store `node` when it's built. Its setting `mode`
//! picks what the plugin is:
//!
//! - `symbols`: a source whose catalog lists the 300 symbols `SYM000` to `SYM299`. A query
//!   matches each symbol that holds it, in any case, and a cursor is the offset of the next
//!   page in decimal. Each entry loads its symbol in 1 or 5 minutes. The catalog stores
//!   `listed` when it's built, and a request whose query is `trap` makes it trap.
//! - `online`: a source whose catalog asks `symbols.example.com` for each page, and answers
//!   `Denied` if the host refuses the request, `Unavailable` if it fails, and an empty page
//!   if it succeeds.
//! - `filter`: a node with an input, which isn't a source, so the host opens no catalog for it.

use achart_sdk::Settings;
use achart_sdk::catalog::{
    self, CatalogAnswer, CatalogRequest, Entry, EntryKind, Page, Problem, TimeUnit, Timeframe,
};
use achart_sdk::core::{Change, ColumnSpec, ColumnType, Context, Input, Node, NodeError, Schema};
use achart_sdk::host::service::{self, Serving};
use achart_sdk::host::{ErrorKind, HostError, HttpResponse, Token, net, storage};
use achart_sdk::services::{Provided, Services};
use achart_sdk::settings_schema::{Choice, Field, Group, SettingsSchema};

/// How many symbols the catalog lists.
const SYMBOLS: usize = 300;

const SETTINGS: SettingsSchema = SettingsSchema {
    groups: &[Group {
        label: "Market",
        fields: &[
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
                ],
            ),
            Field::text("symbol", "Symbol", "SYM000"),
            Field::int("minutes", "Minutes", 1, 1..=1440, 1),
        ],
    }],
};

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
    let _stored = storage::set("node", b"built");
    Ok(Bars {
        filter: mode(settings)? == "filter",
    })
}

/// The catalog: it answers each request when it arrives, or once its fetch does.
#[derive(Debug)]
struct Symbols {
    serving: Option<Serving>,
    online: bool,
    /// The fetches of the online catalog, with the request each answers.
    fetching: Vec<(u64, Token<HttpResponse>)>,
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
            let answer = match asked {
                Ok(_) if self.online => match net::get("https://symbols.example.com/list") {
                    Ok(token) => {
                        self.fetching.push((request.id, token));
                        continue;
                    }
                    Err(error) => refused(&error),
                },
                Ok(asked) => page(&asked)?,
                Err(error) => CatalogAnswer::Problem {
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
                Ok(_response) => CatalogAnswer::Page(Page {
                    entries: Vec::new(),
                    next: None,
                }),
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
    let online = mode(settings)? == "online";
    let _stored = storage::set("listed", b"300 symbols");
    // Natively there's no host, so the catalog runs without serving.
    let serving = service::serve(catalog::SERVICE).ok();
    Ok(Symbols {
        serving,
        online,
        fetching: Vec::new(),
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
    ],
);

#[cfg(test)]
mod tests;
