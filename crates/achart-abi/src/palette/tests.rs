use achart_core::{
    Column, ColumnMeta, ColumnValues, Dataset, Licence, LicenceRule, Precision, Timestamp, Unit,
    Validity,
};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use crate::data::write_dataset;
use crate::settings::{Setting, Settings, SettingsCodec, write_setting, write_settings};
use crate::tool::write_bin;
use crate::write::Writer;
use crate::{DecodeError, HostRequest, MAX_HOST_CALL_BYTES};

use super::{
    ASK_SERVICE, ASK_VERSION, AskAnswer, AskRequest, ChartContext, ContextNode, Declaration,
    MAX_ANSWER_BYTES, MAX_ARGUMENT_STR_BYTES, MAX_ARGUMENTS_BYTES, MAX_ASK_REQUEST_BYTES,
    MAX_CONTEXT_ROWS, MAX_HINT_BYTES, MAX_MESSAGE_BYTES, MAX_PLAN_STEPS, MAX_QUERY_BYTES,
    MAX_QUESTION_BYTES, MAX_ROW_ID_BYTES, MAX_SEARCH_ROWS, MAX_SET_VALUE_BYTES, MAX_SYMBOL_BYTES,
    MAX_TIMEFRAME_BYTES, MAX_TITLE_BYTES, PaletteError, PanePlace, PlanStep, Problem, Row,
    RowAction, SEARCH_SERVICE, SEARCH_VERSION, Scope, SearchAnswer, SearchRequest, TimeRange,
    check_declaration,
};

fn search_request(query: &str, scope: Option<Scope>, limit: u32) -> SearchRequest {
    SearchRequest {
        query: query.into(),
        scope,
        limit,
    }
}

fn command_row(id: &str, arguments: Option<Settings>) -> Row {
    Row {
        id: id.into(),
        title: "Open alert".into(),
        hint: "Alerts".into(),
        action: RowAction::Command {
            command: "open_alert".into(),
            arguments,
        },
    }
}

fn symbol_row(id: &str, symbol: &str) -> Row {
    Row {
        id: id.into(),
        title: symbol.into(),
        hint: String::new(),
        action: RowAction::Symbol(symbol.into()),
    }
}

fn prices_dataset(count: usize, licence: Licence) -> Dataset {
    let times: Vec<Timestamp> = (0..count)
        .map(|row| Timestamp(i64::try_from(row).unwrap() * 60))
        .collect();
    let closes: Vec<f64> = (0..count)
        .map(|row| 100.0 + f64::from(u32::try_from(row).unwrap()))
        .collect();
    let mut close_col = Column::new("close", ColumnValues::F64(closes));
    close_col.meta = ColumnMeta {
        precision: Precision::Decimals(2),
        unit: Unit::Label("USD".into()),
        licence,
    };
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            close_col,
        ],
        Some("time"),
    )
    .unwrap()
}

fn chart_context() -> ChartContext {
    ChartContext {
        symbol: "BTC/USDT".into(),
        timeframe: "1h".into(),
        visible: Some(TimeRange {
            start: Timestamp(1_000),
            end: Timestamp(2_000),
        }),
        nodes: vec![
            ContextNode {
                node: 1,
                plugin: "achart.rsi".into(),
                name: "RSI (14)".into(),
                inputs: Some(Settings::new().with("period", 14_i64)),
            },
            ContextNode {
                node: 2,
                plugin: "example.webhook".into(),
                name: "Webhook".into(),
                inputs: None,
            },
        ],
        rows: Some(prices_dataset(3, Licence::default())),
    }
}

/// Builds a `Settings` map whose canonical MessagePack encoding is exactly `target` bytes,
/// keeping every key and string value within `max_str` bytes.
fn settings_of_encoded_len(target: usize, max_str: usize) -> Settings {
    let mut settings = Settings::new();
    let mut index = 0_u32;
    loop {
        let current = settings.encode().unwrap().len();
        assert!(
            current <= target,
            "overshot {target} bytes while building settings ({current})"
        );
        if current == target {
            return settings;
        }
        let remaining = target - current;
        let key = format!("k{index:03}");
        index += 1;
        // Try fitting the exact remaining budget with one short value first.
        for str_len in (0..=max_str).rev() {
            let candidate = settings.clone().with(&key, "v".repeat(str_len));
            let len = candidate.encode().unwrap().len();
            if len == target {
                return candidate;
            }
            if len < target && remaining > 40 {
                settings = candidate;
                break;
            }
        }
        if settings.encode().unwrap().len() == current {
            // Fall back to a bool entry (1 byte value) to bridge small gaps.
            let with_bool = settings.clone().with(&key, true);
            let next_len = with_bool.encode().unwrap().len();
            assert!(
                next_len > current,
                "adding a setting must increase encoded length"
            );
            assert!(
                next_len <= target,
                "cannot reach exact encoded length {target} from {current}"
            );
            settings = with_bool;
        }
    }
}

/// Writes a `SearchRequest` without validation, so the decoder can be tested against invalid wire
/// values.
fn unchecked_search_request(query: &str, scope: Option<u64>, limit: u64) -> Vec<u8> {
    let mut writer = Writer::new();
    writer.array(3);
    writer.str(query);
    match scope {
        Some(code) => writer.uint(code),
        None => writer.nil(),
    }
    writer.uint(limit);
    writer.finish().unwrap()
}

/// Writes a `SearchAnswer::Rows` without validation.
fn unchecked_search_rows(rows: &[Row]) -> Vec<u8> {
    let mut writer = Writer::new();
    writer.array(2);
    writer.uint(0);
    writer.array(rows.len());
    for row in rows {
        writer.array(4);
        writer.str(&row.id);
        writer.str(&row.title);
        writer.str(&row.hint);
        match &row.action {
            RowAction::Command { command, arguments } => {
                writer.array(3);
                writer.uint(0);
                writer.str(command);
                match arguments {
                    Some(settings) => write_bin(&mut writer, &settings.encode().unwrap()),
                    None => writer.nil(),
                }
            }
            RowAction::Symbol(symbol) => {
                writer.array(2);
                writer.uint(1);
                writer.str(symbol);
            }
        }
    }
    writer.finish().unwrap()
}

/// Writes an `AskRequest` without validation.
fn unchecked_ask_request(request: &AskRequest) -> Vec<u8> {
    let mut writer = Writer::new();
    writer.array(3);
    writer.str(&request.question);
    match &request.context {
        Some(context) => {
            writer.array(5);
            writer.str(&context.symbol);
            writer.str(&context.timeframe);
            match context.visible {
                Some(visible) => {
                    writer.array(2);
                    writer.int(visible.start.0);
                    writer.int(visible.end.0);
                }
                None => writer.nil(),
            }
            writer.array(context.nodes.len());
            for node in &context.nodes {
                writer.array(4);
                writer.uint(node.node);
                writer.str(&node.plugin);
                writer.str(&node.name);
                match &node.inputs {
                    Some(inputs) => write_settings(&mut writer, inputs),
                    None => writer.nil(),
                }
            }
            match &context.rows {
                Some(rows) => write_dataset(&mut writer, rows),
                None => writer.nil(),
            }
        }
        None => writer.nil(),
    }
    writer.uint(request.thread);
    writer.finish().unwrap()
}

