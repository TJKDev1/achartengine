use alloc::format;
use alloc::string::String;
use alloc::vec;

use achart_abi::catalog::MAX_QUERY_BYTES as MAX_CATALOG_QUERY_BYTES;
use achart_abi::manifest::Permission;
use achart_abi::palette::{
    MAX_ASK_REQUEST_BYTES, MAX_CONTEXT_ROWS, MAX_QUERY_BYTES, Scope, TimeRange,
};
use achart_core::{Licence, LicenceRule, Setting, Settings, Timestamp};

use super::*;
use crate::test_support::{manifest_with, open_licence, price_dataset};

#[test]
fn truncate_utf8_respects_char_boundaries_and_limit() {
    assert_eq!(
        truncate_utf8("abcde", 10),
        "abcde",
        "short string unchanged"
    );
    assert_eq!(truncate_utf8("abcde", 5), "abcde", "exact length unchanged");
    assert_eq!(truncate_utf8("abcde", 3), "abc", "ASCII cut at exact byte");
    assert_eq!(
        truncate_utf8("aé€", 2),
        "a",
        "must not split 2-byte UTF-8 char"
    );
    assert_eq!(truncate_utf8("aé€", 3), "aé", "fits 1+2 bytes");
    assert_eq!(
        truncate_utf8("aé€", 5),
        "aé",
        "must not split 3-byte UTF-8 char"
    );
    assert_eq!(truncate_utf8("aé€", 6), "aé€", "fits full 6 bytes");
    assert_eq!(truncate_utf8("abc", 0), "", "zero byte limit returns empty");
}

#[test]
fn extract_symbol_word_enforces_12_byte_cap_charset_and_timeframe() {
    for (input, expected) in [
        ("btc", Some("btc")),
        ("  BTC/USDT  ", Some("BTC/USDT")),
        ("BIN:BTC-USD_", Some("BIN:BTC-USD_")),
        ("BIN:BTC-USD_X", None),
        ("./:-_", None),
        ("btc 4h", Some("btc")),
        ("AAPL 15m", Some("AAPL")),
        ("AAPL 1M", Some("AAPL")),
        ("AAPL 100t", Some("AAPL")),
        ("AAPL 0m", None),
        ("AAPL 4x", None),
        ("btc 4h extra", None),
        ("reset chart", None),
        ("café", None),
        ("   ", None),
    ] {
        assert_eq!(
            extract_symbol_word(input),
            expected,
            "extract_symbol_word(`{input}`)"
        );
    }
}

#[test]
fn route_catalog_enforces_privacy_matrix() {
    let local = manifest_with("local.files", vec![Permission::Storage]);
    let net = manifest_with(
        "remote.ex",
        vec![Permission::Net(vec![String::from("api.ex.com")])],
    );

    assert_eq!(
        route_catalog(&net, Some(Scope::Symbols), ""),
        CatalogRoute::Query(String::new()),
        "empty `@` lists default"
    );
    let long = "a".repeat(MAX_CATALOG_QUERY_BYTES + 20);
    assert_eq!(
        route_catalog(&net, Some(Scope::Symbols), &long),
        CatalogRoute::Query("a".repeat(MAX_CATALOG_QUERY_BYTES)),
        "`@` capped at 256 bytes"
    );
    assert_eq!(
        route_catalog(&net, None, "btc"),
        CatalogRoute::Skip,
        "net catalog skipped outside `@`"
    );
    assert_eq!(
        route_catalog(&local, None, "btc 4h"),
        CatalogRoute::Query(String::from("btc")),
        "local gets symbol word"
    );
    assert_eq!(
        route_catalog(&local, None, "why did price move"),
        CatalogRoute::Skip,
        "local skips phrase"
    );

    for scope in [
        Scope::Commands,
        Scope::Add,
        Scope::Settings,
        Scope::Workspaces,
        Scope::Ask,
    ] {
        assert_eq!(
            route_catalog(&local, Some(scope), "btc"),
            CatalogRoute::Skip,
            "local skipped in other scope"
        );
        assert_eq!(
            route_catalog(&net, Some(scope), "btc"),
            CatalogRoute::Skip,
            "net skipped in other scope"
        );
    }
}

