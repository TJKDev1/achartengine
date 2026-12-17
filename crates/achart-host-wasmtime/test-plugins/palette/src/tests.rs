use achart_host_wasmtime::testing::{
    Permission, Reply, TestHost, TestPalette, compare, plugin_node_in, plugin_palette_in,
    read_commands, read_services, read_settings_schema, with_section,
};
use achart_sdk::core::{
    Column, ColumnSpec, ColumnType, ColumnValues, Dataset, Graph, Licence, NodeDescription, Schema,
    Timestamp,
};
use achart_sdk::host::{ErrorKind, HostError, HttpResponse};
use achart_sdk::palette::{
    ASK_SERVICE, ASK_VERSION, AskAnswer, AskRequest, ChartContext, ContextNode, MAX_MESSAGE_BYTES,
    PaletteHarness, PanePlace, PlanStep, Problem, Row, RowAction, SEARCH_SERVICE, SEARCH_VERSION,
    Scope, SearchAnswer, SearchRequest, TimeRange,
};
use achart_sdk::{Setting, Settings, SettingsCodec as _};

use super::{node, palette_provider};

const FUEL: u64 = 100_000_000;
const PLUGIN: &str = "test.palette";
const ENDPOINT: &str = "https://palette.example.com/answer";

fn settings(mode: &str, prefix: &str) -> Settings {
    Settings::new()
        .with("mode", mode)
        .with("prefix", prefix)
        .with("url", ENDPOINT)
}

fn wasm() -> Vec<u8> {
    achart_host_wasmtime::build_plugin!().unwrap()
}

/// Runs the native `PaletteHarness` and the wasmtime `PluginPalette` side by side so every test
/// checks that both produce identical encoded bytes and decoded answers.
struct Both {
    host: TestHost,
    wasm: TestPalette,
    native: PaletteHarness,
    now: i64,
}

impl Both {
    fn open(host: TestHost, mode: &str, prefix: &str) -> Self {
        let cfg = settings(mode, prefix);
        let encoded = cfg.encode().unwrap();
        let wasm_palette = plugin_palette_in(&host, &wasm(), &encoded, FUEL, 11).unwrap();
        let native = PaletteHarness::open(palette_provider, &cfg)
            .unwrap()
            .with_seed(11);
        Self {
            host,
            wasm: wasm_palette,
            native,
            now: 0,
        }
    }

    fn send_wasm(&self, service: &str, bytes: Vec<u8>) -> Reply {
        self.host
            .bus
            .call_palette(PLUGIN, service, bytes, Licence::default())
            .unwrap()
    }

    fn step_wasm(&mut self) -> Result<(), String> {
        let _unreached = self.host.bus.deliver();
        let mut outcome = Ok(());
        if self.wasm.has_work() {
            self.now += 1;
            outcome = self
                .wasm
                .update(Timestamp(self.now))
                .map_err(|error| error.message);
        }
        let _unreached = self.host.bus.deliver();
        outcome
    }

    /// Drives wasmtime until `reply` arrives (one step for local, two for async HTTP).
    fn finish_wasm(&mut self, reply: &Reply) -> Vec<u8> {
        for _ in 0..4 {
            self.step_wasm().unwrap();
            if let Some(outcome) = reply.take() {
                return outcome.unwrap().message;
            }
        }
        panic!("wasm palette provider didn't reply");
    }

    fn search(&mut self, request: &SearchRequest) -> SearchAnswer {
        let encoded = request.encode().unwrap();
        let reply = self.send_wasm(SEARCH_SERVICE, encoded.clone());
        let wasm_bytes = self.finish_wasm(&reply);
        let native_bytes = self.native.send_raw(SEARCH_SERVICE, encoded).unwrap();
        assert_eq!(
            wasm_bytes, native_bytes,
            "search wire bytes match bit-for-bit for {request:?}"
        );
        let answer = SearchAnswer::decode(&wasm_bytes).unwrap();
        answer.check_limit(request).unwrap();
        answer
    }

    fn ask(&mut self, request: &AskRequest) -> AskAnswer {
        let encoded = request.encode().unwrap();
        let reply = self.send_wasm(ASK_SERVICE, encoded.clone());
        let wasm_bytes = self.finish_wasm(&reply);
        let native_bytes = self.native.send_raw(ASK_SERVICE, encoded).unwrap();
        assert_eq!(
            wasm_bytes, native_bytes,
            "ask wire bytes match bit-for-bit for {request:?}"
        );
        AskAnswer::decode(&wasm_bytes).unwrap()
    }

