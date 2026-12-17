use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::catalog::{Entry, EntryKind, TimeUnit, Timeframe};
use achart_abi::palette::PanePlace;
use achart_core::{Setting, Settings};

use super::*;
use crate::test_support::{all_kinds_schema, indicator_schema};

#[derive(Debug)]
struct SampleIntents;

impl Intents for SampleIntents {
    fn parse(&self, context: IntentContext<'_>) -> Vec<IntentRow> {
        if context.query.starts_with("alert ") {
            vec![IntentRow {
                id: String::from("alert-1"),
                title: String::from("Create alert"),
                hint: String::from("App intent"),
                command: String::from("alerts.create"),
                arguments: None,
            }]
        } else {
            Vec::new()
        }
    }
}

#[test]
fn split_words_handles_whitespace_and_quoted_tokens() {
    assert_eq!(
        split_words("  rsi   21  \"new pane\"  \"\" "),
        vec![
            String::from("rsi"),
            String::from("21"),
            String::from("new pane"),
            String::new(),
        ],
        "splits whitespace and keeps quoted spaces and empty quoted token"
    );
    assert!(
        split_words("   ").is_empty(),
        "whitespace only returns empty"
    );
}

#[test]
fn parse_setting_value_handles_numbers_and_booleans() {
    let schema = all_kinds_schema();
    let field = |name: &str| schema.fields().find(|f| f.name == name).expect("field");

    assert_eq!(
        parse_setting_value(field("period"), "21", None),
        Some(Setting::Int(21)),
        "int"
    );
    assert_eq!(
        parse_setting_value(field("period"), "999", None),
        None,
        "out-of-range int"
    );
    assert_eq!(
        parse_setting_value(field("factor"), "2.5", None),
        Some(Setting::F64(2.5)),
        "f64"
    );
    assert_eq!(
        parse_setting_value(field("factor"), "NaN", None),
        None,
        "NaN rejected"
    );
    assert_eq!(
        parse_setting_value(field("factor"), "inf", None),
        None,
        "inf rejected"
    );

    for (raw, expected) in [
        ("on", true),
        ("TRUE", true),
        ("yes", true),
        ("1", true),
        ("off", false),
        ("False", false),
        ("no", false),
        ("0", false),
    ] {
        assert_eq!(
            parse_setting_value(field("active"), raw, None),
            Some(Setting::Bool(expected)),
            "bool token `{raw}` parses"
        );
    }
    assert_eq!(
        parse_setting_value(field("active"), "toggle", Some(&Setting::Bool(true))),
        Some(Setting::Bool(false)),
        "toggle flips true to false"
    );
    assert_eq!(
        parse_setting_value(field("active"), "toggle", None),
        None,
        "toggle needs current"
    );
    assert_eq!(
        parse_setting_value(field("active"), "maybe", None),
        None,
        "bad bool rejected"
    );
}

#[test]
fn parse_setting_value_handles_choices_colours_styles_columns_and_text() {
    let schema = all_kinds_schema();
    let field = |name: &str| schema.fields().find(|f| f.name == name).expect("field");

    assert_eq!(
        parse_setting_value(field("mode"), "SMA", None),
        Some(Setting::Str(String::from("sma"))),
        "choice matches value"
    );
    assert_eq!(
        parse_setting_value(field("mode"), "Exponential", None),
        Some(Setting::Str(String::from("ema"))),
        "choice matches label"
    );
    assert_eq!(
        parse_setting_value(field("mode"), "wma", None),
        None,
        "unknown choice"
    );
    assert_eq!(
        parse_setting_value(field("colour"), "#aabbcc", None),
        Some(Setting::Str(String::from("#aabbcc"))),
        "valid hex colour"
    );
    assert_eq!(
        parse_setting_value(field("colour"), "notacolor", None),
        None,
        "bad colour"
    );
    assert_eq!(
        parse_setting_value(field("dash"), "DASHED", None),
        Some(Setting::Str(String::from("dashed"))),
        "line style parses"
    );
    assert_eq!(
        parse_setting_value(field("dash"), "zig", None),
        None,
        "unknown line style"
    );
    assert_eq!(
        parse_setting_value(field("source"), "hlc3", None),
        Some(Setting::Str(String::from("hlc3"))),
        "column name parses"
    );
    assert_eq!(
        parse_setting_value(field("source"), "", None),
        None,
        "empty column rejected"
    );
    assert_eq!(
        parse_setting_value(field("label"), "fast", None),
        Some(Setting::Str(String::from("fast"))),
        "text field parses"
    );
}