#[test]
fn route_search_provider_and_sent_to_banner_enforce_consent() {
    let local = manifest_with("local.search", vec![Permission::Storage]);
    let net = manifest_with("net.search", vec![Permission::UserHosts]);

    assert_eq!(
        route_search_provider(&local, None, "   ", true),
        SearchRoute::Skip,
        "blank skipped"
    );
    assert_eq!(
        route_search_provider(&local, Some(Scope::Ask), "btc", true),
        SearchRoute::Skip,
        "Ask skips local"
    );
    assert_eq!(
        route_search_provider(&net, Some(Scope::Ask), "btc", true),
        SearchRoute::Skip,
        "Ask skips net"
    );

    let long = "x".repeat(MAX_QUERY_BYTES + 10);
    assert_eq!(
        route_search_provider(&local, None, &long, false),
        SearchRoute::Send("x".repeat(MAX_QUERY_BYTES)),
        "local capped"
    );
    assert!(
        !shows_sent_to_banner(&local, None, true),
        "local never shows banner"
    );

    assert_eq!(
        route_search_provider(&net, None, "btc", false),
        SearchRoute::ManualOnly,
        "net off -> ManualOnly"
    );
    assert!(
        !shows_sent_to_banner(&net, None, false),
        "banner off when sayt off"
    );
    assert_eq!(
        route_search_provider(&net, Some(Scope::Commands), "reset", true),
        SearchRoute::Send(String::from("reset")),
        "net on sends"
    );
    assert!(
        shows_sent_to_banner(&net, None, true),
        "banner shown when sayt on"
    );
    assert!(
        !shows_sent_to_banner(&net, Some(Scope::Ask), true),
        "banner hidden in Ask"
    );
}

fn sample_snapshot() -> ChartSnapshot {
    let contained = manifest_with("achart.sma", vec![Permission::Storage]);
    let networked = manifest_with(
        "third.bot",
        vec![Permission::Net(vec![String::from("bot.example")])],
    );
    ChartSnapshot {
        symbol: String::from("BTC/USDT"),
        timeframe: String::from("4h"),
        visible: Some(TimeRange {
            start: Timestamp(100),
            end: Timestamp(200),
        }),
        nodes: vec![
            ChartNodeSnapshot {
                node: 1,
                plugin: String::from("achart.sma"),
                name: String::from("SMA"),
                manifest: contained.clone(),
                inputs: Settings::new().with("period", Setting::Int(20)),
            },
            ChartNodeSnapshot {
                node: 1,
                plugin: String::from("achart.sma"),
                name: String::from("Duplicate"),
                manifest: contained,
                inputs: Settings::new(),
            },
            ChartNodeSnapshot {
                node: 2,
                plugin: String::from("third.bot"),
                name: String::from("Bot"),
                manifest: networked,
                inputs: Settings::new().with("secret_url", Setting::Str(String::from("private"))),
            },
            ChartNodeSnapshot {
                node: 3,
                plugin: String::from("INVALID ID!"),
                name: String::from("Bad"),
                manifest: manifest_with("bad", vec![]),
                inputs: Settings::new(),
            },
        ],
        rows: Some(price_dataset(10, open_licence())),
    }
}

#[test]
fn build_ask_request_filters_non_contained_inputs_and_respects_sharing() {
    assert!(
        build_ask_request("   ", AskSharing::Chart, None, 1).is_none(),
        "blank yields None"
    );
    let mut snapshot = sample_snapshot();

    let q_only = build_ask_request(
        "what happened?",
        AskSharing::QuestionOnly,
        Some(&snapshot),
        7,
    )
    .expect("valid");
    assert_eq!(q_only.request.thread, 7, "thread preserved");
    assert!(
        q_only.request.context.is_none(),
        "QuestionOnly omits context"
    );

    let chart_only =
        build_ask_request("explain", AskSharing::Chart, Some(&snapshot), 2).expect("valid");
    let ctx = chart_only
        .request
        .context
        .as_ref()
        .expect("context present");
    assert_eq!(ctx.symbol, "BTC/USDT", "symbol preserved");
    assert_eq!(
        ctx.nodes.len(),
        2,
        "duplicate and invalid plugin id filtered"
    );
    assert!(ctx.nodes[0].inputs.is_some(), "contained node keeps inputs");
    assert!(
        ctx.nodes[1].inputs.is_none(),
        "non-contained node inputs stripped"
    );
    assert!(ctx.rows.is_none(), "Chart sharing omits rows");
    assert!(chart_only.request.encode().is_ok(), "encodes cleanly");

    snapshot.visible = Some(TimeRange {
        start: Timestamp(500),
        end: Timestamp(100),
    });
    let inv = build_ask_request("explain", AskSharing::Chart, Some(&snapshot), 3).expect("valid");
    assert!(
        inv.request.context.as_ref().expect("ctx").visible.is_none(),
        "inverted range dropped"
    );
}

