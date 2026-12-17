use core::error::Error as _;

use achart_abi::{
    CallResult, ErrorKind, HostError, HttpResponse, LogLevel, Response, ServiceRequest, Settings,
};
use achart_core::{
    Change, ColumnSpec, ColumnType, Context, Input, Node, NodeError, Rng, Schema, Timestamp,
};

use super::harness::{decode_init_response, decode_update_response};
use super::{
    ASK_SERVICE, AnswerError, AskAnswer, AskRequest, MAX_MESSAGE_BYTES, PaletteError,
    PaletteHarness, PanePlace, PlanStep, Problem, Row, RowAction, SEARCH_SERVICE, Scope,
    SearchAnswer, SearchRequest, answer_ask, answer_search, respond_ask, respond_search, serve_ask,
    serve_search,
};
use crate::host::service::{self, Serving};
use crate::host::{Token, bus, command, log, measure_text, net, results, shell, storage};

/// A palette provider serving both `palette.search` and `palette.ask` with configurable behaviors
/// to exercise the SDK helpers and native harness.
#[derive(Debug)]
struct EchoProvider {
    search: Option<Serving>,
    ask: Option<Serving>,
    prefix: String,
    drop_search: bool,
    drop_ask: bool,
    pending_http: Option<(u64, Token<HttpResponse>)>,
    pending_storage: Option<(u64, Token<Option<Vec<u8>>>)>,
    spin_token: Option<Token<Option<Vec<u8>>>>,
    return_extra_output: bool,
}

impl EchoProvider {
    fn handle_search(
        &mut self,
        context: &mut Context<'_>,
        request: &ServiceRequest,
    ) -> Result<(), NodeError> {
        if let Ok(decoded) = SearchRequest::decode(&request.request)
            && let Some(outcome) = self.handle_special_query(context, request, &decoded)
        {
            return outcome;
        }
        let prefix = self.prefix.clone();
        answer_search(request, |decoded| {
            SearchAnswer::Rows(vec![Row {
                id: "hit".into(),
                title: format!("{prefix}: {}", decoded.query),
                hint: format!("limit={}", decoded.limit),
                action: RowAction::Symbol("BTCUSD".into()),
            }])
        })
        .map_err(|error| as_node_error(&error))
    }

    fn handle_special_query(
        &mut self,
        context: &mut Context<'_>,
        request: &ServiceRequest,
        decoded: &SearchRequest,
    ) -> Option<Result<(), NodeError>> {
        match decoded.query.as_str() {
            "http" => Some(self.start_http(request.id)),
            "read-store" => Some(self.start_storage_read(request.id)),
            "spin" => Some(self.start_spin()),
            "silent" => Some(Ok(())),
            "too-many" => Some(
                answer_search(request, |_| {
                    SearchAnswer::Rows(vec![row("r1", "One"), row("r2", "Two")])
                })
                .map_err(|error| as_node_error(&error)),
            ),
            "raw-too-many" => Some(
                respond_search(
                    request.id,
                    &SearchAnswer::Rows(vec![row("r1", "One"), row("r2", "Two")]),
                )
                .map_err(|error| as_node_error(&error)),
            ),
            "panic" => panic!("provider exploded"),
            "extra-output" => {
                self.return_extra_output = true;
                Some(Ok(()))
            }
            "fail-update" => Some(Err(NodeError {
                message: "update aborted".into(),
            })),
            "probe-refusals" => Some(probe_refusals(request.id)),
            "probe-context" => Some(probe_context(context, request.id)),
            "probe-id" => Some(
                respond_search(
                    request.id,
                    &SearchAnswer::Rows(vec![row("id", &format!("req={}", request.id))]),
                )
                .map_err(|error| as_node_error(&error)),
            ),
            "storage-ops" => Some(self.start_storage_ops(request.id)),
            _ => None,
        }
    }

