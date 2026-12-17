//! A compute plugin for `achart-host-wasmtime`'s tests, providing both `palette.search` and
//! `palette.ask` (ADR 0075).
//!
//! Its setting `mode` picks how the palette provider answers:
//!
//! - `local`: filters built-in symbol and command rows by query and scope, tracks Ask turns per
//!   conversation thread, summarizes the chart context, builds multi-step plans when asked for a
//!   `plan`, and answers `denied`, `unavailable`, `failed` or `trap` queries on demand.
//! - `online`: fetches `url` (`https://palette.example.com/answer` by default) over the host's
//!   network, answering `Denied` when the host refuses the call and `Unavailable` when it fails.
//!
//! Both the graph node and the palette provider write to storage on init so tests can check that
//! the palette store stays isolated from the node store and clears when the module changes.

use std::collections::BTreeMap;

use achart_sdk::commands::{Command, Commands};
use achart_sdk::core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Schema,
};
use achart_sdk::host::service::{ServiceRequest, Serving};
use achart_sdk::host::{ErrorKind, HostError, HttpResponse, Token, net, storage};
use achart_sdk::palette::{
    self, ASK_SERVICE, ASK_VERSION, AskAnswer, AskRequest, ChartContext, MAX_MESSAGE_BYTES,
    PanePlace, PlanStep, Problem, Row, RowAction, SEARCH_SERVICE, SEARCH_VERSION, Scope,
    SearchAnswer, SearchRequest,
};
use achart_sdk::services::{Provided, Services};
use achart_sdk::settings_schema::{Choice, Field, Group, SettingsSchema};
use achart_sdk::{Setting, Settings};

const SETTINGS: SettingsSchema = SettingsSchema {
    groups: &[Group {
        label: "Palette",
        fields: &[
            Field::choice(
                "mode",
                "Mode",
                "local",
                &[
                    Choice {
                        value: "local",
                        label: "Local",
                    },
                    Choice {
                        value: "online",
                        label: "Online",
                    },
                ],
            ),
            Field::text("prefix", "Prefix", "Note"),
            Field::text("url", "Endpoint", "https://palette.example.com/answer"),
        ],
    }],
};

const SERVICES: Services = Services {
    provides: &[
        Provided {
            name: SEARCH_SERVICE,
            version: SEARCH_VERSION,
        },
        Provided {
            name: ASK_SERVICE,
            version: ASK_VERSION,
        },
    ],
    needs: &[],
};

const JUMP_PARAMS: SettingsSchema = SettingsSchema {
    groups: &[Group {
        label: "Jump",
        fields: &[
            Field::text("symbol", "Symbol", "BTCUSD"),
            Field::int("bars", "Bars", 20, 1..=500, 1),
        ],
    }],
};

const COMMANDS: Commands = Commands {
    commands: &[
        Command::new("jump", "Jump to symbol")
            .with_aliases(&["j"])
            .with_keywords(&["symbol", "go"])
            .with_parameters(JUMP_PARAMS),
        Command::new("reset", "Reset notes"),
    ],
    keybindings: &[],
    menu: &[],
};

/// The plugin's graph node, which emits the step timestamp and writes to the node store on init.
#[derive(Debug)]
struct NoteNode;

impl Node for NoteNode {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: vec![ColumnSpec::new("tick", ColumnType::I64)],
            key: None,
            tags: Vec::new(),
        }]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let dataset = Dataset::new(
            vec![Column::new(
                "tick",
                ColumnValues::I64(vec![context.now().0]),
            )],
            None,
        )
        .map_err(|error| NodeError {
            message: error.to_string(),
        })?;
        Ok(vec![vec![Change::Reset(dataset)]])
    }
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "`compute_plugin!` takes a fallible node builder"
)]
fn node(_settings: &Settings) -> Result<NoteNode, String> {
    let _stored = storage::set("node", b"built");
    Ok(NoteNode)
}

#[derive(Debug)]
enum FetchKind {
    Search { limit: u32 },
    Ask { thread: u64 },
}

#[derive(Debug)]
struct PendingFetch {
    id: u64,
    kind: FetchKind,
    token: Token<HttpResponse>,
}