/// Writes an `AskAnswer::Answer` without validation.
fn unchecked_ask_answer(text: &str, plan: Option<&[PlanStep]>) -> Vec<u8> {
    let mut writer = Writer::new();
    writer.array(3);
    writer.uint(0);
    writer.str(text);
    match plan {
        Some(steps) => {
            writer.array(steps.len());
            for step in steps {
                match step {
                    PlanStep::Command { command, arguments } => {
                        writer.array(3);
                        writer.uint(0);
                        writer.str(command);
                        match arguments {
                            Some(settings) => write_bin(&mut writer, &settings.encode().unwrap()),
                            None => writer.nil(),
                        }
                    }
                    PlanStep::Add {
                        plugin,
                        inputs,
                        place,
                    } => {
                        writer.array(4);
                        writer.uint(1);
                        writer.str(plugin);
                        write_bin(&mut writer, &inputs.encode().unwrap());
                        writer.uint(place.code());
                    }
                    PlanStep::Set { node, field, value } => {
                        writer.array(4);
                        writer.uint(2);
                        writer.uint(*node);
                        writer.str(field);
                        let mut val_writer = Writer::new();
                        write_setting(&mut val_writer, value);
                        write_bin(&mut writer, &val_writer.finish().unwrap());
                    }
                    PlanStep::PluginCommand {
                        plugin,
                        command,
                        arguments,
                    } => {
                        writer.array(4);
                        writer.uint(3);
                        writer.str(plugin);
                        writer.str(command);
                        match arguments {
                            Some(settings) => write_bin(&mut writer, &settings.encode().unwrap()),
                            None => writer.nil(),
                        }
                    }
                }
            }
        }
        None => writer.nil(),
    }
    writer.finish().unwrap()
}

#[test]
fn constants_match_adr_0075() {
    assert_eq!(SEARCH_SERVICE, "palette.search", "search service name");
    assert_eq!(SEARCH_VERSION, "0.1.0", "search contract version");
    assert_eq!(ASK_SERVICE, "palette.ask", "ask service name");
    assert_eq!(ASK_VERSION, "0.2.0", "ask contract version");
    assert_eq!(MAX_QUERY_BYTES, 256, "query cap");
    assert_eq!(MAX_SEARCH_ROWS, 20, "search rows cap");
    assert_eq!(MAX_ROW_ID_BYTES, 128, "row id cap");
    assert_eq!(MAX_TITLE_BYTES, 96, "row title cap");
    assert_eq!(MAX_HINT_BYTES, 128, "row hint cap");
    assert_eq!(MAX_SYMBOL_BYTES, 64, "symbol cap");
    assert_eq!(MAX_TIMEFRAME_BYTES, 16, "timeframe cap");
    assert_eq!(MAX_ARGUMENTS_BYTES, 1024, "arguments cap");
    assert_eq!(MAX_ARGUMENT_STR_BYTES, 64, "argument string cap");
    assert_eq!(MAX_MESSAGE_BYTES, 1024, "problem message cap");
    assert_eq!(MAX_QUESTION_BYTES, 2048, "question cap");
    assert_eq!(MAX_CONTEXT_ROWS, 1000, "context rows cap");
    assert_eq!(MAX_ASK_REQUEST_BYTES, 56 * 1024, "ask request cap");
    assert_eq!(MAX_ANSWER_BYTES, 8 * 1024, "ask answer cap");
    assert_eq!(MAX_PLAN_STEPS, 16, "plan steps cap");
    assert_eq!(MAX_SET_VALUE_BYTES, 64, "set value cap");
}

#[test]
fn scopes_match_adr_0075_codes_and_prefixes() {
    let expected = [
        (Scope::Commands, 0_u8, '>'),
        (Scope::Symbols, 1, '@'),
        (Scope::Add, 2, '+'),
        (Scope::Settings, 3, '#'),
        (Scope::Workspaces, 4, '~'),
        (Scope::Ask, 5, '!'),
    ];
    assert_eq!(Scope::ALL.len(), expected.len(), "every scope listed");
    for ((scope, code, prefix), listed) in expected.into_iter().zip(Scope::ALL) {
        assert_eq!(scope, listed, "Scope::ALL order");
        assert_eq!(scope.code(), code, "{scope:?} code");
        assert_eq!(
            Scope::from_code(u64::from(code)),
            Some(scope),
            "{scope:?} from_code"
        );
        assert_eq!(scope.prefix(), prefix, "{scope:?} prefix");
        assert_eq!(
            Scope::from_prefix(prefix),
            Some(scope),
            "{scope:?} from_prefix"
        );
    }
    assert_eq!(Scope::from_code(6), None, "past Ask");
    assert_eq!(Scope::from_code(u64::MAX), None, "u64::MAX");
    assert_eq!(Scope::from_prefix('?'), None, "unknown prefix");
}

#[test]
fn palette_declaration_requires_matching_contracts_and_provider() {
    let decl = |search, ask, palette| Declaration {
        search,
        ask,
        palette,
    };
    let needs_provider =
        "a plugin that provides palette.search or palette.ask needs a palette provider";
    let cases = [
        (decl(None, None, false), Ok(()), "neither"),
        (
            decl(Some(SEARCH_VERSION), None, true),
            Ok(()),
            "search only",
        ),
        (decl(None, Some(ASK_VERSION), true), Ok(()), "ask only"),
        (
            decl(Some("0.1.4"), Some("0.2.9"), true),
            Ok(()),
            "both patches",
        ),
        (
            decl(None, None, true),
            Err("a plugin with a palette provider must provide palette.search or palette.ask"),
            "provider without contracts",
        ),
        (
            decl(Some(SEARCH_VERSION), None, false),
            Err(needs_provider),
            "search only",
        ),
        (
            decl(None, Some(ASK_VERSION), false),
            Err(needs_provider),
            "ask only",
        ),
        (
            decl(Some(SEARCH_VERSION), Some(ASK_VERSION), false),
            Err(needs_provider),
            "both",
        ),
    ];
    for (declaration, expected, case) in cases {
        assert_eq!(check_declaration(declaration), expected, "{case}");
    }
}

#[test]
fn palette_declaration_refuses_incompatible_contract_versions() {
    let decl = |search, ask| Declaration {
        search,
        ask,
        palette: true,
    };
    let bad_search =
        "a plugin must provide palette.search in a version the SDK's palette module speaks";
    let bad_ask = "a plugin must provide palette.ask in a version the SDK's palette module speaks";
    for version in ["0.2.0", "0.0.9", "1.0.0", "bad"] {
        assert_eq!(
            check_declaration(decl(Some(version), None)),
            Err(bad_search),
            "search {version}"
        );
    }
    // Ask is at 0.2 since the plugin command step (#512), so a 0.1 provider is refused too.
    for version in ["0.1.0", "0.3.0", "0.0.9", "1.0.0", "bad"] {
        assert_eq!(
            check_declaration(decl(None, Some(version))),
            Err(bad_ask),
            "ask {version}"
        );
        assert_eq!(
            check_declaration(decl(Some(SEARCH_VERSION), Some(version))),
            Err(bad_ask),
            "valid search with bad ask {version}"
        );
    }
}

#[test]
fn search_requests_round_trip() {
    let mut requests = vec![
        search_request("", None, 1),
        search_request("btc", None, MAX_SEARCH_ROWS),
    ];
    for scope in Scope::ALL {
        requests.push(search_request("rsi", Some(scope), 10));
    }
    for request in requests {
        let bytes = request.encode().unwrap();
        assert_eq!(
            SearchRequest::decode(&bytes),
            Ok(request.clone()),
            "{request:?}"
        );
    }
}

#[test]
fn search_answers_round_trip() {
    let args = Settings::new()
        .with("enabled", true)
        .with("level", 100_000_i64)
        .with("threshold", 1.5_f64)
        .with("note", "breakout");
    let answers = [
        SearchAnswer::Rows(Vec::new()),
        SearchAnswer::Rows(vec![
            command_row("alert:1", None),
            command_row("alert:2", Some(Settings::new())),
            command_row("alert:3", Some(args)),
            symbol_row("sym:btc", "BTC/USDT"),
        ]),
        SearchAnswer::Problem {
            problem: Problem::Denied,
            message: "needs api.example.com".into(),
        },
        SearchAnswer::Problem {
            problem: Problem::Unavailable,
            message: "rate limited".into(),
        },
        SearchAnswer::Problem {
            problem: Problem::Failed,
            message: String::new(),
        },
    ];
    for answer in answers {
        let bytes = answer.encode().unwrap();
        assert_eq!(
            SearchAnswer::decode(&bytes),
            Ok(answer.clone()),
            "{answer:?}"
        );
    }
}