    fn start_http(&mut self, request_id: u64) -> Result<(), NodeError> {
        match net::get("https://api.example.com/search") {
            Ok(token) => {
                self.pending_http = Some((request_id, token));
                Ok(())
            }
            Err(error) => {
                let answer = SearchAnswer::Problem {
                    problem: Problem::Denied,
                    message: error.message,
                };
                respond_search(request_id, &answer).map_err(|err| as_node_error(&err))
            }
        }
    }

    fn start_storage_read(&mut self, request_id: u64) -> Result<(), NodeError> {
        let token = storage::get("cached").map_err(host_node_error)?;
        self.pending_storage = Some((request_id, token));
        Ok(())
    }

    fn start_storage_ops(&mut self, request_id: u64) -> Result<(), NodeError> {
        // Keep one live storage read while dropping other tokens so Forget must drop only the
        // forgotten calls and keep the live one for the next update.
        let live = storage::get("cached").map_err(host_node_error)?;
        let _set = storage::set("ephemeral", b"1");
        let _del = storage::delete("missing");
        let _keys = storage::keys();
        log(LogLevel::Info, "storage-ops-ran");
        self.pending_storage = Some((request_id, live));
        Ok(())
    }

    fn start_spin(&mut self) -> Result<(), NodeError> {
        let token = storage::get("cached").map_err(host_node_error)?;
        self.spin_token = Some(token);
        Ok(())
    }

    fn poll_pending(&mut self) -> Result<(), NodeError> {
        self.poll_http()?;
        self.poll_storage()?;
        if let Some(mut token) = self.spin_token.take()
            && token.take().is_some()
        {
            self.spin_token = Some(storage::get("cached").map_err(host_node_error)?);
        }
        Ok(())
    }

    fn poll_http(&mut self) -> Result<(), NodeError> {
        let Some((id, mut token)) = self.pending_http.take() else {
            return Ok(());
        };
        if let Some(result) = token.take() {
            let answer = match result {
                Ok(response) => {
                    let body = String::from_utf8_lossy(&response.body).into_owned();
                    SearchAnswer::Rows(vec![row("net", &body)])
                }
                Err(error) => SearchAnswer::Problem {
                    problem: Problem::Unavailable,
                    message: error.message,
                },
            };
            respond_search(id, &answer).map_err(|error| as_node_error(&error))?;
        } else {
            self.pending_http = Some((id, token));
        }
        Ok(())
    }

    fn poll_storage(&mut self) -> Result<(), NodeError> {
        let Some((id, mut token)) = self.pending_storage.take() else {
            return Ok(());
        };
        if let Some(result) = token.take() {
            let text = result.map_err(host_node_error)?.map_or_else(
                || "empty".into(),
                |bytes| String::from_utf8_lossy(&bytes).into_owned(),
            );
            let answer = SearchAnswer::Rows(vec![row("store", &text)]);
            respond_search(id, &answer).map_err(|error| as_node_error(&error))?;
        } else {
            self.pending_storage = Some((id, token));
        }
        Ok(())
    }
}

fn probe_context(context: &mut Context<'_>, request_id: u64) -> Result<(), NodeError> {
    let draw = context.rng().next_u64();
    let title = format!(
        "t={} start={} rng={draw}",
        context.now().0,
        context.starting_over()
    );
    let answer = SearchAnswer::Rows(vec![row("ctx", &title)]);
    respond_search(request_id, &answer).map_err(|error| as_node_error(&error))
}