    fn raw(&mut self, service: &str, bytes: &[u8]) -> Vec<u8> {
        let reply = self.send_wasm(service, bytes.to_vec());
        let wasm_bytes = self.finish_wasm(&reply);
        let native_bytes = self.native.send_raw(service, bytes.to_vec()).unwrap();
        assert_eq!(
            wasm_bytes, native_bytes,
            "raw reply bytes match bit-for-bit for {service}"
        );
        wasm_bytes
    }
}

fn sample_context() -> ChartContext {
    let rows = Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(vec![Timestamp(10), Timestamp(20)]),
            ),
            Column::new("close", ColumnValues::F64(vec![100.0, 105.5])),
        ],
        Some("time"),
    )
    .unwrap();
    ChartContext {
        symbol: "BTCUSD".into(),
        timeframe: "1h".into(),
        visible: Some(TimeRange {
            start: Timestamp(10),
            end: Timestamp(20),
        }),
        nodes: vec![
            ContextNode {
                node: 42,
                plugin: "achart.sma".into(),
                name: "SMA 20".into(),
                inputs: Some(Settings::new().with("period", 20_i64)),
            },
            ContextNode {
                node: 99,
                plugin: "example.broker".into(),
                name: "Broker".into(),
                inputs: None,
            },
        ],
        rows: Some(rows),
    }
}

#[test]
fn search_matches_bit_for_bit_across_scopes_and_limits() {
    let mut both = Both::open(TestHost::default(), "local", "Desk");

    let SearchAnswer::Rows(rows) = both.search(&SearchRequest {
        query: String::new(),
        scope: None,
        limit: 10,
    }) else {
        panic!("expected rows");
    };
    let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(
        ids,
        ["sym-btc", "sym-eth", "sym-sol", "cmd-jump", "cmd-reset"],
        "outside a scope all five rows appear"
    );
    assert_eq!(
        rows[0].title, "Desk: BTC/USD",
        "prefix setting shapes titles"
    );

    assert_eq!(
        both.search(&SearchRequest {
            query: String::new(),
            scope: Some(Scope::Symbols),
            limit: 2,
        }),
        SearchAnswer::Rows(vec![
            Row {
                id: "sym-btc".into(),
                title: "Desk: BTC/USD".into(),
                hint: "Spot".into(),
                action: RowAction::Symbol("BTCUSD".into()),
            },
            Row {
                id: "sym-eth".into(),
                title: "Desk: ETH/USD".into(),
                hint: "Spot".into(),
                action: RowAction::Symbol("ETHUSD".into()),
            },
        ]),
        "Symbols scope keeps symbols and honours limit"
    );

    for other_scope in [Scope::Add, Scope::Settings, Scope::Workspaces, Scope::Ask] {
        assert_eq!(
            both.search(&SearchRequest {
                query: String::new(),
                scope: Some(other_scope),
                limit: 5,
            }),
            SearchAnswer::Rows(Vec::new()),
            "unrelated scope {other_scope:?} returns no rows"
        );
    }
}

#[test]
fn search_commands_arguments_and_query_filtering_match_bit_for_bit() {
    let mut both = Both::open(TestHost::default(), "local", "Desk");

    let jump = Row {
        id: "cmd-jump".into(),
        title: "Desk: Jump to BTC".into(),
        hint: "50 bars".into(),
        action: RowAction::Command {
            command: "jump".into(),
            arguments: Some(
                Settings::new()
                    .with("symbol", "BTCUSD")
                    .with("bars", 50_i64),
            ),
        },
    };
    let reset = Row {
        id: "cmd-reset".into(),
        title: "Desk: Reset notes".into(),
        hint: String::new(),
        action: RowAction::Command {
            command: "reset".into(),
            arguments: None,
        },
    };
    assert_eq!(
        both.search(&SearchRequest {
            query: String::new(),
            scope: Some(Scope::Commands),
            limit: 10,
        }),
        SearchAnswer::Rows(vec![jump.clone(), reset]),
        "Commands scope returns commands with and without arguments"
    );
    assert_eq!(
        both.search(&SearchRequest {
            query: "50 BARS".into(),
            scope: None,
            limit: 5,
        }),
        SearchAnswer::Rows(vec![jump]),
        "query matches hint case-insensitively"
    );
    let by_id = both.search(&SearchRequest {
        query: "sym-sol".into(),
        scope: None,
        limit: 5,
    });
    assert!(
        matches!(by_id, SearchAnswer::Rows(ref list) if list.len() == 1 && list[0].id == "sym-sol"),
        "query matches id"
    );
    let by_title = both.search(&SearchRequest {
        query: "eth/usd".into(),
        scope: None,
        limit: 5,
    });
    assert!(
        matches!(by_title, SearchAnswer::Rows(ref list) if list.len() == 1 && list[0].id == "sym-eth"),
        "query matches title"
    );
}