/// The palette provider serving `palette.search` and `palette.ask`.
#[derive(Debug)]
struct PaletteProvider {
    search: Serving,
    ask: Serving,
    prefix: String,
    online_url: Option<String>,
    threads: BTreeMap<u64, u32>,
    fetching: Vec<PendingFetch>,
}

impl PaletteProvider {
    fn handle_search(&mut self, request: &ServiceRequest) -> Result<(), NodeError> {
        let Some(url) = self.online_url.clone() else {
            return palette::answer_search(request, |query| self.answer_local_search(query))
                .map_err(answer_error);
        };
        let decoded = match SearchRequest::decode(&request.request) {
            Ok(decoded) => decoded,
            Err(error) => {
                let answer = SearchAnswer::Problem {
                    problem: Problem::Failed,
                    message: cap_message(format!("couldn't decode the request: {error}")),
                };
                return palette::respond_search(request.id, &answer).map_err(answer_error);
            }
        };
        match net::get(&url) {
            Ok(token) => {
                self.fetching.push(PendingFetch {
                    id: request.id,
                    kind: FetchKind::Search {
                        limit: decoded.limit,
                    },
                    token,
                });
                Ok(())
            }
            Err(error) => {
                palette::respond_search(request.id, &search_refused(&error)).map_err(answer_error)
            }
        }
    }

    fn handle_ask(&mut self, request: &ServiceRequest) -> Result<(), NodeError> {
        let Some(url) = self.online_url.clone() else {
            return palette::answer_ask(request, |asked| self.answer_local_ask(asked))
                .map_err(answer_error);
        };
        let decoded = match AskRequest::decode(&request.request) {
            Ok(decoded) => decoded,
            Err(error) => {
                let answer = AskAnswer::Problem {
                    problem: Problem::Failed,
                    message: cap_message(format!("couldn't decode the request: {error}")),
                };
                return palette::respond_ask(request.id, &answer).map_err(answer_error);
            }
        };
        match net::get(&url) {
            Ok(token) => {
                self.fetching.push(PendingFetch {
                    id: request.id,
                    kind: FetchKind::Ask {
                        thread: decoded.thread,
                    },
                    token,
                });
                Ok(())
            }
            Err(error) => {
                palette::respond_ask(request.id, &ask_refused(&error)).map_err(answer_error)
            }
        }
    }

    fn poll_fetches(&mut self) -> Result<(), NodeError> {
        let pending = std::mem::take(&mut self.fetching);
        for mut item in pending {
            let Some(outcome) = item.token.take() else {
                self.fetching.push(item);
                continue;
            };
            match item.kind {
                FetchKind::Search { limit } => {
                    let answer = match outcome {
                        Ok(response) => remote_search_rows(&self.prefix, &response, limit),
                        Err(error) => search_refused(&error),
                    };
                    palette::respond_search(item.id, &answer).map_err(answer_error)?;
                }
                FetchKind::Ask { thread } => {
                    let answer = match outcome {
                        Ok(response) => remote_ask_answer(&self.prefix, thread, &response),
                        Err(error) => ask_refused(&error),
                    };
                    palette::respond_ask(item.id, &answer).map_err(answer_error)?;
                }
            }
        }
        Ok(())
    }

    fn answer_local_search(&self, request: &SearchRequest) -> SearchAnswer {
        match request.query.as_str() {
            "trap" => trap(),
            "denied" => {
                return SearchAnswer::Problem {
                    problem: Problem::Denied,
                    message: "needs access".into(),
                };
            }
            "unavailable" => {
                return SearchAnswer::Problem {
                    problem: Problem::Unavailable,
                    message: "provider busy".into(),
                };
            }
            "failed" => {
                return SearchAnswer::Problem {
                    problem: Problem::Failed,
                    message: "search failed".into(),
                };
            }
            _ => {}
        }
        let needle = request.query.to_ascii_lowercase();
        let limit = usize::try_from(request.limit).unwrap_or(usize::MAX);
        let rows = self
            .candidate_rows()
            .into_iter()
            .filter(|row| matches_scope(&row.action, request.scope))
            .filter(|row| matches_query(row, &needle))
            .take(limit)
            .collect();
        SearchAnswer::Rows(rows)
    }