fn probe_refusals(request_id: u64) -> Result<(), NodeError> {
    let mut denied = 0_u32;
    if matches!(bus::publish("alert", b"x"), Err(e) if e.kind == ErrorKind::Denied) {
        denied += 1;
    }
    if matches!(bus::subscribe("alert"), Err(e) if e.kind == ErrorKind::Denied) {
        denied += 1;
    }
    if matches!(service::call("other", b"x"), Err(e) if e.kind == ErrorKind::Denied) {
        denied += 1;
    }
    if matches!(command::handle(), Err(e) if e.kind == ErrorKind::Denied) {
        denied += 1;
    }
    if matches!(service::serve("source.catalog"), Err(e) if e.kind == ErrorKind::Denied) {
        denied += 1;
    }
    if matches!(
        net::connect("wss://api.example.com/", &[]),
        Err(e) if e.kind == ErrorKind::Denied && e.message.contains("doesn't simulate")
    ) {
        denied += 1;
    }
    if matches!(
        net::event_stream("https://api.example.com/", &[]),
        Err(e) if e.kind == ErrorKind::Denied && e.message.contains("doesn't simulate")
    ) {
        denied += 1;
    }
    let run = achart_draw::text::Run {
        content: "hi",
        size: 12.0,
        font: achart_draw::Font::Token(achart_draw::theme::FontToken::Ui),
        weight: achart_draw::Weight::Token(achart_draw::theme::WeightToken::Text),
    };
    if matches!(measure_text(&run), Err(e) if e.kind == ErrorKind::Denied) {
        denied += 1;
    }
    if matches!(shell::call(achart_abi::shell::ShellCall::OpenWindow), Err(e) if e.kind == ErrorKind::Denied)
    {
        denied += 1;
    }
    let duplicate = matches!(serve_search(), Err(e) if e.kind == ErrorKind::Malformed);
    let duplicate_ask = matches!(serve_ask(), Err(e) if e.kind == ErrorKind::Malformed);
    let bad_respond =
        matches!(service::respond(9999, b"x"), Err(e) if e.kind == ErrorKind::Malformed);
    let title = format!("denied={denied} dup={duplicate}/{duplicate_ask} bad={bad_respond}");
    let answer = SearchAnswer::Rows(vec![row("probe", &title)]);
    respond_search(request_id, &answer).map_err(|error| as_node_error(&error))
}

impl Node for EchoProvider {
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
        self.poll_pending()?;
        let mut search_requests = Vec::new();
        if let Some(search) = &mut self.search {
            while let Some(request) = search.next_request() {
                search_requests.push(request.map_err(host_node_error)?);
            }
        }
        for request in search_requests {
            self.handle_search(context, &request)?;
        }
        let mut ask_requests = Vec::new();
        if let Some(ask) = &mut self.ask {
            while let Some(request) = ask.next_request() {
                ask_requests.push(request.map_err(host_node_error)?);
            }
        }
        for request in ask_requests {
            let prefix = self.prefix.clone();
            answer_ask(&request, |asked| AskAnswer::Answer {
                text: format!("{prefix} #{}: {}", asked.thread, asked.question),
                plan: Some(vec![PlanStep::Add {
                    plugin: "achart.sma".into(),
                    inputs: Settings::new().with("period", 20_i64),
                    place: PanePlace::Price,
                }]),
            })
            .map_err(|error| as_node_error(&error))?;
        }
        if self.drop_search {
            self.search = None;
        }
        if self.drop_ask {
            self.ask = None;
        }
        if core::mem::take(&mut self.return_extra_output) {
            return Ok(vec![Vec::new()]);
        }
        Ok(Vec::new())
    }
}

fn row(id: &str, title: &str) -> Row {
    Row {
        id: id.into(),
        title: title.into(),
        hint: String::new(),
        action: RowAction::Symbol("BTCUSD".into()),
    }
}

fn search_req(query: &str, limit: u32) -> SearchRequest {
    SearchRequest {
        query: query.into(),
        scope: None,
        limit,
    }
}

fn as_node_error(error: &AnswerError) -> NodeError {
    NodeError {
        message: error.to_string(),
    }
}

fn host_node_error(error: HostError) -> NodeError {
    NodeError {
        message: error.message,
    }
}

fn make_echo(settings: &Settings) -> Result<EchoProvider, String> {
    let prefix = settings.str("prefix").unwrap_or("echo").to_owned();
    let drop_search = settings.bool("drop_search").unwrap_or(false);
    let drop_ask = settings.bool("drop_ask").unwrap_or(false);
    let search = serve_search().map_err(|error| error.message)?;
    let ask = serve_ask().map_err(|error| error.message)?;
    if settings.bool("fail_after_serve").unwrap_or(false) {
        return Err("aborted after serving".into());
    }
    Ok(EchoProvider {
        search: Some(search),
        ask: Some(ask),
        prefix,
        drop_search,
        drop_ask,
        pending_http: None,
        pending_storage: None,
        spin_token: None,
        return_extra_output: false,
    })
}