#[test]
fn ask_matches_bit_for_bit_across_threads_context_and_plans() {
    let mut both = Both::open(TestHost::default(), "local", "Desk");

    assert_eq!(
        both.ask(&AskRequest {
            question: "What is moving?".into(),
            context: None,
            thread: 1,
        }),
        AskAnswer::Answer {
            text: "Desk [thread 1 turn 1] (context=none): What is moving?".into(),
            plan: None,
        },
        "first turn without context"
    );

    let expected_plan = vec![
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
            node: 42,
            field: "period".into(),
            value: Setting::Int(34),
        },
    ];
    assert_eq!(
        both.ask(&AskRequest {
            question: "Build a PLAN for this chart".into(),
            context: Some(sample_context()),
            thread: 1,
        }),
        AskAnswer::Answer {
            text: "Desk [thread 1 turn 2] (symbol=BTCUSD tf=1h vis=true nodes=2 rows=2): \
                   Build a PLAN for this chart"
                .into(),
            plan: Some(expected_plan),
        },
        "follow-up increments turn and builds all three plan step kinds targeting node 42"
    );
}

#[test]
fn ask_threads_count_separately_and_default_set_node_without_context() {
    let mut both = Both::open(TestHost::default(), "local", "Desk");
    let _first = both.ask(&AskRequest {
        question: "hello".into(),
        context: None,
        thread: 1,
    });
    let AskAnswer::Answer { text, plan } = both.ask(&AskRequest {
        question: "plan default node".into(),
        context: None,
        thread: 2,
    }) else {
        panic!("expected answer");
    };
    assert_eq!(
        text, "Desk [thread 2 turn 1] (context=none): plan default node",
        "thread 2 starts its own turn counter"
    );
    assert_eq!(
        plan.unwrap().last(),
        Some(&PlanStep::Set {
            node: 1,
            field: "period".into(),
            value: Setting::Int(34),
        }),
        "without context nodes the Set step falls back to node 1"
    );
}

#[test]
fn search_and_ask_problems_and_malformed_requests_match_bit_for_bit() {
    let mut both = Both::open(TestHost::default(), "local", "Note");

    for (query, expected_problem, expected_msg) in [
        ("denied", Problem::Denied, "needs access"),
        ("unavailable", Problem::Unavailable, "provider busy"),
        ("failed", Problem::Failed, "search failed"),
    ] {
        assert_eq!(
            both.search(&SearchRequest {
                query: query.into(),
                scope: None,
                limit: 5,
            }),
            SearchAnswer::Problem {
                problem: expected_problem,
                message: expected_msg.into(),
            },
            "search problem {query}"
        );
    }

    for (question, expected_problem, expected_msg) in [
        ("denied", Problem::Denied, "api key missing"),
        ("unavailable", Problem::Unavailable, "model offline"),
        ("failed", Problem::Failed, "bad question"),
    ] {
        assert_eq!(
            both.ask(&AskRequest {
                question: question.into(),
                context: None,
                thread: 1,
            }),
            AskAnswer::Problem {
                problem: expected_problem,
                message: expected_msg.into(),
            },
            "ask problem {question}"
        );
    }

    let raw_search = both.raw(SEARCH_SERVICE, &[0xc1]);
    assert!(
        matches!(
            SearchAnswer::decode(&raw_search).unwrap(),
            SearchAnswer::Problem {
                problem: Problem::Failed,
                ..
            }
        ),
        "malformed search request becomes Problem::Failed"
    );
    let raw_ask = both.raw(ASK_SERVICE, &[0xc1]);
    assert!(
        matches!(
            AskAnswer::decode(&raw_ask).unwrap(),
            AskAnswer::Problem {
                problem: Problem::Failed,
                ..
            }
        ),
        "malformed ask request becomes Problem::Failed"
    );
}