#[test]
fn build_ask_request_blocks_forbidden_licence() {
    let licences = [
        Licence {
            export: LicenceRule::Forbidden,
            redistribute: LicenceRule::Allowed,
        },
        Licence {
            export: LicenceRule::Allowed,
            redistribute: LicenceRule::Forbidden,
        },
    ];
    for licence in licences {
        let snap = ChartSnapshot {
            symbol: String::from("AAPL"),
            timeframe: String::from("1d"),
            visible: None,
            nodes: vec![],
            rows: Some(price_dataset(5, licence)),
        };
        assert!(
            rows_blocked_by_licence(AskSharing::ChartAndPrices, Some(&snap)),
            "detects blocked"
        );
        assert!(
            !rows_blocked_by_licence(AskSharing::Chart, Some(&snap)),
            "Chart never blocks"
        );
        let built =
            build_ask_request("check", AskSharing::ChartAndPrices, Some(&snap), 1).expect("valid");
        assert!(built.rows_blocked_by_licence, "licence block flag set");
        assert!(
            built.request.context.as_ref().expect("ctx").rows.is_none(),
            "rows withheld"
        );
    }
}

#[test]
fn build_ask_request_caps_1000_rows_keeping_newest_suffix() {
    // Exactly 1,000 rows: not trimmed.
    let exact_snap = ChartSnapshot {
        symbol: String::from("ETH/USD"),
        timeframe: String::from("1m"),
        visible: None,
        nodes: vec![],
        rows: Some(price_dataset(MAX_CONTEXT_ROWS, open_licence())),
    };
    let exact =
        build_ask_request("ok?", AskSharing::ChartAndPrices, Some(&exact_snap), 1).expect("ok");
    assert!(!exact.trimmed, "exact 1,000 rows is not trimmed");
    assert_eq!(
        exact
            .request
            .context
            .as_ref()
            .expect("ctx")
            .rows
            .as_ref()
            .expect("rows")
            .row_count(),
        MAX_CONTEXT_ROWS,
        "all 1,000 rows kept"
    );

    // 1,050 rows: drops oldest 50 so first kept timestamp is row 50.
    let over_snap = ChartSnapshot {
        rows: Some(price_dataset(MAX_CONTEXT_ROWS + 50, open_licence())),
        ..exact_snap
    };
    let over =
        build_ask_request("trend?", AskSharing::ChartAndPrices, Some(&over_snap), 1).expect("ok");
    assert!(over.trimmed, "1,050 rows sets trimmed=true");
    let rows = over
        .request
        .context
        .as_ref()
        .expect("ctx")
        .rows
        .as_ref()
        .expect("rows");
    assert_eq!(rows.row_count(), MAX_CONTEXT_ROWS, "capped at 1,000 rows");
    if let achart_core::ColumnValues::Timestamp(times) = &rows.columns()[0].values {
        assert_eq!(
            times[0],
            Timestamp(50 * 60_000_000_000),
            "oldest 50 rows dropped"
        );
    } else {
        panic!("expected timestamp column");
    }
}

#[test]
fn build_ask_request_binary_searches_wide_rows_for_56_kib() {
    let times: Vec<Timestamp> = (0..500).map(|i| Timestamp(i * 1_000)).collect();
    let mut columns = vec![achart_core::Column::new(
        "time",
        achart_core::ColumnValues::Timestamp(times),
    )];
    let open = achart_core::ColumnMeta {
        licence: open_licence(),
        ..achart_core::ColumnMeta::default()
    };
    for c in 0..16 {
        let vals: Vec<f64> = (0..500)
            .map(|i| f64::from(u32::try_from(i + c).unwrap_or(0)))
            .collect();
        columns.push(
            achart_core::Column::new(format!("c{c}"), achart_core::ColumnValues::F64(vals))
                .with_meta(open.clone()),
        );
    }
    let wide_ds = Dataset::new(columns, Some("time")).expect("wide dataset");
    let wide_snap = ChartSnapshot {
        symbol: String::from("BTC"),
        timeframe: String::from("1m"),
        visible: None,
        nodes: vec![],
        rows: Some(wide_ds),
    };
    let fitted =
        build_ask_request("q", AskSharing::ChartAndPrices, Some(&wide_snap), 1).expect("ok");
    assert!(fitted.trimmed, "wide rows trigger 56 KiB trim");
    let kept = fitted
        .request
        .context
        .as_ref()
        .expect("ctx")
        .rows
        .as_ref()
        .expect("partial rows kept");
    let kept_n = kept.row_count();
    assert!(
        kept_n > 100 && kept_n < 500,
        "binary search keeps partial suffix ({kept_n})"
    );
    if let achart_core::ColumnValues::Timestamp(t) = &kept.columns()[0].values {
        assert_eq!(t[kept_n - 1], Timestamp(499 * 1_000), "keeps newest row");
        assert_eq!(
            t[0],
            Timestamp(i64::try_from(500 - kept_n).unwrap_or(0) * 1_000),
            "exact suffix start"
        );
    } else {
        panic!("expected timestamp");
    }
    assert!(
        fitted.request.encode().expect("enc").len() <= MAX_ASK_REQUEST_BYTES,
        "fits 56 KiB"
    );
}