/// A provider that registers neither service.
#[derive(Debug)]
struct SilentProvider;

impl Node for SilentProvider {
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
    reason = "`PaletteHarness::open` takes a fallible builder"
)]
fn make_silent(_settings: &Settings) -> Result<SilentProvider, String> {
    Ok(SilentProvider)
}

/// A node with an output port, which `InitPalette` must refuse.
#[derive(Debug)]
struct WithPort;

impl Node for WithPort {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: vec![ColumnSpec::new("x", ColumnType::F64)],
            key: None,
            tags: Vec::new(),
        }]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![Vec::new()])
    }
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "`PaletteHarness::open` takes a fallible builder"
)]
fn make_with_port(_settings: &Settings) -> Result<WithPort, String> {
    Ok(WithPort)
}

#[test]
fn answer_error_displays_and_exposes_its_source() {
    let invalid = AnswerError::from(PaletteError::PastTheLimit);
    assert!(
        invalid.to_string().contains("limit"),
        "display carries PaletteError text: {invalid}"
    );
    assert!(
        invalid.source().is_some(),
        "Invalid error exposes PaletteError as source"
    );

    let host = AnswerError::from(HostError {
        kind: ErrorKind::TooLarge,
        message: "bus full".into(),
    });
    assert!(
        host.to_string().contains("bus full"),
        "display carries HostError text: {host}"
    );
    assert!(
        host.source().is_some(),
        "Host error exposes HostError as source"
    );
}

#[test]
fn answer_helpers_refuse_invalid_answers_and_native_calls_without_harness() {
    let invalid_search = SearchAnswer::Rows(vec![Row {
        id: String::new(),
        title: "bad".into(),
        hint: String::new(),
        action: RowAction::Symbol("BTC".into()),
    }]);
    assert_eq!(
        respond_search(0, &invalid_search),
        Err(AnswerError::Invalid(PaletteError::RowIdOutOfRange)),
        "invalid search answer fails before host call"
    );

    let invalid_ask = AskAnswer::Answer {
        text: "x".repeat(super::MAX_ANSWER_BYTES + 1),
        plan: None,
    };
    assert_eq!(
        respond_ask(0, &invalid_ask),
        Err(AnswerError::Invalid(PaletteError::AnswerTooLong)),
        "invalid ask answer fails before host call"
    );

    let ok_search = SearchAnswer::Rows(Vec::new());
    assert!(
        matches!(respond_search(0, &ok_search), Err(AnswerError::Host(e)) if e.kind == ErrorKind::Failed),
        "natively without a harness respond_search reports host failure"
    );
    let ok_ask = AskAnswer::Answer {
        text: "hi".into(),
        plan: None,
    };
    assert!(
        matches!(respond_ask(0, &ok_ask), Err(AnswerError::Host(e)) if e.kind == ErrorKind::Failed),
        "natively without a harness respond_ask reports host failure"
    );
    assert!(
        matches!(serve_search(), Err(e) if e.kind == ErrorKind::Failed),
        "serve_search fails natively without harness"
    );
    assert!(
        matches!(serve_ask(), Err(e) if e.kind == ErrorKind::Failed),
        "serve_ask fails natively without harness"
    );
}