#[test]
fn online_mode_answers_http_requests_bit_for_bit() {
    let host = TestHost::default();
    let ok_response = HttpResponse {
        status: 200,
        headers: Vec::new(),
        body: b"AAPL\n\nMSFT\nNVDA\n".to_vec(),
    };
    host.net
        .borrow_mut()
        .respond(ENDPOINT, Ok(ok_response.clone()));
    let mut both = Both::open(host, "online", "Cloud");
    both.native.respond_http(ENDPOINT, Ok(ok_response));

    assert_eq!(
        both.search(&SearchRequest {
            query: "tech".into(),
            scope: Some(Scope::Symbols),
            limit: 2,
        }),
        SearchAnswer::Rows(vec![
            Row {
                id: "remote-aapl".into(),
                title: "Cloud: AAPL".into(),
                hint: "Remote".into(),
                action: RowAction::Symbol("AAPL".into()),
            },
            Row {
                id: "remote-msft".into(),
                title: "Cloud: MSFT".into(),
                hint: "Remote".into(),
                action: RowAction::Symbol("MSFT".into()),
            },
        ]),
        "online search skips blank lines and respects limit"
    );
    assert_eq!(
        both.ask(&AskRequest {
            question: "summarize".into(),
            context: None,
            thread: 9,
        }),
        AskAnswer::Answer {
            text: "Cloud [remote thread 9]: AAPL\n\nMSFT\nNVDA".into(),
            plan: None,
        },
        "online ask answers from HTTP response"
    );
}

#[test]
fn online_mode_answers_malformed_requests_with_problem_failed_bit_for_bit() {
    let mut both = Both::open(TestHost::default(), "online", "Cloud");
    assert!(
        matches!(
            SearchAnswer::decode(&both.raw(SEARCH_SERVICE, &[0xc1])).unwrap(),
            SearchAnswer::Problem {
                problem: Problem::Failed,
                ..
            }
        ),
        "online malformed search"
    );
    assert!(
        matches!(
            AskAnswer::decode(&both.raw(ASK_SERVICE, &[0xc1])).unwrap(),
            AskAnswer::Problem {
                problem: Problem::Failed,
                ..
            }
        ),
        "online malformed ask"
    );
}

#[test]
fn online_mode_maps_http_failure_to_unavailable_bit_for_bit() {
    let fail_err = HostError {
        kind: ErrorKind::Failed,
        message: "upstream down".into(),
    };
    let host = TestHost::default();
    host.net
        .borrow_mut()
        .respond(ENDPOINT, Err(fail_err.clone()));
    let mut failing = Both::open(host, "online", "Cloud");
    failing.native.respond_http(ENDPOINT, Err(fail_err));

    assert_eq!(
        failing.search(&SearchRequest {
            query: "x".into(),
            scope: None,
            limit: 5,
        }),
        SearchAnswer::Problem {
            problem: Problem::Unavailable,
            message: "upstream down".into(),
        },
        "online search failure maps to Unavailable"
    );
    assert_eq!(
        failing.ask(&AskRequest {
            question: "x".into(),
            context: None,
            thread: 1,
        }),
        AskAnswer::Problem {
            problem: Problem::Unavailable,
            message: "upstream down".into(),
        },
        "online ask failure maps to Unavailable"
    );
}