#[test]
fn search_layout_is_fixed() {
    assert_eq!(
        search_request("a", Some(Scope::Symbols), 5)
            .encode()
            .unwrap(),
        [0x93, 0xa1, b'a', 1, 5],
        "search request with scope"
    );
    assert_eq!(
        search_request("", None, 1).encode().unwrap(),
        [0x93, 0xa0, 0xc0, 1],
        "search request without scope"
    );
    let answer = SearchAnswer::Rows(vec![
        Row {
            id: "r1".into(),
            title: "t".into(),
            hint: "h".into(),
            action: RowAction::Command {
                command: "go".into(),
                arguments: Some(Settings::new().with("n", 2_i64)),
            },
        },
        Row {
            id: "r2".into(),
            title: "s".into(),
            hint: String::new(),
            action: RowAction::Symbol("BTC".into()),
        },
    ]);
    assert_eq!(
        answer.encode().unwrap(),
        [
            0x92, 0, 0x92, // [0, [2 rows]]
            0x94, 0xa2, b'r', b'1', 0xa1, b't', 0xa1, b'h', // row 1 metadata
            0x93, 0, 0xa2, b'g', b'o', 0xc4, 4, 0x81, 0xa1, b'n', 2, // command + bin({n: 2})
            0x94, 0xa2, b'r', b'2', 0xa1, b's', 0xa0, // row 2 metadata
            0x92, 1, 0xa3, b'B', b'T', b'C', // symbol
        ],
        "search rows layout"
    );
    for (problem, code) in [
        (Problem::Denied, 0),
        (Problem::Unavailable, 1),
        (Problem::Failed, 2),
    ] {
        let problem_answer = SearchAnswer::Problem {
            problem,
            message: "no".into(),
        };
        assert_eq!(
            problem_answer.encode().unwrap(),
            [0x93, 1, code, 0xa2, b'n', b'o'],
            "search problem {problem:?}"
        );
    }
}

#[test]
fn search_requests_that_break_a_rule_are_refused_both_ways() {
    let cases = [
        (
            search_request(&"q".repeat(MAX_QUERY_BYTES + 1), None, 1),
            PaletteError::QueryTooLong,
            1,
            "query past limit",
        ),
        (
            search_request("", None, 0),
            PaletteError::LimitOutOfRange,
            3,
            "limit of 0",
        ),
        (
            search_request("", None, MAX_SEARCH_ROWS + 1),
            PaletteError::LimitOutOfRange,
            3,
            "limit past max rows",
        ),
    ];
    for (request, error, expected_at, case) in cases {
        assert_eq!(request.encode(), Err(error), "{case}: encoding");
        let bytes = unchecked_search_request(
            &request.query,
            request.scope.map(|scope| u64::from(scope.code())),
            u64::from(request.limit),
        );
        assert_eq!(
            SearchRequest::decode(&bytes),
            Err(DecodeError::Malformed {
                expected: error.rule(),
                at: expected_at
            }),
            "{case}: decoding"
        );
    }
    let at_limits = search_request(
        &"q".repeat(MAX_QUERY_BYTES),
        Some(Scope::Ask),
        MAX_SEARCH_ROWS,
    );
    assert_eq!(
        SearchRequest::decode(&at_limits.encode().unwrap()),
        Ok(at_limits),
        "search request at limits"
    );
}

#[test]
fn search_request_bad_scope_and_u64_limit_are_refused() {
    assert_eq!(
        SearchRequest::decode(&unchecked_search_request("", Some(6), 1)),
        Err(DecodeError::Malformed {
            expected: "a palette scope: 0 to 5",
            at: 2
        }),
        "scope 6"
    );
    let past_u32 = [0x93, 0xa0, 0xc0, 0xcf, 0, 0, 0, 1, 0, 0, 0, 1];
    assert_eq!(
        SearchRequest::decode(&past_u32),
        Err(DecodeError::Malformed {
            expected: PaletteError::LimitOutOfRange.rule(),
            at: 3
        }),
        "limit past u32"
    );
}

fn broken_search_row_fields() -> Vec<(Vec<Row>, PaletteError, &'static str)> {
    let too_many: Vec<Row> = (0..=MAX_SEARCH_ROWS)
        .map(|index| symbol_row(&index.to_string(), "BTC"))
        .collect();
    vec![
        (too_many, PaletteError::TooManyRows, "too many rows"),
        (
            vec![
                symbol_row("dup", "BTC"),
                symbol_row("ok", "ETH"),
                symbol_row("dup", "SOL"),
            ],
            PaletteError::RepeatedRowId,
            "repeated row id",
        ),
        (
            vec![symbol_row("", "BTC")],
            PaletteError::RowIdOutOfRange,
            "empty row id",
        ),
        (
            vec![symbol_row(&"i".repeat(MAX_ROW_ID_BYTES + 1), "BTC")],
            PaletteError::RowIdOutOfRange,
            "long row id",
        ),
        (
            vec![Row {
                title: String::new(),
                ..symbol_row("a", "BTC")
            }],
            PaletteError::TitleOutOfRange,
            "empty title",
        ),
        (
            vec![Row {
                title: "t".repeat(MAX_TITLE_BYTES + 1),
                ..symbol_row("a", "BTC")
            }],
            PaletteError::TitleOutOfRange,
            "long title",
        ),
        (
            vec![Row {
                hint: "h".repeat(MAX_HINT_BYTES + 1),
                ..symbol_row("a", "BTC")
            }],
            PaletteError::HintTooLong,
            "long hint",
        ),
    ]
}

fn broken_search_row_actions() -> Vec<(Vec<Row>, PaletteError, &'static str)> {
    let long_args = settings_of_encoded_len(MAX_ARGUMENTS_BYTES + 1, MAX_ARGUMENT_STR_BYTES);
    let long_arg_val = Settings::new().with("note", "a".repeat(MAX_ARGUMENT_STR_BYTES + 1));
    let long_arg_key = Settings::new().with("k".repeat(MAX_ARGUMENT_STR_BYTES + 1), true);
    let row = |action| Row {
        action,
        ..symbol_row("a", "BTC")
    };
    vec![
        (
            vec![row(RowAction::Command {
                command: "BadId".into(),
                arguments: None,
            })],
            PaletteError::InvalidCommandId,
            "invalid command id",
        ),
        (
            vec![row(RowAction::Symbol(String::new()))],
            PaletteError::SymbolOutOfRange,
            "empty symbol",
        ),
        (
            vec![row(RowAction::Symbol("S".repeat(MAX_SYMBOL_BYTES + 1)))],
            PaletteError::SymbolOutOfRange,
            "long symbol",
        ),
        (
            vec![command_row("a", Some(long_args))],
            PaletteError::ArgumentsTooLarge,
            "arguments past 1 KiB",
        ),
        (
            vec![command_row("a", Some(long_arg_val))],
            PaletteError::ArgumentStringTooLong,
            "argument string past 64",
        ),
        (
            vec![command_row("a", Some(long_arg_key))],
            PaletteError::ArgumentStringTooLong,
            "argument key past 64",
        ),
    ]
}

#[test]
fn search_answers_that_break_a_rule_are_refused_both_ways() {
    for (rows, error, case) in broken_search_row_fields()
        .into_iter()
        .chain(broken_search_row_actions())
    {
        assert_eq!(
            SearchAnswer::Rows(rows.clone()).encode(),
            Err(error),
            "{case}: encoding"
        );
        assert!(
            matches!(
                SearchAnswer::decode(&unchecked_search_rows(&rows)),
                Err(DecodeError::Malformed { expected, .. }) if expected == error.rule()
            ),
            "{case}: decoding"
        );
    }
}

