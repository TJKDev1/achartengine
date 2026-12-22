//! Intents that open a symbol or a workspace, add a plugin or set a setting (#711).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::palette::PanePlace;
use achart_abi::settings_schema::FieldKind;
use achart_core::{NodeId, Setting, Settings};

use super::{TestIntents, node_bool_setting, qctx, sample_entry};
use crate::QueryContext;
use crate::history::{History, RowId};
use crate::query::{IntentAction, IntentRow};
use crate::rows::{
    PaletteAction, PaletteSetting, QuoteTrend, RowGroup, RowIcon, RowKind, RowOrigin,
    SettingTarget, Sources, SymbolQuote, Workspace, build_rows,
};
use crate::test_support::{add_plugin, app_cmd, field, note_schema, plugin_token_schema};

fn intent(id: &str, action: IntentAction) -> IntentRow {
    IntentRow {
        id: String::from(id),
        title: String::from(id),
        hint: String::new(),
        action,
    }
}

/// Builds rows for `intents` over `sources` and returns each surviving intent's action.
fn intent_actions(sources: &Sources<'_>, intents: Vec<IntentRow>) -> Vec<(String, PaletteAction)> {
    let history = History::new();
    let intents = TestIntents(intents);
    let ctx = QueryContext {
        intents: &intents,
        ..qctx(sources, &history, 100)
    };
    let built = build_rows(None, "zzzz", &ctx);
    built
        .rows
        .into_iter()
        .filter(|row| row.kind == RowKind::Intent)
        .map(|row| {
            assert_eq!(row.group, RowGroup::BestMatch, "an intent heads the list");
            (String::from(row.id.as_str()), row.action)
        })
        .collect()
}

fn open_symbol(id: &str, entry_id: &str, timeframe: Option<&str>) -> IntentRow {
    intent(
        id,
        IntentAction::OpenSymbol {
            plugin: String::from("ex.bin"),
            entry_id: String::from(entry_id),
            timeframe: timeframe.map(String::from),
        },
    )
}

#[test]
fn an_open_symbol_intent_names_a_timeframe_the_entry_lists() {
    let entries = vec![sample_entry("BTCUSDT", "BTC/USDT")];
    let sources = Sources {
        catalog_entries: &entries,
        ..Sources::default()
    };
    let actions = intent_actions(
        &sources,
        vec![
            open_symbol("tf", "BTCUSDT", Some("4h")),
            open_symbol("default", "BTCUSDT", None),
            open_symbol("unlisted-tf", "BTCUSDT", Some("1d")),
            open_symbol("case", "BTCUSDT", Some("4H")),
            open_symbol("unknown-entry", "ETHUSDT", None),
            intent(
                "other-source",
                IntentAction::OpenSymbol {
                    plugin: String::from("ex.other"),
                    entry_id: String::from("BTCUSDT"),
                    timeframe: None,
                },
            ),
        ],
    );
    let open = |timeframe| PaletteAction::OpenCatalogEntry {
        plugin: String::from("ex.bin"),
        entry_id: String::from("BTCUSDT"),
        timeframe,
    };
    assert_eq!(
        actions,
        vec![
            (String::from(RowId::intent("tf").as_str()), open(Some(0))),
            (String::from(RowId::intent("default").as_str()), open(None)),
        ],
        "only entries in the sources, on timeframes they list, named exactly"
    );
}

#[test]
fn an_open_workspace_intent_names_a_known_folder() {
    let workspaces = vec![Workspace {
        folder: String::from("/ws/swing"),
        name: String::from("Swing"),
        current: false,
        charts: Some(1),
        saved: None,
    }];
    let sources = Sources {
        workspaces: &workspaces,
        ..Sources::default()
    };
    let open = |id: &str, folder: &str| {
        intent(
            id,
            IntentAction::OpenWorkspace {
                folder: String::from(folder),
            },
        )
    };
    let actions = intent_actions(
        &sources,
        vec![open("known", "/ws/swing"), open("unknown", "/ws/day")],
    );
    assert_eq!(
        actions,
        vec![(
            String::from(RowId::intent("known").as_str()),
            PaletteAction::OpenWorkspace {
                folder: String::from("/ws/swing"),
            },
        )],
        "an unknown folder is dropped"
    );
}

