use super::{
    CatalogAnswer, CatalogError, CatalogRequest, Declaration, Entry, EntryKind, MAX_CURSOR_BYTES,
    MAX_ENTRY_BYTES, MAX_ID_BYTES, MAX_MESSAGE_BYTES, MAX_PAGE_ENTRIES, MAX_QUERY_BYTES,
    MAX_TIMEFRAMES, Page, Problem, TimeUnit, Timeframe, VERSION, check_declaration, compatible,
    write_cursor,
};
use crate::settings::Settings;
use crate::write::Writer;
use crate::{DecodeError, HostRequest, MAX_HOST_CALL_BYTES};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

fn symbol(id: &str) -> Entry {
    Entry {
        id: id.into(),
        title: "BTC/USDT".into(),
        detail: "Spot".into(),
        kind: EntryKind::Symbol("BTCUSDT".into()),
        settings: Settings::new().with("symbol", "BTCUSDT"),
        timeframes: vec![
            timeframe(1, TimeUnit::Minutes),
            timeframe(4, TimeUnit::Hours),
        ],
    }
}

fn file(id: &str) -> Entry {
    Entry {
        id: id.into(),
        title: id.into(),
        detail: String::new(),
        kind: EntryKind::File,
        settings: Settings::new(),
        timeframes: Vec::new(),
    }
}

fn timeframe(count: u32, unit: TimeUnit) -> Timeframe {
    Timeframe {
        count,
        unit,
        settings: Settings::new().with("interval", format!("{count}{unit:?}")),
    }
}

fn page(entries: Vec<Entry>) -> CatalogAnswer {
    CatalogAnswer::Page(Page {
        entries,
        next: None,
    })
}

fn request(query: &str, after: Option<Vec<u8>>, limit: u32) -> CatalogRequest {
    CatalogRequest {
        query: query.into(),
        after,
        limit,
    }
}

/// A page's bytes as the encoder would write them, without its checks, so a test can give
/// the decoder a page that breaks a rule.
fn unchecked_page(entries: &[Entry], next: Option<&[u8]>) -> Vec<u8> {
    let mut writer = Writer::new();
    writer.array(3);
    writer.uint(0);
    writer.array(entries.len());
    for entry in entries {
        entry.write(&mut writer);
    }
    write_cursor(&mut writer, next);
    writer.finish().unwrap()
}

/// `entry` with its detail padded so it encodes to exactly `len` bytes.
fn entry_of_len(mut entry: Entry, len: usize) -> Entry {
    for detail_len in 0..len {
        entry.detail = "x".repeat(detail_len);
        let mut writer = Writer::new();
        entry.write(&mut writer);
        if writer.finish().unwrap().len() == len {
            return entry;
        }
    }
    panic!("no detail makes the entry {len} bytes");
}

#[test]
fn requests_round_trip() {
    let requests = [
        request("", None, 1),
        request("btc", Some(vec![0, 1, 2]), MAX_PAGE_ENTRIES),
    ];
    for request in requests {
        let bytes = request.encode().unwrap();
        assert_eq!(
            CatalogRequest::decode(&bytes),
            Ok(request.clone()),
            "{request:?}"
        );
    }
}

#[test]
fn answers_round_trip() {
    let metric = Entry {
        title: "CPU load".into(),
        kind: EntryKind::Metric,
        ..file("cpu")
    };
    let units = TimeUnit::ALL.map(|unit| timeframe(1, unit)).to_vec();
    let answers = [
        page(Vec::new()),
        CatalogAnswer::Page(Page {
            entries: vec![
                symbol("binance:BTCUSDT"),
                file("bars.csv"),
                metric,
                Entry {
                    timeframes: units,
                    ..symbol("every unit")
                },
            ],
            next: Some(b"offset=4".to_vec()),
        }),
        CatalogAnswer::Problem {
            problem: Problem::Denied,
            message: "needs api.example.com".into(),
        },
        CatalogAnswer::Problem {
            problem: Problem::Unavailable,
            message: "rate limited".into(),
        },
        CatalogAnswer::Problem {
            problem: Problem::Failed,
            message: String::new(),
        },
    ];
    for answer in answers {
        let bytes = answer.encode().unwrap();
        assert_eq!(
            CatalogAnswer::decode(&bytes),
            Ok(answer.clone()),
            "{answer:?}"
        );
    }
}