#[test]
fn search_answer_at_every_limit_fits_in_a_host_call() {
    let max_args = settings_of_encoded_len(MAX_ARGUMENTS_BYTES, MAX_ARGUMENT_STR_BYTES);
    let exact_str_args = Settings::new().with(
        "k".repeat(MAX_ARGUMENT_STR_BYTES),
        "v".repeat(MAX_ARGUMENT_STR_BYTES),
    );
    let rows: Vec<Row> = (0..MAX_SEARCH_ROWS)
        .map(|index| Row {
            id: format!("{index:0>MAX_ROW_ID_BYTES$}"),
            title: "t".repeat(MAX_TITLE_BYTES),
            hint: "h".repeat(MAX_HINT_BYTES),
            action: if index == 0 {
                RowAction::Symbol("S".repeat(MAX_SYMBOL_BYTES))
            } else if index == 1 {
                RowAction::Command {
                    command: "c".repeat(64),
                    arguments: Some(exact_str_args.clone()),
                }
            } else {
                RowAction::Command {
                    command: "c".repeat(64),
                    arguments: Some(max_args.clone()),
                }
            },
        })
        .collect();
    let answer = SearchAnswer::Rows(rows);
    let bytes = answer.encode().unwrap();
    assert_eq!(
        SearchAnswer::decode(&bytes),
        Ok(answer),
        "search answer at every limit round-trips"
    );
    let respond = HostRequest::Respond {
        request: u64::MAX,
        response: &bytes,
    };
    let call = respond.encode().unwrap();
    assert!(
        call.len() <= usize::try_from(MAX_HOST_CALL_BYTES).unwrap(),
        "respond call of {} bytes exceeds MAX_HOST_CALL_BYTES",
        call.len()
    );
}

#[test]
fn search_answer_check_limit_enforces_request_limit() {
    let rows = SearchAnswer::Rows(vec![symbol_row("a", "BTC"), symbol_row("b", "ETH")]);
    assert_eq!(
        rows.check_limit(&search_request("", None, 2)),
        Ok(()),
        "at limit"
    );
    assert_eq!(
        rows.check_limit(&search_request("", None, 1)),
        Err(PaletteError::PastTheLimit),
        "past limit"
    );
    let problem = SearchAnswer::Problem {
        problem: Problem::Unavailable,
        message: "busy".into(),
    };
    assert_eq!(
        problem.check_limit(&search_request("", None, 1)),
        Ok(()),
        "problem ignores row limit"
    );
}

#[test]
fn search_answer_unknown_tags_and_empty_actions_are_refused() {
    const ANSWER: &str = "a palette search answer: [0, rows] or [1, problem, message]";
    const ACTION: &str = "a row's action: [0, command, arguments] or [1, symbol]";
    let cases: [(&[u8], &str, usize, &str); 9] = [
        (&[0x90], ANSWER, 0, "empty answer array"),
        (
            &[0x93, 0, 0x90, 0xc0],
            ANSWER,
            0,
            "rows answer with 3 fields",
        ),
        (&[0x92, 1, 0], ANSWER, 0, "problem answer with 2 fields"),
        (&[0x93, 2, 0, 0xa0], ANSWER, 0, "unknown answer tag 2"),
        (
            &[0x93, 1, 3, 0xa0],
            "a problem: 0 to 2",
            2,
            "unknown problem code 3",
        ),
        (
            &[
                0x92, 0, 0x92, 0x94, 0xa1, b'a', 0xa1, b't', 0xa0, 0x90, 0x94, 0xa1, b'b', 0xa1,
                b't', 0xa0, 0x92, 1, 0xa1, b'S',
            ],
            ACTION,
            9,
            "empty action array inside multi-row answer",
        ),
        (
            &[
                0x92, 0, 0x91, 0x94, 0xa1, b'a', 0xa1, b't', 0xa0, 0x92, 2, 0xa1, b'x',
            ],
            ACTION,
            9,
            "unknown action tag 2",
        ),
        (
            &[
                0x92, 0, 0x91, 0x94, 0xa1, b'a', 0xa1, b't', 0xa0, 0x92, 0, 0xa1, b'x',
            ],
            ACTION,
            9,
            "command action with 2 fields",
        ),
        (
            &[
                0x92, 0, 0x91, 0x94, 0xa1, b'a', 0xa1, b't', 0xa0, 0x93, 1, 0xa1, b'S', 0xc0,
            ],
            ACTION,
            9,
            "symbol action with 3 fields",
        ),
    ];
    for (bytes, expected, at, case) in cases {
        assert_eq!(
            SearchAnswer::decode(bytes),
            Err(DecodeError::Malformed { expected, at }),
            "{case}"
        );
    }
}

#[test]
fn search_answer_malformed_arguments_bin_shifts_error_offset() {
    let trailing_in_bin = [
        0x92, 0, 0x91, 0x94, 0xa1, b'a', 0xa1, b't', 0xa0, 0x93, 0, 0xa1, b'c', 0xc4, 2, 0x80, 0x00,
    ];
    assert_eq!(
        SearchAnswer::decode(&trailing_in_bin),
        Err(DecodeError::Malformed {
            expected: "a settings map: one map",
            at: 16,
        }),
        "trailing byte inside arguments bin"
    );
    let bad_map_in_bin = [
        0x92, 0, 0x91, 0x94, 0xa1, b'a', 0xa1, b't', 0xa0, 0x93, 0, 0xa1, b'c', 0xc4, 1, 0xc3,
    ];
    assert_eq!(
        SearchAnswer::decode(&bad_map_in_bin),
        Err(DecodeError::Malformed {
            expected: "settings: a map",
            at: 15,
        }),
        "non-map inside arguments bin"
    );
    let bad_value_in_bin = [
        0x92, 0, 0x91, 0x94, 0xa1, b'a', 0xa1, b't', 0xa0, 0x93, 0, 0xa1, b'c', 0xc4, 4, 0x81,
        0xa1, b'k', 0xc0,
    ];
    assert_eq!(
        SearchAnswer::decode(&bad_value_in_bin),
        Err(DecodeError::Malformed {
            expected: "a setting's value: a bool, an integer, an f64 or a str",
            at: 18,
        }),
        "malformed value at inner offset 3 shifts by payload_start"
    );
}

#[test]
fn ask_requests_round_trip() {
    let mut with_validity = prices_dataset(2, Licence::default());
    let mut cols = with_validity.columns().to_vec();
    cols[1].validity = Some(Validity::from_bytes(&[0b01], 2).unwrap());
    with_validity = Dataset::new(cols, Some("time")).unwrap();

    let requests = [
        AskRequest {
            question: "What is RSI?".into(),
            context: None,
            thread: 0,
        },
        AskRequest {
            question: "Compare with SMA".into(),
            context: Some(ChartContext {
                symbol: String::new(),
                timeframe: String::new(),
                visible: None,
                nodes: Vec::new(),
                rows: None,
            }),
            thread: u64::MAX,
        },
        AskRequest {
            question: "Single point visible".into(),
            context: Some(ChartContext {
                symbol: "ETH/USD".into(),
                timeframe: "15m".into(),
                visible: Some(TimeRange {
                    start: Timestamp(-500),
                    end: Timestamp(-500),
                }),
                nodes: vec![ContextNode {
                    node: 7,
                    plugin: "achart.sma".into(),
                    name: String::new(),
                    inputs: Some(Settings::new()),
                }],
                rows: Some(with_validity),
            }),
            thread: 42,
        },
        AskRequest {
            question: "Analyze the trend".into(),
            context: Some(chart_context()),
            thread: 3,
        },
    ];
    for request in requests {
        let bytes = request.encode().unwrap();
        assert_eq!(
            AskRequest::decode(&bytes),
            Ok(request.clone()),
            "{request:?}"
        );
    }
}

#[test]
fn ask_request_layout_is_fixed() {
    let question_only = AskRequest {
        question: "hi".into(),
        context: None,
        thread: 7,
    };
    assert_eq!(
        question_only.encode().unwrap(),
        [0x93, 0xa2, b'h', b'i', 0xc0, 7],
        "question only"
    );
    let with_chart = AskRequest {
        question: "q".into(),
        context: Some(ChartContext {
            symbol: "A".into(),
            timeframe: "1h".into(),
            visible: Some(TimeRange {
                start: Timestamp(1),
                end: Timestamp(2),
            }),
            nodes: vec![
                ContextNode {
                    node: 3,
                    plugin: "p".into(),
                    name: "N".into(),
                    inputs: Some(Settings::new().with("k", 4_i64)),
                },
                ContextNode {
                    node: 5,
                    plugin: "w".into(),
                    name: "W".into(),
                    inputs: None,
                },
            ],
            rows: None,
        }),
        thread: 9,
    };
    assert_eq!(
        with_chart.encode().unwrap(),
        [
            0x93, 0xa1, b'q', // [question, context, thread]
            0x95, 0xa1, b'A', 0xa2, b'1', b'h', // symbol, timeframe
            0x92, 1, 2,    // visible [start, end]
            0x92, // 2 nodes
            0x94, 3, 0xa1, b'p', 0xa1, b'N', 0x81, 0xa1, b'k', 4, // contained node
            0x94, 5, 0xa1, b'w', 0xa1, b'W', 0xc0, // non-contained node (nil inputs)
            0xc0, // no rows
            9,    // thread
        ],
        "ask request with chart context"
    );
}