#[test]
fn build_ask_request_drops_all_rows_then_nodes_when_needed() {
    // Even a single 60 KiB row cannot fit, so binary search lands on low == 0 -> rows: None.
    let blob = "x".repeat(60_000);
    let huge_str = achart_core::StrValues::from_strs([blob.as_str()]).expect("valid str values");
    let open = achart_core::ColumnMeta {
        licence: open_licence(),
        ..achart_core::ColumnMeta::default()
    };
    let one_huge = Dataset::new(
        vec![
            achart_core::Column::new(
                "time",
                achart_core::ColumnValues::Timestamp(vec![Timestamp(1)]),
            )
            .with_meta(open.clone()),
            achart_core::Column::new("blob", achart_core::ColumnValues::Str(huge_str))
                .with_meta(open),
        ],
        Some("time"),
    )
    .expect("valid");
    let snap_one = ChartSnapshot {
        symbol: String::from("BTC"),
        timeframe: String::from("1h"),
        visible: None,
        nodes: vec![],
        rows: Some(one_huge),
    };
    let dropped_all =
        build_ask_request("q", AskSharing::ChartAndPrices, Some(&snap_one), 1).expect("ok");
    assert!(dropped_all.trimmed, "dropping lone huge row marks trimmed");
    assert!(
        dropped_all
            .request
            .context
            .as_ref()
            .expect("ctx")
            .rows
            .is_none(),
        "low==0 yields rows=None"
    );
}

#[test]
fn build_ask_request_drops_trailing_nodes_when_nodes_exceed_56_kib() {
    let contained = manifest_with("achart.ind", vec![]);
    let big_nodes: Vec<ChartNodeSnapshot> = (0..120)
        .map(|i| ChartNodeSnapshot {
            node: u64::try_from(i).unwrap_or(0),
            plugin: String::from("achart.ind"),
            name: format!("Indicator {i}"),
            manifest: contained.clone(),
            inputs: Settings::new().with("note", Setting::Str("z".repeat(600))),
        })
        .collect();
    let empty_rows_snap = ChartSnapshot {
        symbol: String::from("BTC"),
        timeframe: String::from("1h"),
        visible: None,
        nodes: big_nodes,
        rows: Some(price_dataset(0, open_licence())),
    };
    let fitted = build_ask_request(
        "summarize",
        AskSharing::ChartAndPrices,
        Some(&empty_rows_snap),
        9,
    )
    .expect("trimmed");
    assert!(fitted.trimmed, "oversized nodes mark trimmed");
    assert!(
        fitted.request.encode().expect("encodes").len() <= MAX_ASK_REQUEST_BYTES,
        "fits 56 KiB"
    );
    let fitted_ctx = fitted.request.context.as_ref().expect("context kept");
    assert!(
        fitted_ctx.rows.is_none() && fitted_ctx.nodes.len() < 120,
        "trailing nodes dropped"
    );
}

#[test]
fn ask_disclosure_formats_every_combination() {
    assert_eq!(
        ask_disclosure("LocalAI", AskSharing::QuestionOnly, false, false, false),
        "Question → LocalAI",
        "local q"
    );
    assert_eq!(
        ask_disclosure("Analysis", AskSharing::Chart, true, false, false),
        "Question + chart → Analysis · online",
        "online chart"
    );
    assert_eq!(
        ask_disclosure("Analysis", AskSharing::ChartAndPrices, true, false, true),
        "Question + chart + prices → Analysis · online · trimmed",
        "trimmed prices"
    );
    assert_eq!(
        ask_disclosure("Analysis", AskSharing::ChartAndPrices, true, true, false),
        "Question + chart → Analysis · online · prices blocked by licence",
        "blocked licence notice"
    );
}