#[test]
fn harness_answers_search_and_ask_and_formats_debug() {
    let settings = Settings::new().with("prefix", "custom");
    let mut harness = PaletteHarness::open(make_echo, &settings).unwrap();
    let debug = format!("{harness:?}");
    assert!(
        debug.contains("serving_search: true") && debug.contains("serving_ask: true"),
        "debug lists active services: {debug}"
    );

    let search = harness
        .search(&SearchRequest {
            query: "btc".into(),
            scope: Some(Scope::Symbols),
            limit: 5,
        })
        .unwrap();
    assert_eq!(
        search,
        SearchAnswer::Rows(vec![Row {
            id: "hit".into(),
            title: "custom: btc".into(),
            hint: "limit=5".into(),
            action: RowAction::Symbol("BTCUSD".into()),
        }]),
        "search round-trip"
    );

    let ask = harness
        .ask(&AskRequest {
            question: "trend?".into(),
            context: None,
            thread: 7,
        })
        .unwrap();
    assert_eq!(
        ask,
        AskAnswer::Answer {
            text: "custom #7: trend?".into(),
            plan: Some(vec![PlanStep::Add {
                plugin: "achart.sma".into(),
                inputs: Settings::new().with("period", 20_i64),
                place: PanePlace::Price,
            }]),
        },
        "ask round-trip"
    );
}

#[test]
fn harness_increments_request_ids_and_restores_native_host() {
    let mut harness = PaletteHarness::open(make_echo, &Settings::new()).unwrap();
    assert_eq!(
        harness.search(&search_req("probe-id", 1)).unwrap(),
        SearchAnswer::Rows(vec![row("id", "req=0")]),
        "first request id is 0"
    );
    assert_eq!(
        harness.search(&search_req("probe-id", 1)).unwrap(),
        SearchAnswer::Rows(vec![row("id", "req=1")]),
        "request ids increment across requests"
    );
    assert_eq!(
        serve_search().unwrap_err().message,
        "there's no host when a plugin runs natively",
        "native host hook is restored after each harness call"
    );
}

#[test]
fn malformed_raw_requests_are_answered_with_problem_failed() {
    let mut harness = PaletteHarness::open(make_echo, &Settings::new()).unwrap();

    let raw_search = harness.send_raw(SEARCH_SERVICE, vec![0xc1]).unwrap();
    let decoded_search = SearchAnswer::decode(&raw_search).unwrap();
    assert!(
        matches!(
            decoded_search,
            SearchAnswer::Problem {
                problem: Problem::Failed,
                ref message,
            } if message.contains("couldn't decode the request")
        ),
        "malformed search request becomes Problem::Failed: {decoded_search:?}"
    );

    let raw_ask = harness.send_raw(ASK_SERVICE, vec![0xc1]).unwrap();
    let decoded_ask = AskAnswer::decode(&raw_ask).unwrap();
    assert!(
        matches!(
            decoded_ask,
            AskAnswer::Problem {
                problem: Problem::Failed,
                ref message,
            } if message.contains("couldn't decode the request")
        ),
        "malformed ask request becomes Problem::Failed: {decoded_ask:?}"
    );

    assert_eq!(
        harness.send_raw("source.catalog", Vec::new()),
        Err("unsupported palette service `source.catalog`".into()),
        "unsupported service rejected"
    );
}

fn malformed_ask_with_long_key(key: &str) -> Vec<u8> {
    let key_bytes = key.as_bytes();
    let len = u16::try_from(key_bytes.len()).unwrap();
    let mut bytes = vec![
        0x93, // AskRequest: [question, context, thread]
        0xa1, b'q', // question: "q"
        0x95, // ChartContext: [symbol, timeframe, visible, nodes, rows]
        0xa0, // symbol: ""
        0xa0, // timeframe: ""
        0xc0, // visible: nil
        0x90, // nodes: []
        0x92, // Dataset: [columns, key]
        0x90, // columns: []
        0xda, // key: str16
    ];
    bytes.extend_from_slice(&len.to_be_bytes());
    bytes.extend_from_slice(key_bytes);
    bytes.push(0x00); // thread: 0
    bytes
}

#[test]
fn oversized_ask_decode_error_is_truncated_to_problem_failed() {
    let mut harness = PaletteHarness::open(make_echo, &Settings::new()).unwrap();
    // Multi-byte UTF-8 key exceeding MAX_MESSAGE_BYTES so truncation must land on a char boundary.
    let key = "€".repeat(400);
    let raw = harness
        .send_raw(ASK_SERVICE, malformed_ask_with_long_key(&key))
        .unwrap();
    let decoded = AskAnswer::decode(&raw).unwrap();
    assert!(
        matches!(
            decoded,
            AskAnswer::Problem {
                problem: Problem::Failed,
                ref message,
            } if message.starts_with("couldn't decode the request:")
                && message.len() <= MAX_MESSAGE_BYTES
                && message.len() >= MAX_MESSAGE_BYTES - 3
        ),
        "oversized decode error is truncated to a valid Problem::Failed: {decoded:?}"
    );
}

