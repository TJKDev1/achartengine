use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::catalog::{Entry, EntryKind, Problem, TimeUnit, Timeframe};
use achart_abi::commands::{Command, CommandFlags};
use achart_abi::manifest::{Orders, Permission};
use achart_abi::palette::{PanePlace, Row as ProviderRow, RowAction, Scope};
use achart_abi::settings_schema::{FieldKind, Group, GroupRole};
use achart_core::{Licence, LicenceRule, NodeId, Setting, Settings, Timestamp};

use super::*;
use crate::history::{History, RowId};
use crate::query::{IntentContext, IntentRow, Intents, NoIntents};
use crate::routing::{AskSharing, ChartSnapshot};
use crate::test_support::{
    add_plugin, app_cmd, ask_provider, command_with, field, indicator_schema, manifest_with,
    price_dataset,
};

#[derive(Debug)]
struct TestIntents(Vec<IntentRow>);

impl Intents for TestIntents {
    fn parse(&self, _context: IntentContext<'_>) -> Vec<IntentRow> {
        self.0.clone()
    }
}

fn qctx<'a>(sources: &'a Sources<'a>, history: &'a History, now: i64) -> QueryContext<'a> {
    QueryContext {
        sources,
        intents: &NoIntents,
        history,
        now: Timestamp(now),
    }
}

fn sample_entry(id: &str, sym: &str) -> CatalogEntry {
    CatalogEntry {
        plugin_id: String::from("ex.bin"),
        plugin_name: String::from("Binance"),
        manifest: manifest_with(
            "ex.bin",
            vec![Permission::Net(vec![String::from("bin.com")])],
        ),
        bundled: false,
        installed_at: Timestamp(100),
        entry: Entry {
            id: String::from(id),
            title: String::from(sym),
            detail: String::from("Spot"),
            kind: EntryKind::Symbol(String::from(sym)),
            settings: Settings::new(),
            timeframes: vec![Timeframe {
                count: 4,
                unit: TimeUnit::Hours,
                settings: Settings::new(),
            }],
        },
    }
}

fn search_provider(
    id: &str,
    name: &str,
    perms: Vec<Permission>,
    ts: i64,
    status: ProviderStatus,
) -> SearchProvider {
    SearchProvider {
        plugin_id: String::from(id),
        name: String::from(name),
        manifest: manifest_with(id, perms),
        bundled: false,
        installed_at: Timestamp(ts),
        commands: Vec::new(),
        search_as_you_type: false,
        status,
    }
}

fn scanner_provider() -> SearchProvider {
    let rows = vec![
        ProviderRow {
            id: String::from("r-sym"),
            title: String::from("BTC perp"),
            hint: String::from("Perp"),
            action: RowAction::Symbol(String::from("BTC-PERP")),
        },
        ProviderRow {
            id: String::from("r-cmd"),
            title: String::from("Run scan"),
            hint: String::new(),
            action: RowAction::Command {
                command: String::from("scan.run"),
                arguments: None,
            },
        },
        ProviderRow {
            id: String::from("r-bad"),
            title: String::from("Foreign cmd"),
            hint: String::new(),
            action: RowAction::Command {
                command: String::from("other.cmd"),
                arguments: None,
            },
        },
    ];
    let mut scan = search_provider(
        "local.scan",
        "Scanner",
        vec![Permission::Storage],
        10,
        ProviderStatus::Ready(rows),
    );
    scan.commands = vec![Command::new("scan.run", "Scan Market")];
    scan
}

fn sample_tail_providers() -> Vec<SearchProvider> {
    let idle = search_provider(
        "net.idle",
        "WebLookup",
        vec![Permission::UserHosts],
        20,
        ProviderStatus::Idle,
    );
    let mut denied = search_provider(
        "net.denied",
        "DeniedNet",
        vec![Permission::Net(vec![String::from("x.com")])],
        30,
        ProviderStatus::Problem {
            problem: Problem::Denied,
            message: String::from("Network off"),
        },
    );
    denied.search_as_you_type = true;
    let failed = search_provider(
        "net.failed",
        "Flaky",
        vec![Permission::Orders(Orders::Live)],
        40,
        ProviderStatus::Problem {
            problem: Problem::Unavailable,
            message: String::from("Timeout"),
        },
    );
    vec![scanner_provider(), idle, denied, failed]
}