#[test]
fn an_add_intent_fills_defaults_and_drops_bad_inputs() {
    let adds = vec![add_plugin("achart.rsi", "RSI", vec![], PanePlace::New)];
    let sources = Sources {
        add_plugins: &adds,
        ..Sources::default()
    };
    let add = |id: &str, plugin: &str, inputs: Settings| {
        intent(
            id,
            IntentAction::AddPlugin {
                plugin: String::from(plugin),
                inputs,
                place: PanePlace::New,
            },
        )
    };
    let period = |value| Settings::new().with("period", Setting::Int(value));
    let actions = intent_actions(
        &sources,
        vec![
            add("ok", "achart.rsi", period(21)),
            add("out-of-range", "achart.rsi", period(9999)),
            add(
                "style-field",
                "achart.rsi",
                Settings::new().with("colour", Setting::Str(String::from("#000000"))),
            ),
            add(
                "unknown-field",
                "achart.rsi",
                Settings::new().with("nope", Setting::Int(1)),
            ),
            add("unknown-plugin", "achart.ema", period(21)),
        ],
    );
    assert_eq!(
        actions,
        vec![(
            String::from(RowId::intent("ok").as_str()),
            PaletteAction::AddPlugin {
                plugin: String::from("achart.rsi"),
                inputs: period(21).with("smooth", Setting::Bool(false)),
                place: PanePlace::New,
            },
        )],
        "only input fields, in range, of a plugin in the sources"
    );
}

fn app_and_node_settings() -> Vec<PaletteSetting> {
    vec![
        node_bool_setting(3, "SMA", "achart.sma"),
        PaletteSetting {
            target: SettingTarget::App,
            group_label: String::from("Chart"),
            field: field("theme", "Theme", FieldKind::Bool { default: false }),
            current: Setting::Bool(false),
        },
    ]
}

#[test]
fn a_set_setting_intent_targets_the_app_or_a_node_and_checks_the_value() {
    let settings = app_and_node_settings();
    let sources = Sources {
        settings: &settings,
        ..Sources::default()
    };
    let set = |id: &str, node: Option<NodeId>, name: &str, value: Setting| {
        intent(
            id,
            IntentAction::SetSetting {
                node,
                field: String::from(name),
                value,
            },
        )
    };
    let node = Some(NodeId::from_index(3));
    let actions = intent_actions(
        &sources,
        vec![
            set("app", None, "theme", Setting::Bool(true)),
            set("node", node, "enabled", Setting::Bool(false)),
            set("wrong-type", None, "theme", Setting::Int(1)),
            set("app-field-on-node", node, "theme", Setting::Bool(true)),
            set("node-field-on-app", None, "enabled", Setting::Bool(true)),
            set(
                "other-node",
                Some(NodeId::from_index(4)),
                "enabled",
                Setting::Bool(true),
            ),
        ],
    );
    assert_eq!(
        actions,
        vec![
            (
                String::from(RowId::intent("app").as_str()),
                PaletteAction::SetAppSetting {
                    field: String::from("theme"),
                    value: Setting::Bool(true),
                },
            ),
            (
                String::from(RowId::intent("node").as_str()),
                PaletteAction::SetNodeSetting {
                    node: NodeId::from_index(3),
                    field: String::from("enabled"),
                    value: Setting::Bool(false),
                },
            ),
        ],
        "only a setting of that target, with a value its field takes"
    );
}

#[test]
fn an_add_intent_fits_the_arguments_cap() {
    let mut note = add_plugin("app.note", "Note", vec![], PanePlace::Price);
    note.schema = note_schema();
    let adds = vec![note];
    let sources = Sources {
        add_plugins: &adds,
        ..Sources::default()
    };
    let add = |id: &str, bytes: usize| {
        intent(
            id,
            IntentAction::AddPlugin {
                plugin: String::from("app.note"),
                inputs: Settings::new().with("note", Setting::Str("n".repeat(bytes))),
                place: PanePlace::Price,
            },
        )
    };
    let ids: Vec<String> = intent_actions(&sources, vec![add("fits", 1015), add("over", 1016)])
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(
        ids,
        vec![String::from("intent:fits")],
        "1,024 bytes fit, 1,025 don't"
    );
}