#[test]
fn harness_validates_request_and_answer_limits_and_update_failures() {
    let mut harness = PaletteHarness::open(make_echo, &Settings::new()).unwrap();

    assert!(
        harness.search(&search_req("", 0)).is_err(),
        "invalid search request rejected before sending"
    );
    assert!(
        harness
            .ask(&AskRequest {
                question: String::new(),
                context: None,
                thread: 0,
            })
            .is_err(),
        "invalid ask request rejected before sending"
    );
    let over_limit = harness.search(&search_req("too-many", 1)).unwrap_err();
    assert!(
        over_limit.contains("limit"),
        "answer_search rejects answers past request.limit: {over_limit}"
    );
    let raw_over = harness
        .send_raw(
            SEARCH_SERVICE,
            search_req("raw-too-many", 1).encode().unwrap(),
        )
        .unwrap();
    assert!(
        matches!(SearchAnswer::decode(&raw_over).unwrap(), SearchAnswer::Rows(rows) if rows.len() == 2),
        "respond_search sends both rows without checking request.limit"
    );
    assert_eq!(
        harness.search(&search_req("raw-too-many", 1)),
        Err(PaletteError::PastTheLimit.to_string()),
        "PaletteHarness::search rejects answers past request.limit via check_limit"
    );
    assert_eq!(
        harness.search(&search_req("silent", 1)),
        Err("the palette provider didn't answer the request".into()),
        "no reply reported cleanly"
    );
    assert_eq!(
        harness.search(&search_req("fail-update", 1)),
        Err("update aborted".into()),
        "update NodeError propagated"
    );
    assert_eq!(
        harness.search(&search_req("extra-output", 1)),
        Err("a palette provider has no outputs, but its update returned changes".into()),
        "non-empty outputs from a palette provider rejected"
    );
    assert_eq!(
        harness.search(&search_req("spin", 1)),
        Err("the palette provider didn't answer within 16 updates".into()),
        "infinite pending loop capped at MAX_UPDATE_ROUNDS"
    );
}

#[test]
fn harness_ticks_time_and_advances_seeded_rng() {
    let mut harness = PaletteHarness::open(make_echo, &Settings::new())
        .unwrap()
        .with_seed(42);
    harness.set_now(Timestamp(100));

    let mut expected_rng = Rng::new(42);
    let first_draw = expected_rng.next_u64();
    let second_draw = expected_rng.next_u64();

    assert_eq!(
        harness.search(&search_req("probe-context", 1)).unwrap(),
        SearchAnswer::Rows(vec![row(
            "ctx",
            &format!("t=100 start=true rng={first_draw}")
        )]),
        "first update sees custom timestamp, starting_over=true and seeded rng"
    );
    assert_eq!(
        harness.search(&search_req("probe-context", 1)).unwrap(),
        SearchAnswer::Rows(vec![row(
            "ctx",
            &format!("t=101 start=false rng={second_draw}")
        )]),
        "second update ticks timestamp, sets starting_over=false and advances rng"
    );
}

#[test]
fn harness_saturates_timestamp_at_i64_max() {
    let mut harness = PaletteHarness::open(make_echo, &Settings::new())
        .unwrap()
        .with_seed(7);
    harness.set_now(Timestamp(i64::MAX));
    let mut expected_rng = Rng::new(7);
    let first_draw = expected_rng.next_u64();
    let second_draw = expected_rng.next_u64();

    assert_eq!(
        harness.search(&search_req("probe-context", 1)).unwrap(),
        SearchAnswer::Rows(vec![row(
            "ctx",
            &format!("t={} start=true rng={first_draw}", i64::MAX)
        )]),
        "first update at i64::MAX doesn't overflow"
    );
    assert_eq!(
        harness.search(&search_req("probe-context", 1)).unwrap(),
        SearchAnswer::Rows(vec![row(
            "ctx",
            &format!("t={} start=false rng={second_draw}", i64::MAX)
        )]),
        "second update stays saturated at i64::MAX"
    );
}