#[test]
fn the_layout_is_fixed() {
    assert_eq!(
        request("a", Some(vec![7]), 20).encode().unwrap(),
        [0x93, 0xa1, b'a', 0xc4, 1, 7, 20],
        "a request"
    );
    let entry = Entry {
        id: "i".into(),
        title: "t".into(),
        detail: String::new(),
        kind: EntryKind::Symbol("s".into()),
        settings: Settings::new(),
        timeframes: vec![Timeframe {
            count: 5,
            unit: TimeUnit::Minutes,
            settings: Settings::new().with("m", 5_i64),
        }],
    };
    assert_eq!(
        page(vec![entry]).encode().unwrap(),
        [
            0x93, 0, 0x91, // a page of one entry
            0x96, 0xa1, b'i', 0xa1, b't', 0xa0, // the id, title and detail
            0x92, 0, 0xa1, b's', // a symbol
            0x80, // no settings
            0x91, 0x93, 5, 2, 0x81, 0xa1, b'm', 5,    // 5 minutes, with its settings
            0xc0, // the last page
        ],
        "a page"
    );
}

#[test]
fn the_layout_of_kinds_problems_and_units_is_fixed() {
    let metric = Entry {
        kind: EntryKind::Metric,
        ..file("m")
    };
    assert_eq!(
        page(vec![file("f"), metric]).encode().unwrap(),
        [
            0x93, 0, 0x92, // a page of two entries
            0x96, 0xa1, b'f', 0xa1, b'f', 0xa0, 0x91, 1, 0x80, 0x90, // a file
            0x96, 0xa1, b'm', 0xa1, b'm', 0xa0, 0x91, 2, 0x80, 0x90, // a metric
            0xc0,
        ],
        "a file and a metric"
    );
    for (problem, code) in [
        (Problem::Denied, 0),
        (Problem::Unavailable, 1),
        (Problem::Failed, 2),
    ] {
        let answer = CatalogAnswer::Problem {
            problem,
            message: "no".into(),
        };
        assert_eq!(
            answer.encode().unwrap(),
            [0x93, 1, code, 0xa2, b'n', b'o'],
            "{problem:?}"
        );
    }
    let units: Vec<u8> = TimeUnit::ALL
        .into_iter()
        .map(|unit| u8::try_from(unit.code()).unwrap())
        .collect();
    assert_eq!(units, [0, 1, 2, 3, 4, 5, 6], "the units' codes");
}