#[test]
fn parse_add_inputs_handles_positional_named_and_pane_suffixes() {
    let schema = indicator_schema();
    let tokens = vec![String::from("21"), String::from("smooth=on")];
    let parsed = parse_add_inputs(&schema, &tokens, PanePlace::Price).expect("valid add");
    assert_eq!(
        parsed.inputs.get("period"),
        Some(&Setting::Int(21)),
        "positional period"
    );
    assert_eq!(
        parsed.inputs.get("smooth"),
        Some(&Setting::Bool(true)),
        "named smooth"
    );
    assert_eq!(parsed.place, PanePlace::Price, "default place kept");
    assert!(!parsed.place_explicit, "place not explicit");

    let new_pane = parse_add_inputs(
        &schema,
        &[
            String::from("21"),
            String::from("new"),
            String::from("pane"),
        ],
        PanePlace::Price,
    )
    .expect("new pane");
    assert_eq!(new_pane.place, PanePlace::New, "trailing new pane");
    assert!(new_pane.place_explicit, "place_explicit true");

    let price_pane = parse_add_inputs(
        &schema,
        &[String::from("PRICE"), String::from("PANE")],
        PanePlace::New,
    )
    .expect("price pane");
    assert_eq!(price_pane.place, PanePlace::Price, "trailing price pane");
    assert_eq!(
        price_pane.inputs.get("period"),
        Some(&Setting::Int(14)),
        "defaults filled"
    );

    // Non-"pane" second word is NOT stripped as a pane suffix.
    assert!(
        parse_add_inputs(
            &schema,
            &[String::from("new"), String::from("other")],
            PanePlace::Price
        )
        .is_none(),
        "`new other` must not be mistaken for `new pane`"
    );
}

#[test]
fn parse_schema_inputs_and_command_arguments_enforce_validation() {
    let schema = indicator_schema();
    assert!(
        parse_add_inputs(&schema, &[String::from("colour=#ff0000")], PanePlace::Price).is_none(),
        "style field rejected in Add inputs"
    );
    assert!(
        parse_schema_inputs(
            &schema,
            &[String::from("period=10"), String::from("Period=20")],
            FieldScope::InputsOnly,
        )
        .is_none(),
        "duplicate named assignment rejected"
    );
    assert!(
        parse_schema_inputs(
            &schema,
            &[
                String::from("10"),
                String::from("on"),
                String::from("extra")
            ],
            FieldScope::InputsOnly,
        )
        .is_none(),
        "too many positional tokens rejected"
    );

    let cmd_args = parse_command_arguments(
        &all_kinds_schema(),
        &[String::from("dash=dashed"), String::from("Label=test")],
    )
    .expect("valid command args");
    assert_eq!(
        cmd_args.get("dash"),
        Some(&Setting::Str(String::from("dashed"))),
        "by name"
    );
    assert_eq!(
        cmd_args.get("label"),
        Some(&Setting::Str(String::from("test"))),
        "by label"
    );
    let cap = crate::test_support::note_schema();
    let ok = vec!["x".repeat(1015)];
    let over = vec!["x".repeat(1016)];
    assert!(
        parse_add_inputs(&cap, &ok, PanePlace::Price).is_some(),
        "1024B add"
    );
    assert!(
        parse_add_inputs(&cap, &over, PanePlace::Price).is_none(),
        "1025B add"
    );
    assert!(parse_command_arguments(&cap, &ok).is_some(), "1024B cmd");
    assert!(parse_command_arguments(&cap, &over).is_none(), "1025B cmd");
}