#[test]
fn native_host_is_restored_after_provider_panics() {
    let mut harness = PaletteHarness::open(make_echo, &Settings::new()).unwrap();
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        harness.search(&search_req("panic", 1))
    }));
    assert!(caught.is_err(), "panicking provider unwinds through search");
    assert_eq!(
        serve_search().unwrap_err().message,
        "there's no host when a plugin runs natively",
        "native host hook is cleared after a provider panics"
    );
    let mut fresh = PaletteHarness::open(make_echo, &Settings::new()).unwrap();
    assert!(
        fresh.search(&search_req("ok", 1)).is_ok(),
        "a subsequent harness works cleanly after a panic"
    );
}

#[test]
fn harness_supports_storage_and_logs() {
    let mut harness = PaletteHarness::open(make_echo, &Settings::new()).unwrap();
    harness.set_storage("cached", b"hello-store".to_vec());
    assert_eq!(
        harness.storage("cached"),
        Some(b"hello-store".to_vec()),
        "storage getter reads set_storage"
    );
    assert_eq!(
        harness.search(&search_req("read-store", 1)).unwrap(),
        SearchAnswer::Rows(vec![row("store", "hello-store")]),
        "async storage::get result delivered on follow-up update"
    );
    assert_eq!(
        harness.search(&search_req("storage-ops", 1)).unwrap(),
        SearchAnswer::Rows(vec![row("store", "hello-store")]),
        "forgetting dropped storage calls keeps the live storage::get result"
    );
    assert_eq!(
        harness.storage("ephemeral"),
        Some(b"1".to_vec()),
        "storage::set persisted in harness store"
    );
    assert_eq!(
        harness.logs(),
        vec![(LogLevel::Info, "storage-ops-ran".into())],
        "logs recorded"
    );
}

#[test]
fn harness_supports_canned_http_outcomes() {
    let mut harness = PaletteHarness::open(make_echo, &Settings::new()).unwrap();
    let url = "https://api.example.com/search";

    let denied = harness.search(&search_req("http", 1)).unwrap();
    assert!(
        matches!(
            denied,
            SearchAnswer::Problem {
                problem: Problem::Denied,
                ..
            }
        ),
        "unregistered HTTP URL denied by default: {denied:?}"
    );

    harness.respond_http(
        url,
        Err(HostError {
            kind: ErrorKind::Denied,
            message: "blocked host".into(),
        }),
    );
    assert_eq!(
        harness.search(&search_req("http", 1)).unwrap(),
        SearchAnswer::Problem {
            problem: Problem::Denied,
            message: "blocked host".into(),
        },
        "explicit Denied HTTP response returned immediately"
    );

    harness.respond_http(
        url,
        Err(HostError {
            kind: ErrorKind::Failed,
            message: "connection refused".into(),
        }),
    );
    assert_eq!(
        harness.search(&search_req("http", 1)).unwrap(),
        SearchAnswer::Problem {
            problem: Problem::Unavailable,
            message: "connection refused".into(),
        },
        "non-Denied HTTP error delivered asynchronously"
    );

    harness.respond_http(
        url,
        Ok(HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: b"remote-hit".to_vec(),
        }),
    );
    assert_eq!(
        harness.search(&search_req("http", 1)).unwrap(),
        SearchAnswer::Rows(vec![row("net", "remote-hit")]),
        "canned HTTP Ok delivered asynchronously"
    );
}