fn plug_cmd(plugin_id: &str, cmd_id: &str, title: &str, perms: Vec<Permission>) -> PluginCommand {
    PluginCommand {
        plugin_id: String::from(plugin_id),
        plugin_name: String::from(plugin_id),
        manifest: manifest_with(plugin_id, perms),
        bundled: false,
        installed_at: Timestamp(1),
        command: command_with(cmd_id, title, CommandFlags::default()),
        shortcut: None,
    }
}

fn style_only_plugin() -> AddPlugin {
    let mut p = add_plugin("p.style_only", "StyleOnly", vec![], PanePlace::Price);
    p.schema = SettingsSchema {
        version: 1,
        groups: vec![Group {
            label: String::from("Style"),
            role: GroupRole::Style,
            fields: vec![field(
                "c",
                "C",
                FieldKind::Colour {
                    default: String::from("#112233"),
                },
            )],
        }],
        presets: vec![],
        steps: vec![],
    };
    p
}

#[test]
fn empty_query_lists_recent_excluding_sensitive_and_never_sets_default_enter() {
    let sens = CommandFlags {
        sensitive: true,
        ..CommandFlags::default()
    };
    let app_cmds = vec![
        AppCommand {
            shortcut: Some(String::from("Cmd+0")),
            ..app_cmd("view.reset", "Reset View")
        },
        AppCommand {
            command: command_with("broker.flatten", "Flatten", sens),
            shortcut: None,
            toggled_on: None,
        },
    ];
    let ws = vec![Workspace {
        folder: String::from("/home/swing"),
        name: String::from("Swing"),
    }];
    let settings = vec![PaletteSetting {
        target: SettingTarget::App,
        group_label: String::from("Appearance"),
        field: field("crosshair", "Crosshair", FieldKind::Bool { default: true }),
        current: Setting::Bool(true),
    }];
    let mut history = History::new();
    let t = 1_000_000_000;
    let ids = [
        (RowId::app_command("view.reset"), false, t),
        (RowId::workspace("/home/swing"), false, t + 10),
        (RowId::app_setting("crosshair"), false, t + 20),
    ];
    for (id, sens_flag, ts) in ids {
        assert!(history.record(&id, sens_flag, Timestamp(ts)), "rec");
    }
    let flat = RowId::app_command("broker.flatten");
    assert!(!history.record(&flat, true, Timestamp(t + 30)), "sens");

    let sources = Sources {
        app_commands: &app_cmds,
        settings: &settings,
        workspaces: &ws,
        ..Sources::default()
    };
    let ctx = qctx(&sources, &history, t + 50);
    let built = build_rows(None, "", &ctx);
    assert_eq!(built.default_enter, None, "no default Enter");
    assert_eq!(built.rows.len(), 3, "three recent rows");
    let recent_only = built
        .rows
        .iter()
        .all(|r| r.group == RowGroup::Recent && !r.can_be_default);
    assert!(recent_only, "Recent group only");
    let cmd_len = build_rows(Some(Scope::Commands), "", &ctx).rows.len();
    let ws_len = build_rows(Some(Scope::Workspaces), "", &ctx).rows.len();
    assert_eq!((cmd_len, ws_len), (1, 1), "scoped empty hides sensitive");
}