fn ask_with_context(edit: impl FnOnce(&mut ChartContext)) -> AskRequest {
    let mut context = ChartContext {
        symbol: "BTC".into(),
        timeframe: "1h".into(),
        visible: None,
        nodes: Vec::new(),
        rows: None,
    };
    edit(&mut context);
    AskRequest {
        question: "hi".into(),
        context: Some(context),
        thread: 1,
    }
}

fn broken_ask_context_fields() -> Vec<(AskRequest, PaletteError, &'static str)> {
    let node = |id, plugin: &str| ContextNode {
        node: id,
        plugin: plugin.into(),
        name: "N".into(),
        inputs: None,
    };
    vec![
        (
            AskRequest {
                question: String::new(),
                ..ask_with_context(|_| {})
            },
            PaletteError::QuestionOutOfRange,
            "empty question",
        ),
        (
            AskRequest {
                question: "q".repeat(MAX_QUESTION_BYTES + 1),
                ..ask_with_context(|_| {})
            },
            PaletteError::QuestionOutOfRange,
            "long question",
        ),
        (
            ask_with_context(|ctx| ctx.symbol = "S".repeat(MAX_SYMBOL_BYTES + 1)),
            PaletteError::ContextSymbolTooLong,
            "long context symbol",
        ),
        (
            ask_with_context(|ctx| ctx.timeframe = "t".repeat(MAX_TIMEFRAME_BYTES + 1)),
            PaletteError::ContextTimeframeTooLong,
            "long context timeframe",
        ),
        (
            ask_with_context(|ctx| {
                ctx.visible = Some(TimeRange {
                    start: Timestamp(10),
                    end: Timestamp(9),
                });
            }),
            PaletteError::InvertedTimeRange,
            "inverted time range",
        ),
        (
            ask_with_context(|ctx| ctx.nodes = vec![node(4, "achart.sma"), node(4, "achart.ema")]),
            PaletteError::RepeatedNode,
            "repeated node id",
        ),
        (
            ask_with_context(|ctx| ctx.nodes = vec![node(1, "Bad Plugin")]),
            PaletteError::InvalidPluginId,
            "invalid node plugin id",
        ),
    ]
}

fn broken_ask_context_rows() -> Vec<(AskRequest, PaletteError, &'static str)> {
    let with_licence = |export, redistribute| {
        ask_with_context(|ctx| {
            ctx.rows = Some(prices_dataset(
                1,
                Licence {
                    export,
                    redistribute,
                },
            ));
        })
    };
    vec![
        (
            ask_with_context(|ctx| {
                ctx.rows = Some(prices_dataset(MAX_CONTEXT_ROWS + 1, Licence::default()));
            }),
            PaletteError::TooManyContextRows,
            "too many context rows",
        ),
        (
            with_licence(LicenceRule::Forbidden, LicenceRule::Allowed),
            PaletteError::ForbiddenLicence,
            "export forbidden",
        ),
        (
            with_licence(LicenceRule::Allowed, LicenceRule::Forbidden),
            PaletteError::ForbiddenLicence,
            "redistribute forbidden",
        ),
        (
            with_licence(LicenceRule::Forbidden, LicenceRule::Forbidden),
            PaletteError::ForbiddenLicence,
            "both licence rules forbidden",
        ),
    ]
}

#[test]
fn ask_requests_that_break_a_rule_are_refused_both_ways() {
    for (request, error, case) in broken_ask_context_fields()
        .into_iter()
        .chain(broken_ask_context_rows())
    {
        assert_eq!(request.encode(), Err(error), "{case}: encoding");
        let bytes = unchecked_ask_request(&request);
        assert!(
            matches!(
                AskRequest::decode(&bytes),
                Err(DecodeError::Malformed { expected, .. }) if expected == error.rule()
            ),
            "{case}: decoding {:?}",
            AskRequest::decode(&bytes)
        );
    }
}

#[test]
fn ask_request_at_field_limits_round_trips() {
    let at_limits = AskRequest {
        question: "q".repeat(MAX_QUESTION_BYTES),
        context: Some(ChartContext {
            symbol: "S".repeat(MAX_SYMBOL_BYTES),
            timeframe: "t".repeat(MAX_TIMEFRAME_BYTES),
            visible: Some(TimeRange {
                start: Timestamp(0),
                end: Timestamp(1_000),
            }),
            nodes: Vec::new(),
            rows: Some(prices_dataset(MAX_CONTEXT_ROWS, Licence::default())),
        }),
        thread: 1,
    };
    let bytes = at_limits.encode().unwrap();
    assert_eq!(
        AskRequest::decode(&bytes),
        Ok(at_limits),
        "1000 rows and max question/symbol/timeframe round-trip"
    );
}

#[test]
fn ask_request_at_56_kib_fits_and_one_byte_over_is_refused() {
    let make_sized = |name_len: usize| {
        ask_with_context(|ctx| {
            ctx.nodes = vec![ContextNode {
                node: 1,
                plugin: "achart.sma".into(),
                name: "x".repeat(name_len),
                inputs: None,
            }];
        })
    };
    let probe = unchecked_ask_request(&make_sized(50_000));
    let exact_len = MAX_ASK_REQUEST_BYTES - (probe.len() - 50_000);
    let exact = make_sized(exact_len);
    let exact_bytes = exact.encode().unwrap();
    assert_eq!(
        exact_bytes.len(),
        MAX_ASK_REQUEST_BYTES,
        "exact 56 KiB request"
    );
    assert_eq!(
        AskRequest::decode(&exact_bytes),
        Ok(exact),
        "exact 56 KiB decodes"
    );
    let call = HostRequest::CallService {
        service: ASK_SERVICE,
        request: &exact_bytes,
    }
    .encode()
    .unwrap();
    assert!(
        call.len() <= usize::try_from(MAX_HOST_CALL_BYTES).unwrap(),
        "CallService of {} bytes fits in MAX_HOST_CALL_BYTES",
        call.len()
    );

    let over = make_sized(exact_len + 1);
    assert_eq!(
        over.encode(),
        Err(PaletteError::RequestTooLarge),
        "56 KiB + 1 encode"
    );
    let over_bytes = unchecked_ask_request(&over);
    assert_eq!(
        over_bytes.len(),
        MAX_ASK_REQUEST_BYTES + 1,
        "56 KiB + 1 length"
    );
    assert_eq!(
        AskRequest::decode(&over_bytes),
        Err(DecodeError::Malformed {
            expected: PaletteError::RequestTooLarge.rule(),
            at: 0,
        }),
        "56 KiB + 1 decode at byte 0"
    );
}

fn sample_plan_steps() -> Vec<PlanStep> {
    vec![
        PlanStep::Command {
            command: "toggle_crosshair".into(),
            arguments: None,
        },
        PlanStep::Command {
            command: "set_timeframe".into(),
            arguments: Some(Settings::new().with("tf", "4h")),
        },
        PlanStep::Add {
            plugin: "achart.rsi".into(),
            inputs: Settings::new().with("period", 14_i64),
            place: PanePlace::New,
        },
        PlanStep::Add {
            plugin: "achart.sma".into(),
            inputs: Settings::new(),
            place: PanePlace::Price,
        },
        PlanStep::Set {
            node: 1,
            field: "enabled".into(),
            value: Setting::Bool(true),
        },
        PlanStep::Set {
            node: 2,
            field: "period".into(),
            value: Setting::Int(21),
        },
        PlanStep::Set {
            node: 3,
            field: "multiplier".into(),
            value: Setting::F64(2.5),
        },
        PlanStep::Set {
            node: 4,
            field: "source".into(),
            value: Setting::Str("close".into()),
        },
        PlanStep::PluginCommand {
            plugin: "achart.rsi".into(),
            command: "labels".into(),
            arguments: None,
        },
        PlanStep::PluginCommand {
            plugin: "achart.rsi".into(),
            command: "bands".into(),
            arguments: Some(Settings::new().with("width", 2_i64)),
        },
    ]
}