#[test]
fn intents_accept_a_plugins_own_colour_tokens() {
    let mut lines = add_plugin("ex.lines", "Lines", vec![], PanePlace::Price);
    lines.schema = plugin_token_schema("ex.lines");
    let adds = vec![lines];
    let mut node_colour = node_bool_setting(3, "Lines", "ex.lines");
    node_colour.field = field(
        "colour",
        "Colour",
        FieldKind::Colour {
            default: String::from("{plugin/ex.lines/accent}"),
        },
    );
    let settings = vec![node_colour];
    let sources = Sources {
        add_plugins: &adds,
        settings: &settings,
        ..Sources::default()
    };
    let token = |plugin: &str| Setting::Str(alloc::format!("{{plugin/{plugin}/accent}}"));
    let add = |id: &str, plugin: &str| {
        intent(
            id,
            IntentAction::AddPlugin {
                plugin: String::from("ex.lines"),
                inputs: Settings::new().with("colour", token(plugin)),
                place: PanePlace::Price,
            },
        )
    };
    let set = |id: &str, plugin: &str| {
        intent(
            id,
            IntentAction::SetSetting {
                node: Some(NodeId::from_index(3)),
                field: String::from("colour"),
                value: token(plugin),
            },
        )
    };
    let ids: Vec<String> = intent_actions(
        &sources,
        vec![
            add("add-own", "ex.lines"),
            add("add-other", "ex.other"),
            set("set-own", "ex.lines"),
            set("set-other", "ex.other"),
        ],
    )
    .into_iter()
    .map(|(id, _)| id)
    .collect();
    assert_eq!(
        ids,
        vec![
            String::from("intent:add-own"),
            String::from("intent:set-own")
        ],
        "a plugin's own tokens pass, another plugin's don't"
    );
}

#[test]
fn a_command_intent_shows_the_commands_shortcut() {
    let mut command = app_cmd("app.alert", "Add alert");
    command.shortcut = Some(String::from("Alt A"));
    let commands = vec![command];
    let sources = Sources {
        app_commands: &commands,
        ..Sources::default()
    };
    let history = History::new();
    let intents = TestIntents(vec![intent(
        "alert",
        IntentAction::RunAppCommand {
            command: String::from("app.alert"),
            arguments: None,
        },
    )]);
    let ctx = QueryContext {
        intents: &intents,
        ..qctx(&sources, &history, 100)
    };
    let built = build_rows(None, "zzzz", &ctx);
    assert_eq!(
        built.rows.first().and_then(|row| row.shortcut.as_deref()),
        Some("Alt A"),
        "the intent's row shows the command's keys"
    );
}

#[test]
fn a_symbol_row_an_intent_repeats_is_left_out() {
    let entries = vec![sample_entry("BTC/USD", "BTC/USD")];
    let app_commands = vec![app_cmd("btc", "BTC/USD 4h")];
    let sources = Sources {
        catalog_entries: &entries,
        app_commands: &app_commands,
        ..Sources::default()
    };
    let kinds = |intent: IntentRow| -> Vec<RowKind> {
        let history = History::new();
        let intents = TestIntents(vec![intent]);
        let ctx = QueryContext {
            intents: &intents,
            ..qctx(&sources, &history, 100)
        };
        let built = build_rows(None, "btc/usd 4h", &ctx);
        built.rows.iter().map(|row| row.kind).collect()
    };
    let same = kinds(open_symbol("open", "BTC/USD", Some("4h")));
    assert_eq!(
        same,
        [RowKind::Intent, RowKind::Command],
        "the symbol row is left out, because the intent also opens BTC/USD on 4h"
    );
    let default_timeframe = kinds(open_symbol("open", "BTC/USD", None));
    assert!(
        default_timeframe.contains(&RowKind::Symbol),
        "the symbol row stays, because it opens another timeframe than the intent: \
         {default_timeframe:?}"
    );
    let command = kinds(intent(
        "run",
        IntentAction::RunAppCommand {
            command: String::from("btc"),
            arguments: None,
        },
    ));
    assert!(
        command.contains(&RowKind::Command),
        "only symbol rows are left out: {command:?}"
    );
}

#[test]
fn an_intent_that_opens_a_symbol_shows_its_price_and_source() {
    let entries = vec![sample_entry("BTC/USD", "BTC/USD")];
    let quotes = vec![SymbolQuote {
        plugin_id: String::from("ex.bin"),
        entry_id: String::from("BTC/USD"),
        price: String::from("97 512.40"),
        change: String::from("+1.92%"),
        trend: QuoteTrend::Up,
    }];
    let sources = Sources {
        catalog_entries: &entries,
        quotes: &quotes,
        ..Sources::default()
    };
    let history = History::new();
    let intents = TestIntents(vec![open_symbol("open", "BTC/USD", Some("4h"))]);
    let ctx = QueryContext {
        intents: &intents,
        ..qctx(&sources, &history, 100)
    };
    let built = build_rows(None, "btc/usd 4h", &ctx);
    let [row] = built.rows.as_slice() else {
        panic!("the intent's row alone: {:?}", built.rows);
    };
    assert_eq!(row.quote.as_ref(), quotes.first(), "the entry's price");
    assert_eq!(row.icon, RowIcon::Symbol, "a symbol's icon");
    assert!(
        matches!(&row.origin, RowOrigin::Plugin { id, .. } if id == "ex.bin"),
        "the entry's source: {:?}",
        row.origin
    );
}