    fn candidate_rows(&self) -> Vec<Row> {
        let prefix = &self.prefix;
        vec![
            Row {
                id: "sym-btc".into(),
                title: format!("{prefix}: BTC/USD"),
                hint: "Spot".into(),
                action: RowAction::Symbol("BTCUSD".into()),
            },
            Row {
                id: "sym-eth".into(),
                title: format!("{prefix}: ETH/USD"),
                hint: "Spot".into(),
                action: RowAction::Symbol("ETHUSD".into()),
            },
            Row {
                id: "sym-sol".into(),
                title: format!("{prefix}: SOL/USD"),
                hint: "Spot".into(),
                action: RowAction::Symbol("SOLUSD".into()),
            },
            Row {
                id: "cmd-jump".into(),
                title: format!("{prefix}: Jump to BTC"),
                hint: "50 bars".into(),
                action: RowAction::Command {
                    command: "jump".into(),
                    arguments: Some(
                        Settings::new()
                            .with("symbol", "BTCUSD")
                            .with("bars", 50_i64),
                    ),
                },
            },
            Row {
                id: "cmd-reset".into(),
                title: format!("{prefix}: Reset notes"),
                hint: String::new(),
                action: RowAction::Command {
                    command: "reset".into(),
                    arguments: None,
                },
            },
        ]
    }

    fn answer_local_ask(&mut self, request: &AskRequest) -> AskAnswer {
        match request.question.as_str() {
            "trap" => trap(),
            "denied" => {
                return AskAnswer::Problem {
                    problem: Problem::Denied,
                    message: "api key missing".into(),
                };
            }
            "unavailable" => {
                return AskAnswer::Problem {
                    problem: Problem::Unavailable,
                    message: "model offline".into(),
                };
            }
            "failed" => {
                return AskAnswer::Problem {
                    problem: Problem::Failed,
                    message: "bad question".into(),
                };
            }
            _ => {}
        }
        let turn = self.threads.entry(request.thread).or_insert(0);
        *turn += 1;
        let summary = summarize_context(request.context.as_ref());
        let text = format!(
            "{} [thread {} turn {}] ({summary}): {}",
            self.prefix, request.thread, *turn, request.question
        );
        let plan = request
            .question
            .to_ascii_lowercase()
            .contains("plan")
            .then(|| sample_plan(request.context.as_ref()));
        AskAnswer::Answer { text, plan }
    }
}

impl Node for PaletteProvider {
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
        self.poll_fetches()?;
        while let Some(request) = self.search.next_request() {
            let request = request.map_err(host_error)?;
            self.handle_search(&request)?;
        }
        while let Some(request) = self.ask.next_request() {
            let request = request.map_err(host_error)?;
            self.handle_ask(&request)?;
        }
        Ok(Vec::new())
    }
}

fn matches_scope(action: &RowAction, scope: Option<Scope>) -> bool {
    match (scope, action) {
        (None, RowAction::Symbol(_) | RowAction::Command { .. })
        | (Some(Scope::Symbols), RowAction::Symbol(_))
        | (Some(Scope::Commands), RowAction::Command { .. }) => true,
        (Some(Scope::Symbols), RowAction::Command { .. })
        | (Some(Scope::Commands), RowAction::Symbol(_))
        | (
            Some(Scope::Add | Scope::Settings | Scope::Workspaces | Scope::Ask),
            RowAction::Symbol(_) | RowAction::Command { .. },
        ) => false,
    }
}

fn matches_query(row: &Row, needle: &str) -> bool {
    row.title.to_ascii_lowercase().contains(needle)
        || row.id.to_ascii_lowercase().contains(needle)
        || row.hint.to_ascii_lowercase().contains(needle)
}

fn summarize_context(context: Option<&ChartContext>) -> String {
    let Some(ctx) = context else {
        return "context=none".into();
    };
    let rows = ctx.rows.as_ref().map_or(0, Dataset::row_count);
    format!(
        "symbol={} tf={} vis={} nodes={} rows={rows}",
        ctx.symbol,
        ctx.timeframe,
        ctx.visible.is_some(),
        ctx.nodes.len()
    )
}