#[test]
fn harness_refuses_forbidden_host_calls_and_tracks_dropped_servings() {
    let mut harness = PaletteHarness::open(make_echo, &Settings::new()).unwrap();
    assert_eq!(
        harness.search(&search_req("probe-refusals", 1)).unwrap(),
        SearchAnswer::Rows(vec![row("probe", "denied=9 dup=true/true bad=true")]),
        "every forbidden call denied, duplicate serve and bad respond malformed"
    );

    let mut drop_search =
        PaletteHarness::open(make_echo, &Settings::new().with("drop_search", true)).unwrap();
    let _first = drop_search.search(&search_req("once", 1)).unwrap();
    assert_eq!(
        drop_search.search(&search_req("again", 1)),
        Err("the palette provider isn't serving palette.search".into()),
        "dropping search Serving forgets search_call"
    );
    assert!(
        drop_search
            .ask(&AskRequest {
                question: "still-here".into(),
                context: None,
                thread: 0,
            })
            .is_ok(),
        "dropping search Serving leaves ask_call intact"
    );

    let mut drop_ask =
        PaletteHarness::open(make_echo, &Settings::new().with("drop_ask", true)).unwrap();
    let _first = drop_ask.search(&search_req("once", 1)).unwrap();
    assert_eq!(
        drop_ask.ask(&AskRequest {
            question: "again".into(),
            context: None,
            thread: 0,
        }),
        Err("the palette provider isn't serving palette.ask".into()),
        "dropping ask Serving forgets ask_call"
    );
    assert!(
        drop_ask.search(&search_req("still-here", 1)).is_ok(),
        "dropping ask Serving leaves search_call intact"
    );
}

#[test]
fn harness_refuses_unserved_providers_and_ports() {
    let mut silent = PaletteHarness::open(make_silent, &Settings::new()).unwrap();
    assert_eq!(
        silent.search(&search_req("x", 1)),
        Err("the palette provider isn't serving palette.search".into()),
        "unserved search"
    );
    assert_eq!(
        silent.ask(&AskRequest {
            question: "x".into(),
            context: None,
            thread: 0,
        }),
        Err("the palette provider isn't serving palette.ask".into()),
        "unserved ask"
    );
    assert_eq!(
        PaletteHarness::open(make_with_port, &Settings::new()).unwrap_err(),
        "a palette provider has no ports",
        "provider with ports refused"
    );
}

#[test]
fn concurrent_harnesses_isolate_calls_and_clean_up_on_drop() {
    let mut a = PaletteHarness::open(make_echo, &Settings::new().with("prefix", "A")).unwrap();
    let mut b = PaletteHarness::open(make_echo, &Settings::new().with("prefix", "B")).unwrap();
    assert_eq!(
        a.search(&search_req("one", 1)).unwrap(),
        SearchAnswer::Rows(vec![Row {
            id: "hit".into(),
            title: "A: one".into(),
            hint: "limit=1".into(),
            action: RowAction::Symbol("BTCUSD".into()),
        }]),
        "first harness answers with its own state"
    );
    assert_eq!(
        b.search(&search_req("two", 1)).unwrap(),
        SearchAnswer::Rows(vec![Row {
            id: "hit".into(),
            title: "B: two".into(),
            hint: "limit=1".into(),
            action: RowAction::Symbol("BTCUSD".into()),
        }]),
        "second harness answers with its own state"
    );

    drop(a);
    drop(b);
    let err = PaletteHarness::open(make_echo, &Settings::new().with("fail_after_serve", true))
        .unwrap_err();
    assert_eq!(err, "aborted after serving");
    for id in 0..10 {
        let outcome = results::arrive(vec![CallResult {
            id,
            outcome: Ok(Vec::new()),
        }]);
        assert!(
            outcome.is_err(),
            "call id {id} must not linger in waiting or abandoned after drop: {outcome:?}"
        );
    }
}

#[test]
fn response_decoders_refuse_unexpected_variants() {
    let unexpected = Response::Fed.encode().unwrap();
    assert_eq!(
        decode_init_response(&unexpected),
        Err("unexpected InitPalette response".into()),
        "init rejects non-Ports response"
    );
    assert_eq!(
        decode_update_response(&unexpected),
        Err("unexpected Update response".into()),
        "update rejects non-Changes response"
    );
}