#[test]
fn requests_that_break_a_rule_are_refused_both_ways() {
    let long_cursor = vec![0; MAX_CURSOR_BYTES + 1];
    let cases = [
        (
            request(&"q".repeat(MAX_QUERY_BYTES + 1), None, 1),
            CatalogError::QueryTooLong,
            "a long query",
        ),
        (
            request("", None, 0),
            CatalogError::LimitOutOfRange,
            "a limit of 0",
        ),
        (
            request("", None, MAX_PAGE_ENTRIES + 1),
            CatalogError::LimitOutOfRange,
            "a limit past the page",
        ),
        (
            request("", Some(long_cursor), 1),
            CatalogError::CursorTooLong,
            "a long cursor",
        ),
    ];
    for (request, error, case) in cases {
        assert_eq!(request.encode(), Err(error), "{case}: encoding");
        let mut writer = Writer::new();
        writer.array(3);
        writer.str(&request.query);
        write_cursor(&mut writer, request.after.as_deref());
        writer.uint(request.limit.into());
        let bytes = writer.finish().unwrap();
        assert!(
            matches!(
                CatalogRequest::decode(&bytes),
                Err(DecodeError::Malformed { expected, .. }) if expected == error.rule()
            ),
            "{case}: decoding"
        );
    }
    let at_the_limits = request(
        &"q".repeat(MAX_QUERY_BYTES),
        Some(vec![0; MAX_CURSOR_BYTES]),
        MAX_PAGE_ENTRIES,
    );
    let bytes = at_the_limits.encode().unwrap();
    assert_eq!(CatalogRequest::decode(&bytes), Ok(at_the_limits));
    let past_u32 = [0x93, 0xa0, 0xc0, 0xcf, 0, 0, 0, 1, 0, 0, 0, 1];
    assert!(
        matches!(
            CatalogRequest::decode(&past_u32),
            Err(DecodeError::Malformed { expected, at: 3 })
                if expected == CatalogError::LimitOutOfRange.rule()
        ),
        "a limit past u32"
    );
}

/// Pages that break a rule, each with the error and the case's name.
fn broken_pages() -> Vec<(Vec<Entry>, CatalogError, &'static str)> {
    let past_the_page = (0..=MAX_PAGE_ENTRIES)
        .map(|index| symbol(&index.to_string()))
        .collect();
    let timeframes = |timeframes: Vec<Timeframe>| {
        vec![Entry {
            timeframes,
            ..symbol("a")
        }]
    };
    let past_the_timeframes = (1..=MAX_TIMEFRAMES + 1)
        .map(|count| timeframe(u32::try_from(count).unwrap(), TimeUnit::Minutes))
        .collect();
    let hours = || timeframe(1, TimeUnit::Hours);
    let mut no_title = symbol("a");
    no_title.title.clear();
    let mut no_symbol = symbol("a");
    no_symbol.kind = EntryKind::Symbol(String::new());
    let long_id = symbol(&"i".repeat(MAX_ID_BYTES + 1));
    vec![
        (
            past_the_page,
            CatalogError::TooManyEntries,
            "too many entries",
        ),
        (
            vec![symbol("a"), symbol("b"), symbol("a")],
            CatalogError::RepeatedId,
            "a repeated id",
        ),
        (vec![symbol("")], CatalogError::IdOutOfRange, "an empty id"),
        (vec![long_id], CatalogError::IdOutOfRange, "a long id"),
        (vec![no_title], CatalogError::EmptyTitle, "an empty title"),
        (
            vec![no_symbol],
            CatalogError::EmptySymbol,
            "an empty symbol",
        ),
        (
            timeframes(past_the_timeframes),
            CatalogError::TooManyTimeframes,
            "too many timeframes",
        ),
        (
            timeframes(vec![hours(), timeframe(1, TimeUnit::Days), hours()]),
            CatalogError::RepeatedTimeframe,
            "a repeated timeframe",
        ),
        (
            timeframes(vec![timeframe(0, TimeUnit::Days)]),
            CatalogError::ZeroCount,
            "a count of 0",
        ),
        (
            vec![entry_of_len(symbol("a"), MAX_ENTRY_BYTES + 1)],
            CatalogError::EntryTooLarge,
            "a large entry",
        ),
    ]
}

#[test]
fn pages_that_break_a_rule_are_refused_both_ways() {
    for (entries, error, case) in broken_pages() {
        assert_eq!(
            page(entries.clone()).encode(),
            Err(error),
            "{case}: encoding"
        );
        assert!(
            matches!(
                CatalogAnswer::decode(&unchecked_page(&entries, None)),
                Err(DecodeError::Malformed { expected, .. }) if expected == error.rule()
            ),
            "{case}: decoding"
        );
    }
    let long_cursor = vec![0; MAX_CURSOR_BYTES + 1];
    let with_long_cursor = CatalogAnswer::Page(Page {
        entries: Vec::new(),
        next: Some(long_cursor.clone()),
    });
    assert_eq!(
        with_long_cursor.encode(),
        Err(CatalogError::CursorTooLong),
        "a long cursor: encoding"
    );
    assert!(
        matches!(
            CatalogAnswer::decode(&unchecked_page(&[], Some(&long_cursor))),
            Err(DecodeError::Malformed { expected, .. })
                if expected == CatalogError::CursorTooLong.rule()
        ),
        "a long cursor: decoding"
    );
}

