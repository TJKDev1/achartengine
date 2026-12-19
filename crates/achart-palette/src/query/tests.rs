use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::catalog::{Entry, EntryKind, TimeUnit, Timeframe};
use achart_abi::palette::PanePlace;
use achart_core::{Setting, Settings};

use super::*;
use crate::test_support::{all_kinds_schema, indicator_schema};
use achart_abi::settings_schema::Choice;

#[derive(Debug)]
struct SampleIntents;

impl Intents for SampleIntents {
    fn parse(&self, context: IntentContext<'_>) -> Vec<IntentRow> {
        if context.query.starts_with("alert ") {
            vec![IntentRow {
                id: String::from("alert-1"),
                title: String::from("Create alert"),
                hint: String::from("App intent"),
                action: IntentAction::RunAppCommand {
                    command: String::from("alerts.create"),
                    arguments: None,
                },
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
fn parse_setting_value_accepts_oklch_and_engine_tokens() {
    let schema = all_kinds_schema();
    let field = |name: &str| schema.fields().find(|f| f.name == name).expect("field");
    assert_eq!(
        parse_setting_value(field("colour"), "oklch(0.6 0.15 240)", None),
        Some(Setting::Str(String::from("oklch(0.6 0.15 240)"))),
        "valid oklch colour"
    );
    assert_eq!(
        parse_setting_value(field("colour"), "{color.series-2}", None),
        Some(Setting::Str(String::from("{color.series-2}"))),
        "valid engine colour token"
    );
    assert_eq!(
        parse_setting_value(field("colour"), "{color.live}", None),
        None,
        "host-only colour token refused"
    );
    assert_eq!(
        parse_setting_value(field("dash"), "{dash.series-2}", None),
        Some(Setting::Str(String::from("{dash.series-2}"))),
        "dash token parses"
    );
    assert_eq!(
        parse_setting_value(field("dash"), "{color.line}", None),
        None,
        "colour token refused for dash"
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
    let exact = parse_setting_query_scored(
        active,
        "crosshair off",
        |name| best_name_score(name, &["Crosshair"]),
        None,
        None,
    )
    .expect("exact setting parse");
    let prefix = parse_setting_query_scored(
        active,
        "cross off",
        |name| best_name_score(name, &["Crosshair"]),
        None,
        None,
    )
    .expect("prefix setting parse");
    let word = parse_setting_query_scored(
        active,
        "crosshair off",
        |name| best_name_score(name, &["Show crosshair"]),
        None,
        None,
    )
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
    assert!(
        matches!(&rows[0].action, IntentAction::RunAppCommand { command, .. } if command == "alerts.create"),
        "custom intent command"
    );
}

#[test]
fn parse_setting_value_for_validates_plugin_tokens() {
    let schema = crate::test_support::plugin_token_schema("acme.plug");
    let colour = schema
        .fields()
        .find(|f| f.name == "colour")
        .expect("colour");
    let dash = schema.fields().find(|f| f.name == "dash").expect("dash");

    assert_eq!(
        parse_setting_value_for(colour, "{plugin/acme.plug/alt}", None, Some("acme.plug")),
        Some(Setting::from("{plugin/acme.plug/alt}")),
        "own plugin colour token accepted"
    );
    assert_eq!(
        parse_setting_value_for(dash, "{plugin/acme.plug/dash2}", None, Some("acme.plug")),
        Some(Setting::from("{plugin/acme.plug/dash2}")),
        "own plugin dash token accepted"
    );
    assert_eq!(
        parse_setting_value_for(colour, "{plugin/other.plug/alt}", None, Some("acme.plug")),
        None,
        "foreign plugin colour token refused"
    );
    assert_eq!(
        parse_setting_value_for(dash, "{plugin/other.plug/dash}", None, Some("acme.plug")),
        None,
        "foreign plugin dash token refused"
    );
    assert_eq!(
        parse_setting_value_for(colour, "{plugin/acme.plug/alt}", None, None),
        None,
        "plugin token refused when plugin is None"
    );
}

#[test]
fn parse_setting_query_for_validates_plugin_tokens() {
    let schema = crate::test_support::plugin_token_schema("acme.plug");
    let colour = schema
        .fields()
        .find(|f| f.name == "colour")
        .expect("colour");

    assert_eq!(
        parse_setting_query_for(
            colour,
            "colour {plugin/acme.plug/alt}",
            &["Colour"],
            None,
            Some("acme.plug"),
        ),
        Some(Setting::from("{plugin/acme.plug/alt}")),
        "setting query accepts own token"
    );
    assert_eq!(
        parse_setting_query_for(
            colour,
            "colour {plugin/other.plug/alt}",
            &["Colour"],
            None,
            Some("acme.plug"),
        ),
        None,
        "setting query refuses foreign token"
    );
    assert_eq!(
        parse_setting_query_for(
            colour,
            "colour {plugin/acme.plug/alt}",
            &["Colour"],
            None,
            None,
        ),
        None,
        "setting query refuses plugin token when plugin is None"
    );
}

#[test]
fn parse_schema_inputs_for_validates_named_and_default_tokens() {
    let schema = crate::test_support::plugin_token_schema("acme.plug");
    let named = [String::from("colour={plugin/acme.plug/named}")];
    let parsed_named =
        parse_schema_inputs_for(&schema, &named, FieldScope::InputsOnly, Some("acme.plug"))
            .expect("named own token + own dash default");
    assert_eq!(
        parsed_named.get("colour"),
        Some(&Setting::from("{plugin/acme.plug/named}")),
        "named own token stored"
    );
    assert_eq!(
        parsed_named.get("dash"),
        Some(&Setting::from("{plugin/acme.plug/dash}")),
        "omitted own-token default filled"
    );
    assert_eq!(
        parse_schema_inputs_for(&schema, &named, FieldScope::InputsOnly, Some("other.plug")),
        None,
        "named acme token refused for other plugin"
    );
    assert_eq!(
        parse_schema_inputs_for(&schema, &named, FieldScope::InputsOnly, None),
        None,
        "named acme token refused for None"
    );

    let hex_only = [String::from("colour=#112233")];
    assert!(
        parse_schema_inputs_for(
            &schema,
            &hex_only,
            FieldScope::InputsOnly,
            Some("acme.plug")
        )
        .is_some(),
        "own dash default passes for owning plugin"
    );
    assert_eq!(
        parse_schema_inputs_for(
            &schema,
            &hex_only,
            FieldScope::InputsOnly,
            Some("other.plug")
        ),
        None,
        "acme dash default fails for other plugin"
    );
    assert_eq!(
        parse_schema_inputs_for(&schema, &hex_only, FieldScope::InputsOnly, None),
        None,
        "acme dash default fails for None"
    );
}

#[test]
fn parse_schema_inputs_for_validates_positional_tokens() {
    let schema = crate::test_support::plugin_token_schema("acme.plug");
    let positional = [String::from("{plugin/acme.plug/pos}")];
    let parsed_pos = parse_schema_inputs_for(
        &schema,
        &positional,
        FieldScope::InputsOnly,
        Some("acme.plug"),
    )
    .expect("positional own token + own dash default");
    assert_eq!(
        parsed_pos.get("colour"),
        Some(&Setting::from("{plugin/acme.plug/pos}")),
        "positional own token stored"
    );
    assert_eq!(
        parse_schema_inputs_for(
            &schema,
            &positional,
            FieldScope::InputsOnly,
            Some("other.plug"),
        ),
        None,
        "positional acme token refused for other plugin"
    );
}

#[test]
fn parse_add_inputs_for_checks_plugin_tokens_with_pane_suffix() {
    let schema = crate::test_support::plugin_token_schema("acme.plug");
    let add_tokens = [
        String::from("{plugin/acme.plug/alt}"),
        String::from("new"),
        String::from("pane"),
    ];
    let added = parse_add_inputs_for(&schema, &add_tokens, PanePlace::Price, Some("acme.plug"))
        .expect("add inputs accept own token");
    assert_eq!(added.place, PanePlace::New, "pane suffix parsed");
    assert_eq!(
        added.inputs.get("colour"),
        Some(&Setting::from("{plugin/acme.plug/alt}")),
        "add input colour stored"
    );
    assert_eq!(
        parse_add_inputs_for(&schema, &add_tokens, PanePlace::Price, Some("other.plug")),
        None,
        "add inputs refuse foreign plugin token"
    );
    assert_eq!(
        parse_add_inputs_for(&schema, &add_tokens, PanePlace::Price, None),
        None,
        "add inputs refuse plugin token for None"
    );
}

/// An Inputs group of a `column` field, then the fields of `middle`, then a `period` of 1 to 500
/// defaulting to `period`, as SMA and RSI declare theirs.
fn column_first_schema(period: i64, middle: Vec<Field>) -> SettingsSchema {
    let mut fields = vec![crate::test_support::field(
        "column",
        "Source",
        FieldKind::Column {
            default: String::from("close"),
            types: Vec::new(),
        },
    )];
    fields.extend(middle);
    fields.push(crate::test_support::field(
        "period",
        "Period",
        FieldKind::Int {
            default: period,
            min: 1,
            max: 500,
            step: 1,
            slider: None,
            unit: String::new(),
        },
    ));
    SettingsSchema {
        version: 1,
        groups: vec![achart_abi::settings_schema::Group {
            label: String::from("Inputs"),
            role: GroupRole::Inputs,
            fields,
        }],
        presets: Vec::new(),
        steps: Vec::new(),
    }
}

/// The inputs `words` parse to against `schema`, or `None` if refused.
fn add_inputs(schema: &SettingsSchema, words: &[&str]) -> Option<Settings> {
    let tokens: Vec<String> = words.iter().map(|word| String::from(*word)).collect();
    parse_add_inputs(schema, &tokens, PanePlace::Price).map(|parsed| parsed.inputs)
}

/// `column` and `period` as settings.
fn column_and_period(column: &str, period: i64) -> Settings {
    Settings::new()
        .with("column", Setting::Str(String::from(column)))
        .with("period", Setting::Int(period))
}

#[test]
fn a_bare_value_goes_to_the_first_field_that_takes_it() {
    let sma = column_first_schema(20, Vec::new());
    let rsi = column_first_schema(14, Vec::new());
    let cases: [(&SettingsSchema, &[&str], Option<Settings>, &str); 6] = [
        (&sma, &["7"], Some(column_and_period("close", 7)), "sma 7"),
        (
            &sma,
            &["close", "7"],
            Some(column_and_period("close", 7)),
            "sma close 7",
        ),
        (
            &sma,
            &["7", "open"],
            Some(column_and_period("open", 7)),
            "sma 7 open",
        ),
        (
            &rsi,
            &["21"],
            Some(column_and_period("close", 21)),
            "rsi 21",
        ),
        (
            &sma,
            &["open"],
            Some(column_and_period("open", 20)),
            "sma open",
        ),
        (
            &sma,
            &["7", "open", "high"],
            None,
            "a third value no field takes",
        ),
    ];
    for (schema, words, expected, case) in cases {
        assert_eq!(add_inputs(schema, words), expected, "{case}");
    }
}

#[test]
fn a_bare_word_goes_to_the_choice_that_has_it_before_a_column() {
    let average = crate::test_support::field(
        "average",
        "Average",
        FieldKind::Choice {
            default: String::from("sma"),
            options: vec![
                Choice {
                    value: String::from("sma"),
                    label: String::from("Simple"),
                },
                Choice {
                    value: String::from("ema"),
                    label: String::from("Exponential"),
                },
            ],
        },
    );
    let schema = column_first_schema(14, vec![average]);
    assert_eq!(
        add_inputs(&schema, &["ema", "9"]),
        Some(column_and_period("close", 9).with("average", Setting::Str(String::from("ema")))),
        "`ema` is an option of the choice, so the column keeps its default"
    );
    assert_eq!(
        add_inputs(&schema, &["high", "ema"]),
        Some(column_and_period("high", 14).with("average", Setting::Str(String::from("ema")))),
        "a word no choice has names the column"
    );
}

#[test]
fn a_bare_value_no_field_takes_is_refused() {
    let schema = indicator_schema();
    assert_eq!(
        add_inputs(&schema, &["fast"]),
        None,
        "neither the period nor the switch takes `fast`"
    );
    assert_eq!(
        add_inputs(&schema, &["on", "21"]).map(|inputs| inputs.get("period").cloned()),
        Some(Some(Setting::Int(21))),
        "`on` sets the switch, and the number still finds the period after it"
    );
}