#[test]
fn intents_win_default_enter_when_valid_and_drop_invalid_or_sensitive() {
    let sens = CommandFlags {
        sensitive: true,
        ..CommandFlags::default()
    };
    let app_cmds = vec![
        AppCommand {
            command: command_with("alerts.create", "Create Alert", CommandFlags::default())
                .with_parameters(indicator_schema()),
            shortcut: None,
            toggled_on: None,
        },
        AppCommand {
            command: command_with("broker.flatten", "Flatten", sens),
            shortcut: None,
            toggled_on: None,
        },
    ];
    let mk = |id, title, cmd, args| IntentRow {
        id: String::from(id),
        title: String::from(title),
        hint: String::new(),
        command: String::from(cmd),
        arguments: args,
    };
    let ok_args = Some(Settings::new().with("period", Setting::Int(21)));
    let bad_args = Some(Settings::new().with("period", Setting::Int(9999)));
    let intents = TestIntents(vec![
        mk("ok", "Alert BTC 100k", "alerts.create", ok_args),
        mk("bad-cmd", "Unknown", "does.not.exist", None),
        mk("bad-args", "Bad", "alerts.create", bad_args),
        mk("sens", "Sneaky", "broker.flatten", None),
        mk("", "No ID", "alerts.create", None),
        mk("no-title", "", "alerts.create", None),
    ]);
    let sources = Sources {
        app_commands: &app_cmds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = QueryContext {
        intents: &intents,
        ..qctx(&sources, &history, 100)
    };
    let built = build_rows(None, "alert btc 100k", &ctx);
    assert_eq!(built.default_enter, Some(0), "valid intent wins default");
    assert_eq!(
        built.rows.len(),
        1,
        "invalid/sensitive/blank intents dropped"
    );
    assert_eq!(built.rows[0].group, RowGroup::BestMatch, "BestMatch group");

    let sens_only = build_rows(None, "flatten", &qctx(&sources, &history, 100));
    assert_eq!(sens_only.rows.len(), 1, "prefix matches sensitive command");
    assert!(
        sens_only.rows[0].sensitive && sens_only.default_enter.is_none(),
        "never default"
    );
}

fn blocked_chart_snapshot() -> ChartSnapshot {
    let lic = Licence {
        export: LicenceRule::Forbidden,
        redistribute: LicenceRule::Allowed,
    };
    ChartSnapshot {
        symbol: String::from("AAPL"),
        timeframe: String::from("1d"),
        visible: None,
        nodes: vec![],
        rows: Some(price_dataset(5, lic)),
    }
}

#[test]
fn fixed_tail_orders_providers_ask_and_trust_and_checks_actions() {
    let search_providers = sample_tail_providers();
    let ask_providers = vec![ask_provider(
        "ai.helper",
        "Analysis",
        vec![Permission::UserHosts],
        AskSharing::ChartAndPrices,
    )];
    let trust_notices = vec![TrustNotice {
        plugin_id: String::from("bundled.core"),
        plugin_name: String::from("Core"),
        bundled: true,
        installed_at: Timestamp(5),
        reason: String::from("Notice"),
    }];
    let blocked = blocked_chart_snapshot();
    let sources = Sources {
        search_providers: &search_providers,
        ask_providers: &ask_providers,
        trust_notices: &trust_notices,
        chart_snapshot: Some(&blocked),
        ..Sources::default()
    };
    let history = History::new();
    let built = build_rows(None, "btc", &qctx(&sources, &history, 100));
    assert_eq!(built.default_enter, None, "tail never default Enter");
    let expected_sent = vec![(String::from("net.denied"), String::from("DeniedNet"))];
    assert_eq!(built.sent_to, expected_sent, "sent_to");
    let kinds: Vec<RowKind> = built.rows.iter().map(|r| r.kind).collect();
    let expected = vec![
        RowKind::Provider,
        RowKind::Provider,
        RowKind::ProviderSearch,
        RowKind::ProviderProblem,
        RowKind::Ask,
        RowKind::Trust,
        RowKind::Trust,
    ];
    assert_eq!(kinds, expected, "fixed tail order");
    assert!(
        built
            .rows
            .iter()
            .all(|r| r.group.is_tail() && !r.can_be_default),
        "tail"
    );
    assert!(
        built.rows[4].hint.contains("prices blocked by licence"),
        "lic"
    );
    let review = PaletteAction::ReviewPlugin {
        plugin: String::from("net.denied"),
    };
    assert_eq!(
        (&built.rows[5].action, &built.rows[6].action),
        (&PaletteAction::NoOp, &review),
        "trust"
    );
}

#[test]
fn provider_rows_filter_by_scope_and_group_headings_show_ids_on_request() {
    let search_providers = sample_tail_providers();
    let sources = Sources {
        search_providers: &search_providers,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let titles = |scope, query| -> Vec<String> {
        build_rows(scope, query, &ctx)
            .rows
            .into_iter()
            .filter(|r| r.kind == RowKind::Provider)
            .map(|r| r.title)
            .collect()
    };
    assert_eq!(
        titles(Some(Scope::Symbols), "btc"),
        vec!["BTC perp"],
        "`@` symbol only"
    );
    assert_eq!(
        titles(Some(Scope::Commands), "btc"),
        vec!["Run scan"],
        "`>` command only"
    );
    assert!(
        titles(Some(Scope::Settings), "btc").is_empty(),
        "`#` drops providers"
    );
    let no_prov = |b: BuiltRows| {
        b.rows
            .iter()
            .all(|r| r.kind != RowKind::Provider && r.kind != RowKind::ProviderProblem)
    };
    assert!(
        no_prov(build_rows(None, "", &ctx)),
        "empty query runs no search providers"
    );
    assert!(
        no_prov(build_rows(Some(Scope::Ask), "btc", &ctx)),
        "`!` runs no search providers"
    );

    let group = RowGroup::Provider {
        plugin_id: String::from("local.scan"),
        plugin_name: String::from("Scanner"),
    };
    assert_eq!(group.heading(false), "Scanner", "default heading");
    assert_eq!(
        group.heading(true),
        "Scanner (local.scan)",
        "heading with id"
    );
}

#[test]
fn builds_symbol_timeframe_and_add_input_rows() {
    let entries = vec![sample_entry("BTCUSDT", "BTC/USDT")];
    let mut rsi = add_plugin("achart.rsi", "RSI", vec![], PanePlace::New);
    rsi.aliases = vec![String::from("rsi")];
    let adds = vec![rsi];
    let sources = Sources {
        catalog_entries: &entries,
        add_plugins: &adds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);

    let sym = build_rows(None, "btc 4h", &ctx);
    assert_eq!(sym.default_enter, Some(0), "symbol+tf default Enter");
    assert_eq!(
        sym.rows[0].action,
        PaletteAction::OpenCatalogEntry {
            plugin: String::from("ex.bin"),
            entry_id: String::from("BTCUSDT"),
            timeframe: Some(0),
        },
        "symbol+tf sets timeframe index"
    );
    let add = build_rows(None, "rsi 21 price pane", &ctx);
    assert!(
        add.rows[0].hint.contains("period=21"),
        "Add hint shows formatted args"
    );
    assert!(
        matches!(
            add.rows[0].action,
            PaletteAction::AddPlugin {
                place: PanePlace::Price,
                ..
            }
        ),
        "add action"
    );
    assert!(
        matches!(
            build_rows(Some(Scope::Add), "rsi", &ctx).rows[0].action,
            PaletteAction::OpenAddForm { .. }
        ),
        "bare opens form"
    );
    assert!(
        !RowGroup::Commands.is_tail() && !RowGroup::Recent.is_tail(),
        "main not tail"
    );
    assert_eq!(
        sym.index_of(&RowId::catalog_entry("ex.bin", "BTCUSDT")),
        Some(0),
        "index_of 0"
    );
    assert_eq!(
        sym.index_of(&RowId::app_command("none")),
        None,
        "index_of None"
    );
}

#[test]
fn builds_setting_value_and_open_in_form_rows() {
    let settings = vec![PaletteSetting {
        target: SettingTarget::Node {
            node: NodeId::from_index(3),
            node_name: String::from("SMA"),
            plugin_id: String::from("achart.sma"),
        },
        group_label: String::from("Inputs"),
        field: field(
            "period",
            "Period",
            FieldKind::Int {
                default: 14,
                min: 1,
                max: 500,
                step: 1,
                slider: None,
                unit: String::new(),
            },
        ),
        current: Setting::Int(14),
    }];
    let sources = Sources {
        settings: &settings,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);

    let set = build_rows(Some(Scope::Settings), "period 30", &ctx);
    let expected = PaletteAction::SetNodeSetting {
        node: NodeId::from_index(3),
        field: String::from("period"),
        value: Setting::Int(30),
    };
    assert_eq!(set.rows[0].action, expected, "setting sets node value");
    let bare = build_rows(Some(Scope::Settings), "period", &ctx);
    assert!(
        matches!(bare.rows[0].action, PaletteAction::OpenSettingInForm { .. }),
        "bare opens form"
    );
}

#[test]
fn recent_resolves_all_sources_with_exact_id_matches() {
    let app_cmds = vec![app_cmd("a.one", "One"), app_cmd("a.two", "Two")];
    let plug_cmds = vec![
        plug_cmd("p.a", "c1", "Plug One", vec![]),
        plug_cmd(
            "p.b",
            "c2",
            "Plug Live",
            vec![Permission::Orders(Orders::Live)],
        ),
    ];
    let entries = vec![
        sample_entry("BTC", "BTC/USDT"),
        sample_entry("ETH", "ETH/USDT"),
    ];
    let adds = vec![
        add_plugin("p.ind1", "Ind1", vec![], PanePlace::New),
        style_only_plugin(),
    ];
    let mut history = History::new();
    let ids = [
        RowId::app_command("a.two"),
        RowId::plugin_command("p.a", "c1"),
        RowId::catalog_entry("ex.bin", "ETH"),
        RowId::add_plugin("p.style_only"),
    ];
    for (i, id) in ids.iter().enumerate() {
        assert!(
            history.record(id, false, Timestamp(100 + i64::try_from(i).unwrap_or(0))),
            "rec"
        );
    }
    let sources = Sources {
        app_commands: &app_cmds,
        plugin_commands: &plug_cmds,
        catalog_entries: &entries,
        add_plugins: &adds,
        ..Sources::default()
    };
    let recent = build_rows(None, "", &qctx(&sources, &history, 200));
    assert_eq!(recent.rows.len(), 4, "recent resolves 4 sources");
    let pc = RowId::plugin_command("p.a", "c1");
    assert_eq!(recent.index_of(&pc), Some(2), "exact plugin cmd");
    let eth = RowId::catalog_entry("ex.bin", "ETH");
    let btc = RowId::catalog_entry("ex.bin", "BTC");
    assert!(
        recent.index_of(&eth).is_some() && recent.index_of(&btc).is_none(),
        "ETH only"
    );
    let st = RowId::add_plugin("p.style_only");
    let ind = RowId::add_plugin("p.ind1");
    assert!(
        recent.index_of(&st).is_some() && recent.index_of(&ind).is_none(),
        "style_only"
    );
}

#[test]
fn scoped_empty_queries_and_style_only_add_and_plugin_sensitivity() {
    let live = vec![Permission::Orders(Orders::Live)];
    let plug_cmds = vec![
        plug_cmd("p.a", "c1", "Plug One", vec![]),
        plug_cmd("p.b", "c2", "Plug Live", live),
    ];
    let entries = vec![
        sample_entry("BTC", "BTC/USDT"),
        sample_entry("ETH", "ETH/USDT"),
    ];
    let adds = vec![
        add_plugin("p.ind1", "Ind1", vec![], PanePlace::New),
        style_only_plugin(),
    ];
    let settings = vec![PaletteSetting {
        target: SettingTarget::App,
        group_label: String::from("App"),
        field: field("crosshair", "Crosshair", FieldKind::Bool { default: true }),
        current: Setting::Bool(true),
    }];
    let ws = vec![Workspace {
        folder: String::from("/w/alpha"),
        name: String::from("AlphaWS"),
    }];
    let sources = Sources {
        plugin_commands: &plug_cmds,
        catalog_entries: &entries,
        add_plugins: &adds,
        settings: &settings,
        workspaces: &ws,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 200);
    let count = |s, q| build_rows(Some(s), q, &ctx).rows.len();
    assert_eq!(count(Scope::Symbols, ""), 2, "empty @");
    assert_eq!(count(Scope::Add, ""), 2, "empty +");
    assert_eq!(count(Scope::Settings, ""), 1, "empty #");
    assert_eq!(count(Scope::Workspaces, "alpha"), 1, "ws match");
    let direct = build_rows(Some(Scope::Add), "styleonly", &ctx);
    assert!(
        matches!(direct.rows[0].action, PaletteAction::AddPlugin { .. }),
        "direct add"
    );
    let ok = build_rows(Some(Scope::Commands), "plug one", &ctx).default_enter;
    let sens = build_rows(Some(Scope::Commands), "plug live", &ctx).default_enter;
    assert!(
        ok.is_some() && sens.is_none(),
        "sensitive plugin cmd never default"
    );
}

#[test]
fn alias_demotion_frecency_and_catalog_detail_matching() {
    let app_cmds = vec![
        app_cmd("cmd.alpha", "Alpha"),
        app_cmd("cmd.alpine", "Alpha"),
    ];
    let mut shady = plug_cmd("shady.plug", "shady.go", "Shady Go", vec![]);
    shady.command = shady.command.with_aliases(vec![String::from("btc")]);
    let plug_cmds = vec![shady];
    let entries = vec![sample_entry("BTCUSDT", "BTC/USDT")];
    let mut history = History::new();
    assert!(
        history.record(&RowId::app_command("cmd.alpine"), false, Timestamp(100)),
        "boost"
    );
    let sources = Sources {
        app_commands: &app_cmds,
        plugin_commands: &plug_cmds,
        catalog_entries: &entries,
        ..Sources::default()
    };
    let ctx = qctx(&sources, &history, 100);

    let tied = build_rows(Some(Scope::Commands), "alpha", &ctx);
    assert_eq!(
        tied.rows[0].id,
        RowId::app_command("cmd.alpine"),
        "frecency breaks tie"
    );
    let btc = build_rows(None, "btc", &ctx);
    assert_eq!(
        btc.rows[0].id,
        RowId::catalog_entry("ex.bin", "BTCUSDT"),
        "symbol beats alias"
    );
    assert_eq!(
        build_rows(Some(Scope::Symbols), "spot", &ctx).rows.len(),
        1,
        "detail matches"
    );
}

#[test]
fn local_idle_sensitive_provider_and_ask_scope_tail_rules() {
    let sens_cmd = Command::new("sens.go", "Danger Act").with_flags(CommandFlags {
        sensitive: true,
        ..CommandFlags::default()
    });
    let mut idle = search_provider("local.idle", "LocalIdle", vec![], 5, ProviderStatus::Idle);
    idle.commands = vec![sens_cmd.clone()];
    let mut sens = search_provider(
        "local.sens",
        "LocalSens",
        vec![],
        6,
        ProviderStatus::Ready(vec![ProviderRow {
            id: String::from("r1"),
            title: String::from("Danger Act"),
            hint: String::new(),
            action: RowAction::Command {
                command: String::from("sens.go"),
                arguments: None,
            },
        }]),
    );
    sens.commands = vec![sens_cmd];
    let search_providers = vec![idle, sens];
    let asks = vec![ask_provider("ai.a", "AI", vec![], AskSharing::QuestionOnly)];
    let sources = Sources {
        search_providers: &search_providers,
        ask_providers: &asks,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);

    let btc = build_rows(None, "btc", &ctx);
    let r1 = RowId::provider("local.sens", "r1");
    assert!(
        btc.rows.iter().all(|r| r.kind != RowKind::ProviderSearch),
        "no manual"
    );
    assert!(btc.rows.iter().all(|r| r.id != r1), "sens filtered");
    let danger = build_rows(Some(Scope::Commands), "danger", &ctx);
    assert!(danger.rows.iter().any(|r| r.id == r1), "sens kept");
    let empty = build_rows(None, "", &ctx);
    assert!(
        empty.rows.iter().all(|r| r.kind != RowKind::Ask),
        "empty no Ask"
    );
    assert_eq!(
        build_rows(Some(Scope::Ask), "", &ctx).rows.len(),
        1,
        "empty `!`"
    );
    assert_eq!(
        build_rows(Some(Scope::Ask), "danger", &ctx).rows.len(),
        1,
        "`!`"
    );
}