#[test]
fn a_page_at_every_limit_fits_in_a_host_call() {
    let largest = |index: u32| {
        let timeframes = (1..=u32::try_from(MAX_TIMEFRAMES).unwrap())
            .map(|count| timeframe(count, TimeUnit::Seconds))
            .collect();
        let entry = Entry {
            id: format!("{index:0>MAX_ID_BYTES$}"),
            timeframes,
            ..symbol("")
        };
        entry_of_len(entry, MAX_ENTRY_BYTES)
    };
    let answer = CatalogAnswer::Page(Page {
        entries: (0..MAX_PAGE_ENTRIES).map(largest).collect(),
        next: Some(vec![0; MAX_CURSOR_BYTES]),
    });
    let bytes = answer.encode().unwrap();
    assert_eq!(CatalogAnswer::decode(&bytes), Ok(answer));
    let respond = HostRequest::Respond {
        request: u64::MAX,
        response: &bytes,
    };
    let call = respond.encode().unwrap();
    assert!(
        call.len() <= usize::try_from(MAX_HOST_CALL_BYTES).unwrap(),
        "a respond call of {} bytes",
        call.len()
    );
}

#[test]
fn a_problems_message_has_a_limit() {
    let problem = |len| CatalogAnswer::Problem {
        problem: Problem::Failed,
        message: "m".repeat(len),
    };
    let longest = problem(MAX_MESSAGE_BYTES);
    assert_eq!(
        CatalogAnswer::decode(&longest.encode().unwrap()),
        Ok(longest),
        "the longest message"
    );
    assert_eq!(
        problem(MAX_MESSAGE_BYTES + 1).encode(),
        Err(CatalogError::MessageTooLong),
        "encoding a message past it"
    );
    let mut writer = Writer::new();
    writer.array(3);
    writer.uint(1);
    writer.uint(2);
    writer.str(&"m".repeat(MAX_MESSAGE_BYTES + 1));
    assert!(
        matches!(
            CatalogAnswer::decode(&writer.finish().unwrap()),
            Err(DecodeError::Malformed { expected, at: 3 })
                if expected == CatalogError::MessageTooLong.rule()
        ),
        "decoding a message past it"
    );
}