#[test]
fn ask_answers_and_every_plan_step_round_trip() {
    let answers = [
        AskAnswer::Answer {
            text: String::new(),
            plan: None,
        },
        AskAnswer::Answer {
            text: "Plain explanation.".into(),
            plan: Some(Vec::new()),
        },
        AskAnswer::Answer {
            text: "Proposed changes.".into(),
            plan: Some(sample_plan_steps()),
        },
        AskAnswer::Problem {
            problem: Problem::Denied,
            message: "grant net".into(),
        },
        AskAnswer::Problem {
            problem: Problem::Unavailable,
            message: "timed out".into(),
        },
        AskAnswer::Problem {
            problem: Problem::Failed,
            message: String::new(),
        },
    ];
    for answer in answers {
        let bytes = answer.encode().unwrap();
        assert_eq!(AskAnswer::decode(&bytes), Ok(answer.clone()), "{answer:?}");
    }
}

#[test]
fn ask_answer_and_plan_layout_is_fixed() {
    assert_eq!(
        AskAnswer::Answer {
            text: "ok".into(),
            plan: None,
        }
        .encode()
        .unwrap(),
        [0x93, 0, 0xa2, b'o', b'k', 0xc0],
        "answer without plan"
    );
    let with_plan = AskAnswer::Answer {
        text: "p".into(),
        plan: Some(vec![
            PlanStep::Command {
                command: "c".into(),
                arguments: None,
            },
            PlanStep::Add {
                plugin: "p".into(),
                inputs: Settings::new(),
                place: PanePlace::Price,
            },
            PlanStep::Add {
                plugin: "q".into(),
                inputs: Settings::new(),
                place: PanePlace::New,
            },
            PlanStep::Set {
                node: 9,
                field: "f".into(),
                value: Setting::Int(5),
            },
            PlanStep::PluginCommand {
                plugin: "p".into(),
                command: "c".into(),
                arguments: None,
            },
        ]),
    };
    assert_eq!(
        with_plan.encode().unwrap(),
        [
            0x93, 0, 0xa1, b'p', 0x95, // [0, "p", [5 steps]]
            0x93, 0, 0xa1, b'c', 0xc0, // Command
            0x94, 1, 0xa1, b'p', 0xc4, 1, 0x80, 0, // Add on price pane
            0x94, 1, 0xa1, b'q', 0xc4, 1, 0x80, 1, // Add on new pane
            0x94, 2, 9, 0xa1, b'f', 0xc4, 1, 5, // Set node 9 field "f" to 5
            0x94, 3, 0xa1, b'p', 0xa1, b'c', 0xc0, // Plugin "p"'s command "c"
        ],
        "plan steps layout"
    );
}

#[test]
fn ask_problem_layout_is_fixed() {
    for (problem, code) in [
        (Problem::Denied, 0),
        (Problem::Unavailable, 1),
        (Problem::Failed, 2),
    ] {
        let answer = AskAnswer::Problem {
            problem,
            message: "no".into(),
        };
        assert_eq!(
            answer.encode().unwrap(),
            [0x93, 1, code, 0xa2, b'n', b'o'],
            "ask problem {problem:?}"
        );
    }
}

fn broken_ask_answer_caps() -> Vec<(String, Option<Vec<PlanStep>>, PaletteError, &'static str)> {
    let too_many_steps: Vec<PlanStep> = (0..=MAX_PLAN_STEPS)
        .map(|_| PlanStep::Command {
            command: "cmd".into(),
            arguments: None,
        })
        .collect();
    vec![
        (
            "a".repeat(MAX_ANSWER_BYTES + 1),
            None,
            PaletteError::AnswerTooLong,
            "answer past 8 KiB",
        ),
        (
            String::new(),
            Some(too_many_steps),
            PaletteError::TooManyPlanSteps,
            "17 plan steps",
        ),
    ]
}

fn broken_plan_steps() -> Vec<(PlanStep, PaletteError, &'static str)> {
    let over_1k = settings_of_encoded_len(MAX_ARGUMENTS_BYTES + 1, 64);
    // str8 header is 2 bytes, so a 63-byte string encodes to 65 bytes (> 64).
    let over_set = Setting::Str("s".repeat(MAX_SET_VALUE_BYTES - 1));
    vec![
        (
            PlanStep::Command {
                command: "Bad".into(),
                arguments: None,
            },
            PaletteError::InvalidCommandId,
            "invalid command id",
        ),
        (
            PlanStep::Command {
                command: "cmd".into(),
                arguments: Some(over_1k.clone()),
            },
            PaletteError::ArgumentsTooLarge,
            "command args past 1 KiB",
        ),
        (
            PlanStep::Add {
                plugin: "Bad".into(),
                inputs: Settings::new(),
                place: PanePlace::Price,
            },
            PaletteError::InvalidPluginId,
            "invalid add plugin id",
        ),
        (
            PlanStep::Add {
                plugin: "achart.rsi".into(),
                inputs: over_1k,
                place: PanePlace::New,
            },
            PaletteError::InputsTooLarge,
            "add inputs past 1 KiB",
        ),
        (
            PlanStep::Set {
                node: 1,
                field: "BadField".into(),
                value: Setting::Bool(false),
            },
            PaletteError::InvalidFieldName,
            "invalid set field name",
        ),
        (
            PlanStep::Set {
                node: 1,
                field: "label".into(),
                value: over_set,
            },
            PaletteError::ValueTooLarge,
            "set value past 64 bytes",
        ),
    ]
}

fn broken_plugin_command_steps() -> Vec<(PlanStep, PaletteError, &'static str)> {
    vec![
        (
            PlanStep::PluginCommand {
                plugin: "Bad".into(),
                command: "labels".into(),
                arguments: None,
            },
            PaletteError::InvalidPluginId,
            "invalid plugin command's plugin id",
        ),
        (
            PlanStep::PluginCommand {
                plugin: "achart.rsi".into(),
                command: "Bad".into(),
                arguments: None,
            },
            PaletteError::InvalidCommandId,
            "invalid plugin command's id",
        ),
        (
            PlanStep::PluginCommand {
                plugin: "achart.rsi".into(),
                command: "labels".into(),
                arguments: Some(settings_of_encoded_len(MAX_ARGUMENTS_BYTES + 1, 64)),
            },
            PaletteError::ArgumentsTooLarge,
            "plugin command args past 1 KiB",
        ),
    ]
}

#[test]
fn ask_answers_that_break_a_rule_are_refused_both_ways() {
    let step_cases = broken_plan_steps()
        .into_iter()
        .chain(broken_plugin_command_steps())
        .map(|(step, error, case)| (String::new(), Some(vec![step]), error, case));
    for (text, plan, error, case) in broken_ask_answer_caps().into_iter().chain(step_cases) {
        let answer = AskAnswer::Answer {
            text: text.clone(),
            plan: plan.clone(),
        };
        assert_eq!(answer.encode(), Err(error), "{case}: encoding");
        let bytes = unchecked_ask_answer(&text, plan.as_deref());
        assert!(
            matches!(
                AskAnswer::decode(&bytes),
                Err(DecodeError::Malformed { expected, .. }) if expected == error.rule()
            ),
            "{case}: decoding {:?}",
            AskAnswer::decode(&bytes)
        );
    }
}