#[test]
fn online_mode_without_net_grant_answers_denied_natively_and_on_wasmtime() {
    let denied_host = TestHost {
        approved: Some(vec![Permission::Storage]),
        ..TestHost::default()
    };
    let mut both = Both::open(denied_host, "online", "Cloud");
    let req = SearchRequest {
        query: "x".into(),
        scope: None,
        limit: 5,
    };
    let search_reply = both.send_wasm(SEARCH_SERVICE, req.encode().unwrap());
    let wasm_search = SearchAnswer::decode(&both.finish_wasm(&search_reply)).unwrap();
    let native_search = both.native.search(&req).unwrap();
    for (side, answer) in [("wasm", wasm_search), ("native", native_search)] {
        assert!(
            matches!(
                answer,
                SearchAnswer::Problem {
                    problem: Problem::Denied,
                    ..
                }
            ),
            "{side} search without net grant answers Denied: {answer:?}"
        );
    }

    let ask_req = AskRequest {
        question: "x".into(),
        context: None,
        thread: 1,
    };
    let ask_reply = both.send_wasm(ASK_SERVICE, ask_req.encode().unwrap());
    let wasm_ask = AskAnswer::decode(&both.finish_wasm(&ask_reply)).unwrap();
    let native_ask = both.native.ask(&ask_req).unwrap();
    for (side, answer) in [("wasm", wasm_ask), ("native", native_ask)] {
        assert!(
            matches!(
                answer,
                AskAnswer::Problem {
                    problem: Problem::Denied,
                    ..
                }
            ),
            "{side} ask without net grant answers Denied: {answer:?}"
        );
    }
}

#[test]
fn compiled_module_carries_sections_and_isolates_and_clears_palette_store() {
    let bytes = wasm();
    let services = read_services(&bytes).unwrap();
    assert_eq!(
        services.provided(SEARCH_SERVICE).map(|v| v.to_string()),
        Some(SEARCH_VERSION.into()),
        "declares palette.search"
    );
    assert_eq!(
        services.provided(ASK_SERVICE).map(|v| v.to_string()),
        Some(ASK_VERSION.into()),
        "declares palette.ask"
    );
    let commands = read_commands(&bytes).unwrap();
    assert_eq!(commands.commands.len(), 2, "declares jump and reset");
    assert!(
        commands.commands[0].parameters.is_some(),
        "jump command carries parameters schema"
    );
    assert!(
        read_settings_schema(&bytes).unwrap().is_some(),
        "declares settings schema"
    );

    let host = TestHost::default();
    let both = Both::open(host.clone(), "local", "Private");
    assert_eq!(
        both.native.storage("palette"),
        Some(b"Private".to_vec()),
        "native harness keeps palette store"
    );
    assert_eq!(
        host.palette_storage
            .borrow()
            .backend()
            .get(PLUGIN, "palette"),
        Some(b"Private".as_slice()),
        "wasm palette writes to palette_storage"
    );
    assert_eq!(
        host.storage.borrow().keys(PLUGIN),
        Vec::<String>::new(),
        "node storage is untouched by palette init"
    );

    let upgraded = with_section(&bytes, "achart.extra", b"v2").unwrap();
    let _p2 = plugin_palette_in(
        &host,
        &upgraded,
        &settings("local", "Fresh").encode().unwrap(),
        FUEL,
        2,
    )
    .unwrap();
    assert_eq!(
        host.palette_storage
            .borrow()
            .backend()
            .get(PLUGIN, "palette"),
        Some(b"Fresh".as_slice()),
        "upgraded module gets a clean store with its new value"
    );
}

#[test]
fn graph_node_matches_native_and_writes_to_node_store_independently() {
    let host = TestHost::default();
    let cfg = settings("local", "Note");
    let encoded = cfg.encode().unwrap();
    let (plugin_node, _link) = plugin_node_in(&host, &wasm(), &encoded, FUEL).unwrap();
    assert_eq!(
        plugin_node.outputs(),
        [Schema {
            columns: vec![ColumnSpec::new("tick", ColumnType::I64)],
            key: None,
            tags: Vec::new(),
        }],
        "node declares its tick output schema"
    );
    assert_eq!(
        host.storage.borrow().get(PLUGIN, "node"),
        Some(b"built".as_slice()),
        "node init wrote to node store"
    );
    assert_eq!(
        host.palette_storage.borrow().backend().get(PLUGIN, "node"),
        None,
        "palette store has no node keys"
    );

    let native_node = Box::new(node(&cfg).unwrap());
    let outputs = compare(native_node, plugin_node, &[Vec::new(), Vec::new()]).unwrap();
    let expected =
        Dataset::new(vec![Column::new("tick", ColumnValues::I64(vec![1]))], None).unwrap();
    assert_eq!(
        outputs,
        vec![Some(expected)],
        "graph node outputs the step timestamp matching native to the bit"
    );

    let (second_node, _link) = plugin_node_in(&host, &wasm(), &encoded, FUEL).unwrap();
    let mut graph = Graph::with_seed(1);
    let id = graph.add_node(
        second_node,
        NodeDescription {
            kind: PLUGIN.into(),
            settings: encoded,
            settings_version: 1,
        },
    );
    assert!(graph.wake(id), "wake graph node");
    graph.step(Timestamp(77)).unwrap();
    let expected_tick =
        Dataset::new(vec![Column::new("tick", ColumnValues::I64(vec![77]))], None).unwrap();
    assert_eq!(
        graph.output(id.output(0)),
        Some(&expected_tick),
        "node emits the graph step's timestamp"
    );
}