#[test]
fn unknown_tags_are_refused() {
    let cases: [(&[u8], &str, &str); 6] = [
        (
            &[0x93, 2, 0, 0xa0],
            "an answer's tag: 0 or 1",
            "answer tag 2",
        ),
        (&[0x93, 1, 3, 0xa0], "a problem: 0 to 2", "problem 3"),
        (
            &[
                0x93, 0, 0x91, 0x96, 0xa1, b'i', 0xa1, b't', 0xa0, 0x91, 3, 0x80, 0x90, 0xc0,
            ],
            "an entry's kind: [0, symbol], [1] or [2]",
            "kind 3",
        ),
        (
            &[
                0x93, 0, 0x91, 0x96, 0xa1, b'i', 0xa1, b't', 0xa0, 0x91, 0, 0x80, 0x90, 0xc0,
            ],
            "an entry's kind: [0, symbol], [1] or [2]",
            "a symbol without its symbol",
        ),
        (
            &[
                0x93, 0, 0x91, 0x96, 0xa1, b'i', 0xa1, b't', 0xa0, 0x92, 1, 0xa0, 0x80, 0x90, 0xc0,
            ],
            "an entry's kind: [0, symbol], [1] or [2]",
            "a file with a field",
        ),
        (
            &[
                0x93, 0, 0x91, 0x96, 0xa1, b'i', 0xa1, b't', 0xa0, 0x91, 1, 0x80, 0x91, 0x93, 1, 7,
                0x80, 0xc0,
            ],
            "a timeframe's unit: 0 to 6",
            "unit 7",
        ),
    ];
    for (bytes, rule, case) in cases {
        assert!(
            matches!(
                CatalogAnswer::decode(bytes),
                Err(DecodeError::Malformed { expected, .. }) if expected == rule
            ),
            "{case}: {:?}",
            CatalogAnswer::decode(bytes)
        );
    }
    let count_past_u32 = [
        0x93, 0, 0x91, 0x96, 0xa1, b'i', 0xa1, b't', 0xa0, 0x91, 1, 0x80, 0x91, 0x93, 0xcf, 0, 0,
        0, 1, 0, 0, 0, 0, 1, 0x80, 0xc0,
    ];
    assert!(
        matches!(
            CatalogAnswer::decode(&count_past_u32),
            Err(DecodeError::Malformed { expected, at: 14 })
                if expected == "a timeframe's count: an integer that fits in u32"
        ),
        "a count past u32"
    );
}

#[test]
fn every_truncated_message_and_trailing_byte_is_an_error() {
    let request_bytes = request("btc", Some(vec![1]), 5).encode().unwrap();
    let answer_bytes = page(vec![symbol("a")]).encode().unwrap();
    for len in 0..request_bytes.len() {
        assert!(
            CatalogRequest::decode(request_bytes.get(..len).unwrap()).is_err(),
            "a request of {len} bytes"
        );
    }
    for len in 0..answer_bytes.len() {
        assert!(
            CatalogAnswer::decode(answer_bytes.get(..len).unwrap()).is_err(),
            "an answer of {len} bytes"
        );
    }
    let trailing = |mut bytes: Vec<u8>| {
        let at = bytes.len();
        bytes.push(0);
        (bytes, at)
    };
    let (bytes, at) = trailing(request_bytes);
    assert_eq!(
        CatalogRequest::decode(&bytes),
        Err(DecodeError::TrailingBytes { at }),
        "a request"
    );
    let (bytes, at) = trailing(answer_bytes);
    assert_eq!(
        CatalogAnswer::decode(&bytes),
        Err(DecodeError::TrailingBytes { at }),
        "an answer"
    );
}

#[test]
fn errors_explain_themselves() {
    let cases = [
        (CatalogError::QueryTooLong, "a query of at most 256 bytes"),
        (CatalogError::LimitOutOfRange, "a limit of 1 to 50 entries"),
        (
            CatalogError::CursorTooLong,
            "a cursor of at most 1024 bytes",
        ),
        (CatalogError::TooManyEntries, "a page of at most 50 entries"),
        (
            CatalogError::RepeatedId,
            "an entry whose id no other entry of the page has",
        ),
        (
            CatalogError::IdOutOfRange,
            "an entry's id of 1 to 128 bytes",
        ),
        (
            CatalogError::EmptyTitle,
            "an entry's title that isn't empty",
        ),
        (CatalogError::EmptySymbol, "a symbol that isn't empty"),
        (
            CatalogError::TooManyTimeframes,
            "at most 16 timeframes an entry",
        ),
        (
            CatalogError::RepeatedTimeframe,
            "each timeframe of an entry once",
        ),
        (CatalogError::ZeroCount, "a timeframe's count of at least 1"),
        (
            CatalogError::EntryTooLarge,
            "an entry of at most 1024 bytes",
        ),
        (
            CatalogError::MessageTooLong,
            "a problem's message of at most 1024 bytes",
        ),
        (
            CatalogError::PastTheLimit,
            "a page of at most the request's limit of entries",
        ),
        (CatalogError::TooLarge, "lengths that fit in u32"),
    ];
    for (error, rule) in cases {
        assert_eq!(
            error.to_string(),
            format!("the catalog contract expects {rule}"),
            "{error:?}"
        );
    }
}