fn sample_plan(context: Option<&ChartContext>) -> Vec<PlanStep> {
    let target_node = context
        .and_then(|ctx| ctx.nodes.first().map(|node| node.node))
        .unwrap_or(1);
    vec![
        PlanStep::Command {
            command: "reset".into(),
            arguments: Some(Settings::new().with("reason", "plan")),
        },
        PlanStep::Add {
            plugin: "achart.sma".into(),
            inputs: Settings::new().with("period", 20_i64),
            place: PanePlace::Price,
        },
        PlanStep::Add {
            plugin: "achart.ema".into(),
            inputs: Settings::new().with("period", 50_i64),
            place: PanePlace::New,
        },
        PlanStep::Set {
            node: target_node,
            field: "period".into(),
            value: Setting::Int(34),
        },
    ]
}

fn remote_search_rows(prefix: &str, response: &HttpResponse, limit: u32) -> SearchAnswer {
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    let rows = String::from_utf8_lossy(&response.body)
        .lines()
        .filter(|line| !line.is_empty())
        .take(limit)
        .map(|symbol| Row {
            id: format!("remote-{}", symbol.to_ascii_lowercase()),
            title: format!("{prefix}: {symbol}"),
            hint: "Remote".into(),
            action: RowAction::Symbol(symbol.into()),
        })
        .collect();
    SearchAnswer::Rows(rows)
}

fn remote_ask_answer(prefix: &str, thread: u64, response: &HttpResponse) -> AskAnswer {
    let body = String::from_utf8_lossy(&response.body);
    AskAnswer::Answer {
        text: format!("{prefix} [remote thread {thread}]: {}", body.trim()),
        plan: None,
    }
}

fn problem_for(error: &HostError) -> Problem {
    match error.kind {
        ErrorKind::Denied => Problem::Denied,
        ErrorKind::Failed | ErrorKind::Malformed | ErrorKind::TooLarge | ErrorKind::UnknownCall => {
            Problem::Unavailable
        }
    }
}

fn search_refused(error: &HostError) -> SearchAnswer {
    SearchAnswer::Problem {
        problem: problem_for(error),
        message: cap_message(error.message.clone()),
    }
}

fn ask_refused(error: &HostError) -> AskAnswer {
    AskAnswer::Problem {
        problem: problem_for(error),
        message: cap_message(error.message.clone()),
    }
}

fn cap_message(mut message: String) -> String {
    message.truncate(message.floor_char_boundary(MAX_MESSAGE_BYTES));
    message
}

fn answer_error(error: palette::AnswerError) -> NodeError {
    NodeError {
        message: match error {
            palette::AnswerError::Invalid(invalid) => invalid.to_string(),
            palette::AnswerError::Host(host) => host.message,
        },
    }
}

fn host_error(error: HostError) -> NodeError {
    NodeError {
        message: error.message,
    }
}

#[expect(
    clippy::panic,
    reason = "the tests need a palette provider that traps mid-request"
)]
fn trap() -> ! {
    panic!("the request asks for a trap");
}

fn palette_provider(settings: &Settings) -> Result<PaletteProvider, String> {
    let mode = settings.str("mode").map_err(|error| error.to_string())?;
    let prefix = settings
        .str("prefix")
        .map_err(|error| error.to_string())?
        .to_owned();
    let online_url = match mode {
        "local" => None,
        "online" => Some(
            settings
                .str("url")
                .map_err(|error| error.to_string())?
                .to_owned(),
        ),
        other => return Err(format!("unknown mode `{other}`")),
    };
    let _stored = storage::set("palette", prefix.as_bytes());
    let search = palette::serve_search().map_err(|error| error.message)?;
    let ask = palette::serve_ask().map_err(|error| error.message)?;
    Ok(PaletteProvider {
        search,
        ask,
        prefix,
        online_url,
        threads: BTreeMap::new(),
        fetching: Vec::new(),
    })
}

achart_sdk::compute_plugin!(
    node,
    id = "test.palette",
    settings = SETTINGS,
    services = SERVICES,
    commands = COMMANDS,
    palette = palette_provider,
    permissions = [
        achart_sdk::Permission::Storage,
        achart_sdk::Permission::Net(&["palette.example.com"]),
    ],
);

#[cfg(test)]
mod tests;