#[test]
fn ask_answer_at_every_limit_fits_in_a_host_call() {
    let max_inputs = settings_of_encoded_len(MAX_ARGUMENTS_BYTES, 64);
    // A 62-byte str has a 2-byte str8 header -> exactly 64 bytes encoded.
    let exact_set = Setting::Str("s".repeat(MAX_SET_VALUE_BYTES - 2));
    // A plan command's arguments allow strings > 64 bytes as long as the whole map fits in 1 KiB.
    let long_str_plan_args = Settings::new().with("note", "n".repeat(80));
    let mut steps = vec![
        PlanStep::Command {
            command: "c".repeat(64),
            arguments: Some(long_str_plan_args),
        },
        PlanStep::Set {
            node: u64::MAX,
            field: "f".repeat(64),
            value: exact_set,
        },
    ];
    while steps.len() < MAX_PLAN_STEPS {
        steps.push(PlanStep::Add {
            plugin: "p".repeat(64),
            inputs: max_inputs.clone(),
            place: PanePlace::New,
        });
    }
    let answer = AskAnswer::Answer {
        text: "a".repeat(MAX_ANSWER_BYTES),
        plan: Some(steps),
    };
    let bytes = answer.encode().unwrap();
    assert_eq!(
        AskAnswer::decode(&bytes),
        Ok(answer),
        "ask answer at every limit round-trips"
    );
    let respond = HostRequest::Respond {
        request: u64::MAX,
        response: &bytes,
    };
    let call = respond.encode().unwrap();
    assert!(
        call.len() <= usize::try_from(MAX_HOST_CALL_BYTES).unwrap(),
        "respond call of {} bytes exceeds MAX_HOST_CALL_BYTES",
        call.len()
    );
}

#[test]
fn problem_message_limits_apply_to_both_contracts() {
    let longest_search = SearchAnswer::Problem {
        problem: Problem::Failed,
        message: "m".repeat(MAX_MESSAGE_BYTES),
    };
    assert_eq!(
        SearchAnswer::decode(&longest_search.encode().unwrap()),
        Ok(longest_search),
        "search problem at limit"
    );
    let longest_ask = AskAnswer::Problem {
        problem: Problem::Failed,
        message: "m".repeat(MAX_MESSAGE_BYTES),
    };
    assert_eq!(
        AskAnswer::decode(&longest_ask.encode().unwrap()),
        Ok(longest_ask),
        "ask problem at limit"
    );

    let too_long_msg = "m".repeat(MAX_MESSAGE_BYTES + 1);
    assert_eq!(
        SearchAnswer::Problem {
            problem: Problem::Failed,
            message: too_long_msg.clone(),
        }
        .encode(),
        Err(PaletteError::MessageTooLong),
        "search problem past limit encode"
    );
    assert_eq!(
        AskAnswer::Problem {
            problem: Problem::Failed,
            message: too_long_msg.clone(),
        }
        .encode(),
        Err(PaletteError::MessageTooLong),
        "ask problem past limit encode"
    );
    let mut writer = Writer::new();
    writer.array(3);
    writer.uint(1);
    writer.uint(2);
    writer.str(&too_long_msg);
    let bytes = writer.finish().unwrap();
    let expected = DecodeError::Malformed {
        expected: PaletteError::MessageTooLong.rule(),
        at: 3,
    };
    assert_eq!(
        SearchAnswer::decode(&bytes),
        Err(expected.clone()),
        "search problem past limit decode"
    );
    assert_eq!(
        AskAnswer::decode(&bytes),
        Err(expected),
        "ask problem past limit decode"
    );
}

#[test]
fn ask_answer_unknown_tags_are_refused() {
    let cases: [(&[u8], &str, usize, &str); 4] = [
        (
            &[0x92, 0, 0xa0],
            "a palette ask answer: an array of 3",
            0,
            "2 fields",
        ),
        (
            &[0x93, 2, 0xa0, 0xc0],
            "an ask answer's tag: 0 or 1",
            1,
            "tag 2",
        ),
        (&[0x93, 1, 3, 0xa0], "a problem: 0 to 2", 2, "problem 3"),
        (
            &[0x93, 0, 0xa0, 0x91, 0x94, 1, 0xa1, b'p', 0xc4, 1, 0x80, 2],
            "a pane place: 0 price pane or 1 new pane",
            11,
            "pane place 2",
        ),
    ];
    for (bytes, expected, at, case) in cases {
        assert_eq!(
            AskAnswer::decode(bytes),
            Err(DecodeError::Malformed { expected, at }),
            "{case}"
        );
    }
}

#[test]
fn ask_answer_malformed_plan_steps_are_refused() {
    const STEP: &str = "a plan step: [0, command, arguments], \
                        [1, plugin, inputs, place], [2, node, field, value] or \
                        [3, plugin, command, arguments]";
    let cases: [(&[u8], &str); 6] = [
        (
            &[0x93, 0, 0xa0, 0x92, 0x90, 0x93, 0, 0xa1, b'c', 0xc0],
            "empty step [] in 2-step plan",
        ),
        (&[0x93, 0, 0xa0, 0x91, 0x91, 4], "unknown step tag 4"),
        (
            &[0x93, 0, 0xa0, 0x91, 0x92, 0, 0xa1, b'c'],
            "command step with 2 fields",
        ),
        (
            &[0x93, 0, 0xa0, 0x91, 0x93, 1, 0xa1, b'p', 0xc4, 1, 0x80],
            "add step with 3 fields",
        ),
        (
            &[0x93, 0, 0xa0, 0x91, 0x93, 2, 1, 0xa1, b'f'],
            "set step with 3 fields",
        ),
        (
            &[0x93, 0, 0xa0, 0x91, 0x93, 3, 0xa1, b'p', 0xa1, b'c'],
            "plugin command step with 3 fields",
        ),
    ];
    for (bytes, case) in cases {
        assert_eq!(
            AskAnswer::decode(bytes),
            Err(DecodeError::Malformed {
                expected: STEP,
                at: 4
            }),
            "{case}"
        );
    }
}

#[test]
fn ask_answer_malformed_set_value_bin_shifts_error_offset() {
    let cases: [(&[u8], &str, usize, &str); 3] = [
        (
            &[0x93, 0, 0xa0, 0x91, 0x94, 2, 1, 0xa1, b'f', 0xc4, 0],
            "a setting's value: a bool, an integer, an f64 or a str",
            11,
            "set step with empty value bin",
        ),
        (
            &[0x93, 0, 0xa0, 0x91, 0x94, 2, 1, 0xa1, b'f', 0xc4, 1, 0xc0],
            "a setting's value: a bool, an integer, an f64 or a str",
            11,
            "set step with nil inside value bin",
        ),
        (
            &[
                0x93, 0, 0xa0, 0x91, 0x94, 2, 1, 0xa1, b'f', 0xc4, 2, 0xc3, 0x00,
            ],
            "a set step's value: one setting",
            12,
            "set step with trailing byte inside value bin",
        ),
    ];
    for (bytes, expected, at, case) in cases {
        assert_eq!(
            AskAnswer::decode(bytes),
            Err(DecodeError::Malformed { expected, at }),
            "{case}"
        );
    }
}

fn check_truncation_and_trailing<T: core::fmt::Debug + PartialEq>(
    bytes: &[u8],
    decode: fn(&[u8]) -> Result<T, DecodeError>,
    name: &str,
) {
    for len in 0..bytes.len() {
        assert!(
            decode(bytes.get(..len).unwrap()).is_err(),
            "truncated {name} at {len} bytes"
        );
    }
    let mut with_trailing = bytes.to_vec();
    let at = with_trailing.len();
    with_trailing.push(0);
    assert_eq!(
        decode(&with_trailing),
        Err(DecodeError::TrailingBytes { at }),
        "{name} trailing byte"
    );
}