#[test]
fn node_settings_put_the_timeframe_over_the_entry() {
    let entry = Entry {
        settings: Settings::new()
            .with("symbol", "BTCUSDT")
            .with("interval", "entry"),
        ..symbol("a")
    };
    let expected = |interval: &str| {
        Some(
            Settings::new()
                .with("symbol", "BTCUSDT")
                .with("interval", interval),
        )
    };
    assert_eq!(
        entry.node_settings(Some(1)),
        expected("4Hours"),
        "the second timeframe"
    );
    assert_eq!(
        entry.node_settings(Some(0)),
        expected("1Minutes"),
        "the first"
    );
    assert_eq!(
        entry.node_settings(None),
        expected("1Minutes"),
        "None takes the first"
    );
    assert_eq!(entry.node_settings(Some(2)), None, "past the timeframes");
    let file = Entry {
        settings: Settings::new().with("path", "bars.csv"),
        ..file("bars.csv")
    };
    assert_eq!(
        file.node_settings(None),
        Some(Settings::new().with("path", "bars.csv")),
        "an entry without timeframes"
    );
    assert_eq!(
        file.node_settings(Some(0)),
        None,
        "a timeframe it doesn't have"
    );
}

#[test]
fn a_timeframe_names_itself_as_a_chart_does() {
    let cases = [
        (100, TimeUnit::Ticks, "100t"),
        (30, TimeUnit::Seconds, "30s"),
        (5, TimeUnit::Minutes, "5m"),
        (4, TimeUnit::Hours, "4h"),
        (1, TimeUnit::Days, "1d"),
        (2, TimeUnit::Weeks, "2w"),
        (1, TimeUnit::Months, "1M"),
    ];
    for (count, unit, expected) in cases {
        assert_eq!(
            timeframe(count, unit).chart_timeframe(),
            expected,
            "{unit:?}"
        );
    }
}

#[test]
fn the_app_checks_a_page_against_its_limit() {
    let two = Page {
        entries: vec![symbol("a"), symbol("b")],
        next: None,
    };
    assert_eq!(
        two.check_limit(&request("", None, 2)),
        Ok(()),
        "at the limit"
    );
    assert_eq!(
        two.check_limit(&request("", None, 1)),
        Err(CatalogError::PastTheLimit),
        "past it"
    );
}

#[test]
fn too_many_timeframes_are_reported_where_the_list_starts() {
    let bare = Entry {
        timeframes: Vec::new(),
        ..symbol("a")
    };
    let mut writer = Writer::new();
    bare.write(&mut writer);
    // The page's array, tag and list of one entry come first, and the empty list of
    // timeframes is the entry's last byte.
    let at = 3 + writer.finish().unwrap().len() - 1;
    let timeframes = (1..=MAX_TIMEFRAMES + 1)
        .map(|count| timeframe(u32::try_from(count).unwrap(), TimeUnit::Days))
        .collect();
    let crowded = Entry { timeframes, ..bare };
    assert_eq!(
        CatalogAnswer::decode(&unchecked_page(&[crowded], None)),
        Err(DecodeError::Malformed {
            expected: CatalogError::TooManyTimeframes.rule(),
            at
        })
    );
}