#[test]
fn parse_symbol_timeframe_preserves_minute_vs_month_case() {
    let entry = Entry {
        id: String::from("BTCUSDT"),
        title: String::from("BTC/USDT"),
        detail: String::from("Binance"),
        kind: EntryKind::Symbol(String::from("BTC/USDT")),
        settings: Settings::new(),
        timeframes: vec![
            Timeframe {
                count: 1,
                unit: TimeUnit::Minutes,
                settings: Settings::new(),
            },
            Timeframe {
                count: 4,
                unit: TimeUnit::Hours,
                settings: Settings::new(),
            },
            Timeframe {
                count: 1,
                unit: TimeUnit::Months,
                settings: Settings::new(),
            },
        ],
    };

    assert_eq!(
        parse_symbol_timeframe(&entry, "btc"),
        Some((String::from("btc"), None)),
        "bare"
    );
    assert_eq!(
        parse_symbol_timeframe(&entry, "btc 4H"),
        Some((String::from("btc"), Some(1))),
        "4H"
    );
    assert_eq!(
        parse_symbol_timeframe(&entry, "btc 1m"),
        Some((String::from("btc"), Some(0))),
        "1m"
    );
    assert_eq!(
        parse_symbol_timeframe(&entry, "btc 1M"),
        Some((String::from("btc"), Some(2))),
        "1M"
    );
    assert_eq!(
        find_timeframe_index(&entry.timeframes[..1], "1M"),
        None,
        "1M != 1m"
    );
    assert_eq!(
        find_timeframe_index(&entry.timeframes[2..], "1m"),
        None,
        "1m != 1M"
    );
    assert_eq!(parse_symbol_timeframe(&entry, "btc 9h"), None, "unknown tf");
    assert_eq!(
        parse_symbol_timeframe(&entry, "btc 4h extra"),
        None,
        "three tokens"
    );
}

#[test]
fn parse_setting_query_and_format_setting_value_and_intents() {
    let schema = all_kinds_schema();
    let active = schema
        .fields()
        .find(|f| f.name == "active")
        .expect("active");
    assert_eq!(
        parse_setting_query(
            active,
            "show crosshair off",
            &["Show crosshair"],
            Some(&Setting::Bool(true)),
        ),
        Some(Setting::Bool(false)),
        "multi-word setting name matches prefix"
    );
    assert_eq!(
        parse_setting_query(active, "crosshair off", &["Show crosshair"], None),
        Some(Setting::Bool(false)),
        "second word matches after space"
    );
    assert_eq!(
        parse_setting_query(active, "grid off", &["show_grid"], None),
        Some(Setting::Bool(false)),
        "second word matches after underscore"
    );
    assert_eq!(
        parse_setting_query(active, "crosshair", &["crosshair"], None),
        None,
        "no value"
    );
    assert_eq!(
        parse_setting_query(active, "other off", &["crosshair"], None),
        None,
        "wrong name"
    );
    assert_eq!(
        format_setting_value(&Setting::Bool(true)),
        "on",
        "bool true"
    );
    assert_eq!(
        format_setting_value(&Setting::Bool(false)),
        "off",
        "bool false"
    );
    assert_eq!(format_setting_value(&Setting::Int(21)), "21", "int");
    assert_eq!(format_setting_value(&Setting::F64(1.5)), "1.5", "f64");
    assert_eq!(
        format_setting_value(&Setting::Str(String::from("ema"))),
        "ema",
        "str"
    );
}

#[test]
fn parse_setting_query_scored_returns_match_tier_and_rejects_substrings() {
    let schema = all_kinds_schema();
    let active = schema
        .fields()
        .find(|f| f.name == "active")
        .expect("active");
    assert_eq!(
        parse_setting_query(active, "hair off", &["crosshair"], None),
        None,
        "mid-word substring does not trigger setting-with-value parse"
    );
    assert_eq!(
        parse_setting_query(active, "\"\" off", &["crosshair"], None),
        None,
        "empty quoted setting name returns None"
    );
    let exact = parse_setting_query_scored(active, "crosshair off", &["Crosshair"], None)
        .expect("exact setting parse");
    let prefix = parse_setting_query_scored(active, "cross off", &["Crosshair"], None)
        .expect("prefix setting parse");
    let word = parse_setting_query_scored(active, "crosshair off", &["Show crosshair"], None)
        .expect("word-start setting parse");
    assert_eq!(exact.0.tier, MatchTier::Exact, "exact setting name tier");
    assert_eq!(prefix.0.tier, MatchTier::Prefix, "prefix setting name tier");
    assert_eq!(
        word.0.tier,
        MatchTier::WordStart,
        "word-start setting name tier"
    );
}

#[test]
fn intents_trait_and_no_intents_behave_as_expected() {
    let ctx = IntentContext {
        scope: None,
        query: "alert btc 100k",
        chart_symbol: Some("BTC/USDT"),
        chart_timeframe: Some("4h"),
    };
    assert!(NoIntents.parse(ctx).is_empty(), "NoIntents returns empty");
    let rows = SampleIntents.parse(ctx);
    assert_eq!(rows.len(), 1, "custom Intents returns row");
    assert_eq!(rows[0].command, "alerts.create", "custom intent command");
}