#[test]
fn truncated_and_trailing_bytes_are_refused_for_every_message() {
    let search_req = search_request("btc", Some(Scope::Symbols), 5)
        .encode()
        .unwrap();
    let search_rows = SearchAnswer::Rows(vec![
        command_row("a", Some(Settings::new().with("x", 1_i64))),
        symbol_row("b", "BTC"),
    ])
    .encode()
    .unwrap();
    let search_prob = SearchAnswer::Problem {
        problem: Problem::Denied,
        message: "no".into(),
    }
    .encode()
    .unwrap();
    let ask_req = AskRequest {
        question: "why?".into(),
        context: Some(chart_context()),
        thread: 1,
    }
    .encode()
    .unwrap();
    let ask_ans = AskAnswer::Answer {
        text: "because".into(),
        plan: Some(sample_plan_steps()),
    }
    .encode()
    .unwrap();
    let ask_prob = AskAnswer::Problem {
        problem: Problem::Unavailable,
        message: "offline".into(),
    }
    .encode()
    .unwrap();

    check_truncation_and_trailing(&search_req, SearchRequest::decode, "search request");
    check_truncation_and_trailing(&search_rows, SearchAnswer::decode, "search rows");
    check_truncation_and_trailing(&search_prob, SearchAnswer::decode, "search problem");
    check_truncation_and_trailing(&ask_req, AskRequest::decode, "ask request");
    check_truncation_and_trailing(&ask_ans, AskAnswer::decode, "ask answer");
    check_truncation_and_trailing(&ask_prob, AskAnswer::decode, "ask problem");
}

#[test]
fn non_canonical_nans_canonicalize_across_round_trip() {
    let weird_nan = f64::from_bits(0x7ff8_0000_0000_0042);
    assert!(weird_nan.is_nan(), "test input is NaN");

    let search = SearchAnswer::Rows(vec![command_row(
        "nan",
        Some(Settings::new().with("x", weird_nan)),
    )]);
    let encoded = search.encode().unwrap();
    let decoded = SearchAnswer::decode(&encoded).unwrap();
    assert_eq!(
        decoded.encode().unwrap(),
        encoded,
        "search answer NaN canonicalization is stable"
    );

    let ask = AskAnswer::Answer {
        text: "nan".into(),
        plan: Some(vec![
            PlanStep::Add {
                plugin: "achart.sma".into(),
                inputs: Settings::new().with("x", weird_nan),
                place: PanePlace::Price,
            },
            PlanStep::Set {
                node: 1,
                field: "x".into(),
                value: Setting::F64(weird_nan),
            },
        ]),
    };
    let encoded = ask.encode().unwrap();
    let decoded = AskAnswer::decode(&encoded).unwrap();
    assert_eq!(
        decoded.encode().unwrap(),
        encoded,
        "ask answer NaN canonicalization is stable"
    );
}

#[test]
fn search_errors_explain_themselves() {
    let cases = [
        (PaletteError::QueryTooLong, "a query of at most 256 bytes"),
        (PaletteError::LimitOutOfRange, "a limit of 1 to 20 rows"),
        (PaletteError::TooManyRows, "at most 20 rows"),
        (
            PaletteError::RepeatedRowId,
            "a row whose id no other row of the answer has",
        ),
        (
            PaletteError::RowIdOutOfRange,
            "a row's id of 1 to 128 bytes",
        ),
        (
            PaletteError::TitleOutOfRange,
            "a row's title of 1 to 96 bytes",
        ),
        (
            PaletteError::HintTooLong,
            "a row's hint of at most 128 bytes",
        ),
        (
            PaletteError::InvalidCommandId,
            "a command's id: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
        ),
        (PaletteError::SymbolOutOfRange, "a symbol of 1 to 64 bytes"),
        (
            PaletteError::ArgumentsTooLarge,
            "encoded arguments of at most 1024 bytes",
        ),
        (
            PaletteError::ArgumentStringTooLong,
            "each string in arguments to be at most 64 bytes",
        ),
        (
            PaletteError::MessageTooLong,
            "a problem's message of at most 1024 bytes",
        ),
        (
            PaletteError::PastTheLimit,
            "at most the request's limit of rows",
        ),
        (PaletteError::TooLarge, "lengths that fit in u32"),
    ];
    for (error, rule) in cases {
        assert_eq!(
            error.to_string(),
            format!("the palette contract expects {rule}"),
            "{error:?}"
        );
    }
}

#[test]
fn ask_request_errors_explain_themselves() {
    let cases = [
        (
            PaletteError::QuestionOutOfRange,
            "a question of 1 to 2048 bytes",
        ),
        (
            PaletteError::ContextSymbolTooLong,
            "a chart context's symbol of at most 64 bytes",
        ),
        (
            PaletteError::ContextTimeframeTooLong,
            "a chart context's timeframe of at most 16 bytes",
        ),
        (
            PaletteError::InvertedTimeRange,
            "a visible time range with start <= end",
        ),
        (
            PaletteError::RepeatedNode,
            "a node whose id no other node of the context has",
        ),
        (
            PaletteError::InvalidPluginId,
            "a plugin's id: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
        ),
        (
            PaletteError::TooManyContextRows,
            "a chart context of at most 1000 rows",
        ),
        (
            PaletteError::ForbiddenLicence,
            "rows whose licence allows export and redistribution",
        ),
        (
            PaletteError::RequestTooLarge,
            "an ask request of at most 57344 bytes",
        ),
    ];
    for (error, rule) in cases {
        assert_eq!(
            error.to_string(),
            format!("the palette contract expects {rule}"),
            "{error:?}"
        );
    }
}

#[test]
fn ask_answer_errors_explain_themselves() {
    let cases = [
        (
            PaletteError::AnswerTooLong,
            "an answer of at most 8192 bytes",
        ),
        (PaletteError::TooManyPlanSteps, "a plan of at most 16 steps"),
        (
            PaletteError::InputsTooLarge,
            "encoded inputs of at most 1024 bytes",
        ),
        (
            PaletteError::InvalidFieldName,
            "a field's name: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
        ),
        (
            PaletteError::ValueTooLarge,
            "a set step's value of at most 64 bytes",
        ),
    ];
    for (error, rule) in cases {
        assert_eq!(
            error.to_string(),
            format!("the palette contract expects {rule}"),
            "{error:?}"
        );
    }
}

#[test]
fn each_rule_names_its_limit() {
    let limit_rules = [
        (PaletteError::QueryTooLong, MAX_QUERY_BYTES.to_string()),
        (PaletteError::LimitOutOfRange, MAX_SEARCH_ROWS.to_string()),
        (PaletteError::TooManyRows, MAX_SEARCH_ROWS.to_string()),
        (PaletteError::RowIdOutOfRange, MAX_ROW_ID_BYTES.to_string()),
        (PaletteError::TitleOutOfRange, MAX_TITLE_BYTES.to_string()),
        (PaletteError::HintTooLong, MAX_HINT_BYTES.to_string()),
        (PaletteError::SymbolOutOfRange, MAX_SYMBOL_BYTES.to_string()),
        (
            PaletteError::ArgumentsTooLarge,
            MAX_ARGUMENTS_BYTES.to_string(),
        ),
        (
            PaletteError::ArgumentStringTooLong,
            MAX_ARGUMENT_STR_BYTES.to_string(),
        ),
        (PaletteError::MessageTooLong, MAX_MESSAGE_BYTES.to_string()),
        (
            PaletteError::QuestionOutOfRange,
            MAX_QUESTION_BYTES.to_string(),
        ),
        (
            PaletteError::ContextSymbolTooLong,
            MAX_SYMBOL_BYTES.to_string(),
        ),
        (
            PaletteError::ContextTimeframeTooLong,
            MAX_TIMEFRAME_BYTES.to_string(),
        ),
        (
            PaletteError::TooManyContextRows,
            MAX_CONTEXT_ROWS.to_string(),
        ),
        (
            PaletteError::RequestTooLarge,
            MAX_ASK_REQUEST_BYTES.to_string(),
        ),
        (PaletteError::AnswerTooLong, MAX_ANSWER_BYTES.to_string()),
        (PaletteError::TooManyPlanSteps, MAX_PLAN_STEPS.to_string()),
        (
            PaletteError::InputsTooLarge,
            MAX_ARGUMENTS_BYTES.to_string(),
        ),
        (PaletteError::ValueTooLarge, MAX_SET_VALUE_BYTES.to_string()),
    ];
    for (error, limit) in limit_rules {
        assert!(error.rule().contains(&limit), "{error:?}: {}", error.rule());
    }
}