#[test]
fn a_catalog_comes_with_its_service_a_version_and_a_settings_schema() {
    let source = |provided, catalog, settings| Declaration {
        provided,
        catalog,
        settings,
        sink: false,
    };
    let sink = |provided, catalog| Declaration {
        provided,
        catalog,
        settings: true,
        sink: true,
    };
    let cases = [
        (source(None, false, false), Ok(()), "neither"),
        (
            source(Some(VERSION), true, true),
            Ok(()),
            "both, with a schema",
        ),
        (source(Some("0.1.7"), true, true), Ok(()), "a later patch"),
        (sink(None, false), Ok(()), "a sink without either"),
        (
            source(Some(VERSION), false, true),
            Err("a plugin that provides source.catalog needs a catalog"),
            "the service alone",
        ),
        (
            source(None, true, true),
            Err("a plugin with a catalog must provide source.catalog"),
            "the catalog alone",
        ),
        (
            source(Some(VERSION), true, false),
            Err("a plugin with a catalog needs a settings schema"),
            "no schema",
        ),
        (
            sink(Some(VERSION), false),
            Err(SINK),
            "a sink with the service",
        ),
        (sink(None, true), Err(SINK), "a sink with a catalog"),
    ];
    for (declaration, expected, case) in cases {
        assert_eq!(check_declaration(declaration), expected, "{case}");
    }
    for version in ["0.2.0", "0.0.9", "1.1.0", "not a version"] {
        assert_eq!(
            check_declaration(source(Some(version), true, true)),
            Err(
                "a plugin must provide source.catalog in a version the SDK's catalog module speaks"
            ),
            "{version}"
        );
    }
}

const SINK: &str = "a sink isn't a source, so it can't have a catalog";

#[test]
fn each_rule_names_its_limit() {
    let cases = [
        (CatalogError::QueryTooLong, MAX_QUERY_BYTES.to_string()),
        (CatalogError::LimitOutOfRange, MAX_PAGE_ENTRIES.to_string()),
        (CatalogError::TooManyEntries, MAX_PAGE_ENTRIES.to_string()),
        (CatalogError::CursorTooLong, MAX_CURSOR_BYTES.to_string()),
        (CatalogError::EntryTooLarge, MAX_ENTRY_BYTES.to_string()),
        (CatalogError::IdOutOfRange, MAX_ID_BYTES.to_string()),
        (CatalogError::TooManyTimeframes, MAX_TIMEFRAMES.to_string()),
        (CatalogError::MessageTooLong, MAX_MESSAGE_BYTES.to_string()),
    ];
    for (error, limit) in cases {
        assert!(error.rule().contains(&limit), "{error:?}: {}", error.rule());
    }
}

#[test]
fn a_version_is_compatible_as_a_caret_range_takes_it() {
    for (version, ours, expected) in [
        ("0.1.7", "0.1.0", true),
        ("0.2.0", "0.1.0", false),
        ("1.4.0", "1.0.0", true),
        ("1.0.0", "1.4.0", true),
        ("2.0.0", "1.0.0", false),
        ("0.1.0", "1.0.0", false),
        ("bad", "1.0.0", false),
        ("1.0.0", "bad", false),
    ] {
        assert_eq!(
            compatible(version, ours),
            expected,
            "{version} against {ours}"
        );
    }
}

#[test]
fn a_chart_timeframe_reads_back_and_nothing_else_does() {
    for (unit, name) in [
        (TimeUnit::Ticks, "100t"),
        (TimeUnit::Seconds, "30s"),
        (TimeUnit::Minutes, "5m"),
        (TimeUnit::Hours, "4h"),
        (TimeUnit::Days, "1d"),
        (TimeUnit::Weeks, "1w"),
        (TimeUnit::Months, "1M"),
    ] {
        let (count, read) = Timeframe::read_chart_timeframe(name).unwrap();
        assert_eq!(read, unit, "{name}");
        let timeframe = Timeframe {
            count,
            unit,
            settings: Settings::new(),
        };
        assert_eq!(timeframe.chart_timeframe(), name);
    }
    for other in [
        "",
        "m",
        "5",
        "0m",
        "05m",
        "+5m",
        "-5m",
        "5 m",
        "5x",
        "5D",
        "m5",
        "1h30m",
        "5\u{fc}",
        "4294967296m",
    ] {
        assert_eq!(Timeframe::read_chart_timeframe(other), None, "{other:?}");
    }
}