#[test]
fn trapping_in_search_or_ask_fails_pending_requests_on_wasmtime() {
    for (service, payload) in [
        (
            SEARCH_SERVICE,
            SearchRequest {
                query: "trap".into(),
                scope: None,
                limit: 5,
            }
            .encode()
            .unwrap(),
        ),
        (
            ASK_SERVICE,
            AskRequest {
                question: "trap".into(),
                context: None,
                thread: 1,
            }
            .encode()
            .unwrap(),
        ),
    ] {
        let host = TestHost::default();
        let mut palette = plugin_palette_in(
            &host,
            &wasm(),
            &settings("local", "Note").encode().unwrap(),
            FUEL,
            1,
        )
        .unwrap();
        let reply = host
            .bus
            .call_palette(PLUGIN, service, payload, Licence::default())
            .unwrap();
        let _unreached = host.bus.deliver();
        let error = palette.update(Timestamp(1)).unwrap_err();
        let _unreached = host.bus.deliver();
        assert!(
            error.message.contains("trapped"),
            "{service} trap reported: {error}"
        );
        assert!(
            matches!(
                reply.take(),
                Some(Err(HostError {
                    kind: ErrorKind::Failed,
                    ..
                }))
            ),
            "{service} pending request failed on trap"
        );
        assert!(!palette.has_work(), "trapped palette has no remaining work");
    }
}

#[test]
fn invalid_mode_setting_fails_palette_open() {
    let err = PaletteHarness::open(palette_provider, &settings("bogus", "Note")).unwrap_err();
    assert_eq!(err, "unknown mode `bogus`");
}

#[test]
fn online_mode_caps_oversized_decode_and_host_error_messages_bit_for_bit() {
    let long_error = HostError {
        kind: ErrorKind::Failed,
        message: "€".repeat(400),
    };
    let host = TestHost::default();
    host.net
        .borrow_mut()
        .respond(ENDPOINT, Err(long_error.clone()));
    let mut both = Both::open(host, "online", "Cloud");
    both.native.respond_http(ENDPOINT, Err(long_error));

    let search = both.search(&SearchRequest {
        query: "x".into(),
        scope: None,
        limit: 5,
    });
    assert!(
        matches!(
            search,
            SearchAnswer::Problem {
                problem: Problem::Unavailable,
                ref message,
            } if message.len() <= MAX_MESSAGE_BYTES && message.len() >= MAX_MESSAGE_BYTES - 3
        ),
        "long host error capped in search: {search:?}"
    );

    let key = "€".repeat(400);
    let key_bytes = key.as_bytes();
    let len = u16::try_from(key_bytes.len()).unwrap();
    let mut bad_ask = vec![
        0x93, 0xa1, b'q', 0x95, 0xa0, 0xa0, 0xc0, 0x90, 0x92, 0x90, 0xda,
    ];
    bad_ask.extend_from_slice(&len.to_be_bytes());
    bad_ask.extend_from_slice(key_bytes);
    bad_ask.push(0x00);

    let raw_ask = both.raw(ASK_SERVICE, &bad_ask);
    let ask = AskAnswer::decode(&raw_ask).unwrap();
    assert!(
        matches!(
            ask,
            AskAnswer::Problem {
                problem: Problem::Failed,
                ref message,
            } if message.starts_with("couldn't decode the request:")
                && message.len() <= MAX_MESSAGE_BYTES
                && message.len() >= MAX_MESSAGE_BYTES - 3
        ),
        "long decode error capped in online ask: {ask:?}"
    );
}
