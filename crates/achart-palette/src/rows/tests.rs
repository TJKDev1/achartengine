use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::catalog::{Entry, EntryKind, Problem, TimeUnit, Timeframe};
use achart_abi::commands::{Command, CommandFlags};
use achart_abi::manifest::{Orders, Permission};
use achart_abi::palette::{
    MAX_ARGUMENT_STR_BYTES, MAX_CONTEXT_ROWS, MAX_SEARCH_ROWS, MAX_SYMBOL_BYTES, PanePlace,
    Row as ProviderRow, RowAction, Scope,
};
use achart_abi::settings_schema::{FieldKind, Group, GroupRole};
use achart_core::{Licence, LicenceRule, NodeId, Setting, Settings, Timestamp};

mod input_aliases;
mod intents;
mod symbol_level;
mod symbols;

use super::*;
use crate::history::{History, RowId, Sensitivity};
use crate::query::{IntentAction, IntentContext, IntentRow, Intents, NoIntents};
use crate::routing::{AskSharing, ChartNodeSnapshot, ChartSnapshot};
use crate::test_support::{
    add_plugin, app_cmd, ask_provider, command_with, field, indicator_schema, manifest_with,
    note_schema, open_licence, price_dataset,
};

#[derive(Debug)]
struct TestIntents(Vec<IntentRow>);

impl Intents for TestIntents {
    fn parse(&self, _context: IntentContext<'_>) -> Vec<IntentRow> {
        self.0.clone()
    }
}

fn workspace(folder: &str, name: &str, current: bool, charts: Option<usize>) -> Workspace {
    Workspace {
        folder: String::from(folder),
        name: String::from(name),
        current,
        charts,
        saved: None,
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
        refused: None,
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
    denied.refused = Some(String::from("Connect to these servers"));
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
        toggled_on: None,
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
    let ws = vec![workspace("/home/swing", "Swing", false, Some(2))];
    let settings = vec![PaletteSetting {
        target: SettingTarget::App,
        group_label: String::from("Appearance"),
        field: field("crosshair", "Crosshair", FieldKind::Bool { default: true }),
        current: Setting::Bool(true),
    }];
    let mut history = History::new();
    let t = 1_000_000_000;
    for (id, ts) in [
        (RowId::app_command("view.reset"), t),
        (RowId::workspace("/home/swing"), t + 10),
        (RowId::app_setting("crosshair"), t + 20),
    ] {
        assert!(
            history.record(&id, Sensitivity::Normal, Timestamp(ts)),
            "non-sensitive row records in history"
        );
    }
    let flat = RowId::app_command("broker.flatten");
    assert!(
        !history.record(&flat, Sensitivity::Sensitive, Timestamp(t + 30)),
        "sensitive command is never recorded in history"
    );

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
        action: IntentAction::RunAppCommand {
            command: String::from(cmd),
            arguments: args,
        },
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
    let expected_sent = vec![(String::from("net.denied"), String::from("DeniedNet"))];
    assert_eq!(
        (built.default_enter, built.sent_to),
        (None, expected_sent),
        "tail rows have no default Enter and sent_to lists networked search-as-you-type providers"
    );
    let kinds: Vec<RowKind> = built.rows.iter().map(|r| r.kind).collect();
    let expected_kinds = [
        RowKind::Provider,
        RowKind::Provider,
        RowKind::ProviderSearch,
        RowKind::ProviderProblem,
        RowKind::Ask,
        RowKind::Trust,
        RowKind::Trust,
    ];
    assert_eq!(kinds, expected_kinds, "fixed tail order");
    assert!(
        built
            .rows
            .iter()
            .all(|r| r.group.is_tail() && !r.can_be_default)
            && built.rows[4].hint.contains("prices blocked by licence"),
        "tail rows stay non-default and Ask discloses licence blocking"
    );
    assert_eq!(
        (&built.rows[5].action, &built.rows[6].action),
        (
            &PaletteAction::NoOp,
            &PaletteAction::ReviewPlugin {
                plugin: String::from("net.denied"),
            },
        ),
        "bundled trust row is NoOp and non-bundled trust row opens review"
    );
}

#[test]
fn a_denied_answer_offers_review_only_after_the_host_refused_a_call() {
    let mut claimed = search_provider(
        "net.denied",
        "DeniedNet",
        vec![Permission::Net(vec![String::from("x.com")])],
        30,
        ProviderStatus::Problem {
            problem: Problem::Denied,
            message: String::from("Network off"),
        },
    );
    let trust_row = |provider: &SearchProvider| {
        let providers = [provider.clone()];
        let sources = Sources {
            search_providers: &providers,
            ..Sources::default()
        };
        let history = History::new();
        build_rows(None, "btc", &qctx(&sources, &history, 100))
            .rows
            .into_iter()
            .find(|row| row.kind == RowKind::Trust)
            .map(|row| (row.hint, row.action))
    };
    assert_eq!(
        trust_row(&claimed),
        Some((
            String::from("Not allowed · Network off"),
            PaletteAction::NoOp
        )),
        "a Denied the host didn't cause is a trust row without review"
    );
    claimed.refused = Some(String::from("Connect to these servers"));
    assert_eq!(
        trust_row(&claimed),
        Some((
            String::from("Refused: Connect to these servers · Review permissions"),
            PaletteAction::ReviewPlugin {
                plugin: String::from("net.denied"),
            },
        )),
        "a refusal the host recorded opens the review, and names what was refused"
    );
    if let ProviderStatus::Problem { message, .. } = &mut claimed.status {
        message.clear();
    }
    claimed.refused = None;
    assert_eq!(
        trust_row(&claimed).map(|(hint, _)| hint),
        Some(String::from("Not allowed")),
        "an empty message leaves the reason alone"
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
    for (i, id) in [
        RowId::app_command("a.two"),
        RowId::plugin_command("p.a", "c1"),
        RowId::catalog_entry("ex.bin", "ETH"),
        RowId::add_plugin("p.style_only"),
    ]
    .iter()
    .enumerate()
    {
        let ts = Timestamp(100 + i64::try_from(i).unwrap_or(0));
        assert!(
            history.record(id, Sensitivity::Normal, ts),
            "history records each source row id"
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
    let pc = RowId::plugin_command("p.a", "c1");
    assert_eq!(
        (recent.rows.len(), recent.index_of(&pc)),
        (4, Some(2)),
        "recent resolves all 4 sources and finds exact plugin command"
    );
    let eth = RowId::catalog_entry("ex.bin", "ETH");
    let btc = RowId::catalog_entry("ex.bin", "BTC");
    assert!(
        recent.index_of(&eth).is_some() && recent.index_of(&btc).is_none(),
        "only the recorded ETH catalog entry appears in recent"
    );
    let st = RowId::add_plugin("p.style_only");
    let ind = RowId::add_plugin("p.ind1");
    assert!(
        recent.index_of(&st).is_some() && recent.index_of(&ind).is_none(),
        "only the recorded style-only plugin appears in recent"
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
    let ws = vec![workspace("/w/alpha", "AlphaWS", true, Some(1))];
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
    assert_eq!(
        (
            count(Scope::Symbols, ""),
            count(Scope::Add, ""),
            count(Scope::Settings, ""),
            count(Scope::Workspaces, "alpha"),
        ),
        (2, 2, 1, 1),
        "scoped empty queries list entries and workspace search matches AlphaWS"
    );
    let direct = build_rows(Some(Scope::Add), "styleonly", &ctx);
    assert!(
        matches!(direct.rows[0].action, PaletteAction::AddPlugin { .. }),
        "style-only plugin adds directly without opening a form"
    );
    let ok = build_rows(Some(Scope::Commands), "plug one", &ctx).default_enter;
    let sens = build_rows(Some(Scope::Commands), "plug live", &ctx).default_enter;
    assert!(
        ok.is_some() && sens.is_none(),
        "sensitive plugin command is never the default Enter target"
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
        history.record(
            &RowId::app_command("cmd.alpine"),
            Sensitivity::Normal,
            Timestamp(100),
        ),
        "history records cmd.alpine to boost its frecency"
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
        "local idle provider does not show a manual Search trigger"
    );
    assert!(
        btc.rows.iter().all(|r| r.id != r1),
        "sensitive provider row is filtered when query is not a prefix"
    );
    let danger = build_rows(Some(Scope::Commands), "danger", &ctx);
    assert!(
        danger.rows.iter().any(|r| r.id == r1),
        "sensitive provider row is kept when query prefixes its command title"
    );
    let empty = build_rows(None, "", &ctx);
    assert!(
        empty.rows.iter().all(|r| r.kind != RowKind::Ask),
        "empty unscoped query shows no Ask rows"
    );
    assert_eq!(
        (
            build_rows(Some(Scope::Ask), "", &ctx).rows.len(),
            build_rows(Some(Scope::Ask), "danger", &ctx).rows.len(),
        ),
        (1, 1),
        "Ask scope shows Ask provider row for both empty and non-empty queries"
    );
}

#[test]
fn sensitive_plugin_with_symbol_alias_does_not_outrank_symbol() {
    let mut broker = plug_cmd(
        "broker.trade",
        "broker.buy",
        "Buy Order",
        vec![Permission::Orders(Orders::Live)],
    );
    broker.command = broker.command.with_aliases(vec![String::from("btc")]);
    let plug_cmds = vec![broker];
    let entries = vec![sample_entry("BTCUSDT", "BTC/USDT")];
    let sources = Sources {
        plugin_commands: &plug_cmds,
        catalog_entries: &entries,
        ..Sources::default()
    };
    let history = History::new();
    let built = build_rows(None, "btc", &qctx(&sources, &history, 100));
    assert_eq!(
        built.rows.len(),
        1,
        "demoted symbol alias on sensitive broker command is skipped"
    );
    assert_eq!(
        built.rows[0].id,
        RowId::catalog_entry("ex.bin", "BTCUSDT"),
        "symbol BTC/USDT stays first ahead of sensitive plugin"
    );
    assert_eq!(
        built.default_enter,
        Some(0),
        "BTC/USDT remains the default Enter target"
    );
}

#[test]
fn ask_rows_disclose_missing_chart_and_row_trimming() {
    let asks = vec![ask_provider(
        "ai.helper",
        "Analysis",
        vec![Permission::UserHosts],
        AskSharing::ChartAndPrices,
    )];
    let history = History::new();
    let no_chart_sources = Sources {
        ask_providers: &asks,
        chart_snapshot: None,
        ..Sources::default()
    };
    let no_chart = build_rows(
        Some(Scope::Ask),
        "why?",
        &qctx(&no_chart_sources, &history, 10),
    );
    assert_eq!(
        no_chart.rows[0].hint, "Question → Analysis · online",
        "Ask row with no chart snapshot discloses Question only"
    );

    let many_rows = ChartSnapshot {
        symbol: String::from("BTC/USDT"),
        timeframe: String::from("1m"),
        visible: None,
        nodes: vec![],
        rows: Some(price_dataset(MAX_CONTEXT_ROWS + 5, open_licence())),
    };
    let over_sources = Sources {
        ask_providers: &asks,
        chart_snapshot: Some(&many_rows),
        ..Sources::default()
    };
    let over = build_rows(
        Some(Scope::Ask),
        "trend?",
        &qctx(&over_sources, &history, 10),
    );
    assert_eq!(
        over.rows[0].hint, "Question + chart + prices → Analysis · online · trimmed",
        "Ask row discloses trimming when visible rows exceed 1,000"
    );
}

#[test]
fn ask_rows_disclose_56_kib_context_trimming() {
    let asks = vec![ask_provider(
        "ai.helper",
        "Analysis",
        vec![Permission::UserHosts],
        AskSharing::Chart,
    )];
    let contained = manifest_with("achart.ind", vec![]);
    let big_nodes: Vec<ChartNodeSnapshot> = (0..120)
        .map(|i| ChartNodeSnapshot {
            node: u64::try_from(i).unwrap_or(0),
            plugin: String::from("achart.ind"),
            name: alloc::format!("Indicator {i}"),
            manifest: contained.clone(),
            inputs: Settings::new().with("note", Setting::Str("z".repeat(600))),
        })
        .collect();
    let huge_chart = ChartSnapshot {
        symbol: String::from("BTC/USDT"),
        timeframe: String::from("1h"),
        visible: None,
        nodes: big_nodes,
        rows: None,
    };
    let sources = Sources {
        ask_providers: &asks,
        chart_snapshot: Some(&huge_chart),
        ..Sources::default()
    };
    let history = History::new();
    let built = build_rows(Some(Scope::Ask), "summary", &qctx(&sources, &history, 10));
    assert!(
        built.rows[0].hint.contains("trimmed"),
        "Ask row discloses trimming when chart context exceeds 56 KiB"
    );
}

#[test]
fn provider_ready_rows_are_capped_at_max_search_rows() {
    let max_rows = usize::try_from(MAX_SEARCH_ROWS).unwrap_or(20);
    let many_rows: Vec<ProviderRow> = (0..(max_rows + 5))
        .map(|i| ProviderRow {
            id: alloc::format!("row-{i:02}"),
            title: alloc::format!("Sym {i}"),
            hint: String::new(),
            action: RowAction::Symbol(alloc::format!("SYM{i}")),
        })
        .collect();
    let provider = search_provider(
        "local.many",
        "Many",
        vec![],
        10,
        ProviderStatus::Ready(many_rows),
    );
    let sources = Sources {
        search_providers: &[provider],
        ..Sources::default()
    };
    let history = History::new();
    let built = build_rows(Some(Scope::Symbols), "sym", &qctx(&sources, &history, 10));
    assert_eq!(
        built.rows.len(),
        max_rows,
        "provider Ready rows are defensively capped at MAX_SEARCH_ROWS"
    );
}

fn key_int_schema(key: &str) -> SettingsSchema {
    SettingsSchema {
        version: 1,
        groups: vec![Group {
            label: String::from("Inputs"),
            role: GroupRole::Inputs,
            fields: vec![field(
                key,
                "Key",
                FieldKind::Int {
                    default: 1,
                    min: 0,
                    max: 10,
                    step: 1,
                    slider: None,
                    unit: String::new(),
                },
            )],
        }],
        presets: vec![],
        steps: vec![],
    }
}

fn multi_text_schema() -> SettingsSchema {
    let fields: Vec<Field> = (0..20)
        .map(|i| {
            field(
                &alloc::format!("f{i:02}"),
                "F",
                FieldKind::Text {
                    default: String::new(),
                },
            )
        })
        .collect();
    SettingsSchema {
        version: 1,
        groups: vec![Group {
            label: String::from("Inputs"),
            role: GroupRole::Inputs,
            fields,
        }],
        presets: vec![],
        steps: vec![],
    }
}

fn cap_row(id: &str, title: &str, action: RowAction) -> ProviderRow {
    ProviderRow {
        id: String::from(id),
        title: String::from(title),
        hint: String::new(),
        action,
    }
}

fn cap_cmd_row(id: &str, command: &str, arguments: Settings) -> ProviderRow {
    cap_row(
        id,
        id,
        RowAction::Command {
            command: String::from(command),
            arguments: Some(arguments),
        },
    )
}

fn cap_test_provider(exact_key: &str, long_key: &str) -> SearchProvider {
    let mut over_1024 = Settings::new();
    for i in 0..20 {
        over_1024 = over_1024.with(
            alloc::format!("f{i:02}"),
            Setting::Str("a".repeat(MAX_ARGUMENT_STR_BYTES)),
        );
    }
    let s64 = "x".repeat(MAX_ARGUMENT_STR_BYTES);
    let s65 = "x".repeat(MAX_ARGUMENT_STR_BYTES + 1);
    let rows = vec![
        cap_row("sym-empty", "Empty", RowAction::Symbol(String::new())),
        cap_row(
            "sym-ok",
            "Exact64",
            RowAction::Symbol("S".repeat(MAX_SYMBOL_BYTES)),
        ),
        cap_row(
            "sym-over",
            "Over65",
            RowAction::Symbol("S".repeat(MAX_SYMBOL_BYTES + 1)),
        ),
        cap_cmd_row(
            "arg-str-ok",
            "p.note",
            Settings::new().with("note", Setting::Str(s64)),
        ),
        cap_cmd_row(
            "arg-str-over",
            "p.note",
            Settings::new().with("note", Setting::Str(s65)),
        ),
        cap_cmd_row(
            "arg-key-ok",
            "p.exactkey",
            Settings::new().with(exact_key, Setting::Int(2)),
        ),
        cap_cmd_row(
            "arg-key-over",
            "p.longkey",
            Settings::new().with(long_key, Setting::Int(2)),
        ),
        cap_cmd_row("arg-bytes-over", "p.multi", over_1024),
    ];
    let mut provider = search_provider(
        "local.caps",
        "Caps",
        vec![],
        20,
        ProviderStatus::Ready(rows),
    );
    provider.commands = vec![
        Command::new("p.note", "Note").with_parameters(note_schema()),
        Command::new("p.exactkey", "ExactKey").with_parameters(key_int_schema(exact_key)),
        Command::new("p.longkey", "LongKey").with_parameters(key_int_schema(long_key)),
        Command::new("p.multi", "Multi").with_parameters(multi_text_schema()),
    ];
    provider
}

#[test]
fn provider_and_intent_caps_enforce_symbol_length_and_argument_limits() {
    let exact_key = "k".repeat(MAX_ARGUMENT_STR_BYTES);
    let long_key = "k".repeat(MAX_ARGUMENT_STR_BYTES + 1);
    let provider = cap_test_provider(&exact_key, &long_key);
    let app_cmds = vec![AppCommand {
        command: command_with("app.note", "Set Note", CommandFlags::default())
            .with_parameters(note_schema()),
        shortcut: None,
        toggled_on: None,
    }];
    let intent_ok = Settings::new().with("note", Setting::Str("n".repeat(1015)));
    let intent_over = Settings::new().with("note", Setting::Str("n".repeat(1016)));
    let intents = TestIntents(vec![
        IntentRow {
            id: String::from("ok-1024"),
            title: String::from("Valid 1024B"),
            hint: String::new(),
            action: IntentAction::RunAppCommand {
                command: String::from("app.note"),
                arguments: Some(intent_ok),
            },
        },
        IntentRow {
            id: String::from("over-1025"),
            title: String::from("Oversized 1025B"),
            hint: String::new(),
            action: IntentAction::RunAppCommand {
                command: String::from("app.note"),
                arguments: Some(intent_over),
            },
        },
    ]);
    let sources = Sources {
        app_commands: &app_cmds,
        search_providers: &[provider],
        ..Sources::default()
    };
    let history = History::new();
    let ctx = QueryContext {
        intents: &intents,
        ..qctx(&sources, &history, 10)
    };
    let ids: Vec<String> = build_rows(None, "test", &ctx)
        .rows
        .into_iter()
        .map(|r| String::from(r.id.as_str()))
        .collect();
    assert_eq!(
        ids,
        vec![
            "intent:ok-1024",
            "provider:local.caps:sym-ok",
            "provider:local.caps:arg-str-ok",
            "provider:local.caps:arg-key-ok",
        ],
        "empty/overlong symbols, overlong arg strings/keys, and >1024B args are all dropped"
    );
}

fn bool_only_schema() -> SettingsSchema {
    SettingsSchema {
        version: 1,
        groups: vec![Group {
            label: String::from("Inputs"),
            role: GroupRole::Inputs,
            fields: vec![field(
                "smooth",
                "Smooth",
                FieldKind::Bool { default: false },
            )],
        }],
        presets: vec![],
        steps: vec![],
    }
}

#[test]
fn parsed_add_inputs_beat_bare_fuzzy_match_while_exact_bare_title_wins() {
    let mut ribbon = add_plugin(
        "achart.ma_ribbon",
        "Moving Average Ribbon",
        vec![],
        PanePlace::Price,
    );
    ribbon.aliases = vec![String::from("ma")];
    ribbon.schema = bool_only_schema();
    let mut rsi_two = add_plugin("achart.rsi2", "RSI 2", vec![], PanePlace::New);
    rsi_two.aliases = vec![String::from("rsi")];
    let adds = vec![ribbon, rsi_two];
    let sources = Sources {
        add_plugins: &adds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);

    assert_eq!(
        build_rows(Some(Scope::Add), "ma on", &ctx).rows[0].action,
        PaletteAction::AddPlugin {
            plugin: String::from("achart.ma_ribbon"),
            inputs: Settings::new().with("smooth", Setting::Bool(true)),
            place: PanePlace::Price,
        },
        "alias plus parsed bool input beats bare fuzzy match on Moving Average Ribbon"
    );
    assert!(
        matches!(
            build_rows(Some(Scope::Add), "rsi 2", &ctx).rows[0].action,
            PaletteAction::OpenAddForm { .. }
        ),
        "exact bare title RSI 2 wins over prefix-plus-arg parse"
    );
}

#[test]
fn parsed_command_args_beat_bare_fuzzy_match_while_exact_bare_title_wins_tie() {
    let app_cmds = vec![
        AppCommand {
            command: command_with("export.options", "Export Options", CommandFlags::default())
                .with_parameters(bool_only_schema()),
            shortcut: None,
            toggled_on: None,
        },
        AppCommand {
            command: command_with("foo.on", "Foo On", CommandFlags::default())
                .with_aliases(vec![String::from("foo")])
                .with_parameters(bool_only_schema()),
            shortcut: None,
            toggled_on: None,
        },
    ];
    let sources = Sources {
        app_commands: &app_cmds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);

    assert_eq!(
        build_rows(Some(Scope::Commands), "export on", &ctx).rows[0].action,
        PaletteAction::RunAppCommand {
            command: String::from("export.options"),
            arguments: Some(Settings::new().with("smooth", Setting::Bool(true))),
        },
        "prefix command with parsed bool argument beats bare fuzzy match on Export Options"
    );
    assert!(
        matches!(
            build_rows(Some(Scope::Commands), "foo on", &ctx).rows[0].action,
            PaletteAction::OpenCommandForm { .. }
        ),
        "exact bare title wins a tie against exact alias plus parsed argument"
    );
}

fn text_bool_schema() -> SettingsSchema {
    SettingsSchema {
        version: 1,
        groups: vec![Group {
            label: String::from("Inputs"),
            role: GroupRole::Inputs,
            fields: vec![
                field(
                    "mode",
                    "Mode",
                    FieldKind::Text {
                        default: String::from("std"),
                    },
                ),
                field("smooth", "Smooth", FieldKind::Bool { default: false }),
            ],
        }],
        presets: vec![],
        steps: vec![],
    }
}

#[test]
fn multi_split_arg_parsing_picks_strictly_better_match_score() {
    let app_cmds = vec![AppCommand {
        command: command_with(
            "export.all_opts",
            "Export All Options",
            CommandFlags::default(),
        )
        .with_aliases(vec![String::from("export")])
        .with_parameters(text_bool_schema()),
        shortcut: None,
        toggled_on: None,
    }];
    let mut ind = add_plugin(
        "achart.exp_all",
        "Export All Options",
        vec![],
        PanePlace::Price,
    );
    ind.aliases = vec![String::from("export")];
    ind.schema = text_bool_schema();
    let adds = vec![ind];
    let sources = Sources {
        app_commands: &app_cmds,
        add_plugins: &adds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let expected = Settings::new()
        .with("mode", Setting::Str(String::from("all")))
        .with("smooth", Setting::Bool(true));

    assert_eq!(
        build_rows(Some(Scope::Commands), "export all on", &ctx).rows[0].action,
        PaletteAction::RunAppCommand {
            command: String::from("export.all_opts"),
            arguments: Some(expected.clone()),
        },
        "command split parser picks Exact alias split over earlier Prefix split"
    );
    assert_eq!(
        build_rows(Some(Scope::Add), "export all on", &ctx).rows[0].action,
        PaletteAction::AddPlugin {
            plugin: String::from("achart.exp_all"),
            inputs: expected,
            place: PanePlace::Price,
        },
        "add split parser picks Exact alias split over earlier Prefix split"
    );
}

#[test]
fn setting_with_value_ranks_by_name_match_tier_not_always_exact() {
    let app_cmds = vec![app_cmd("chart.reset", "Chart Reset")];
    let int_kind = FieldKind::Int {
        default: 14,
        min: 1,
        max: 500,
        step: 1,
        slider: None,
        unit: String::new(),
    };
    let settings = vec![
        PaletteSetting {
            target: SettingTarget::App,
            group_label: String::from("Indicators"),
            field: field("sma_period", "SMA Period", int_kind.clone()),
            current: Setting::Int(14),
        },
        PaletteSetting {
            target: SettingTarget::App,
            group_label: String::from("Indicators"),
            field: field("period", "Period", int_kind),
            current: Setting::Int(14),
        },
        PaletteSetting {
            target: SettingTarget::App,
            group_label: String::from("Chart"),
            field: field(
                "chart_title",
                "Chart Title",
                FieldKind::Text {
                    default: String::new(),
                },
            ),
            current: Setting::Str(String::new()),
        },
    ];
    let sources = Sources {
        app_commands: &app_cmds,
        settings: &settings,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);

    let period = build_rows(Some(Scope::Settings), "period 20", &ctx);
    assert_eq!(
        (period.rows[0].id.as_str(), period.rows[1].id.as_str()),
        ("set:app:period", "set:app:sma_period"),
        "exact setting name Period outranks word-start SMA Period"
    );
    let chart_reset = build_rows(None, "chart reset", &ctx);
    assert_eq!(
        chart_reset.rows[0].id,
        RowId::app_command("chart.reset"),
        "exact command Chart Reset outranks prefix-matched text setting Chart Title"
    );
    assert_eq!(
        chart_reset.default_enter,
        Some(0),
        "exact command Chart Reset is the default Enter target"
    );
}

#[test]
fn unscoped_matched_rows_group_contiguously_keeping_global_best_first() {
    let app_cmds = vec![
        app_cmd("cmd.alpha", "Alpha"),
        app_cmd("cmd.zeta", "Beta Alpha"),
    ];
    let adds = vec![add_plugin(
        "achart.alpha_band",
        "Alpha Band",
        vec![],
        PanePlace::Price,
    )];
    let sources = Sources {
        app_commands: &app_cmds,
        add_plugins: &adds,
        ..Sources::default()
    };
    let history = History::new();
    let built = build_rows(None, "alpha", &qctx(&sources, &history, 100));
    let ids: Vec<&str> = built.rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "cmd:app:cmd.alpha",
            "cmd:app:cmd.zeta",
            "add:achart.alpha_band",
        ],
        "Commands group stays contiguous with global #1 at index 0, followed by Add group"
    );
    assert_eq!(
        built.default_enter,
        Some(0),
        "global #1 row stays at index 0 for default Enter"
    );
}

fn node_bool_setting(node_index: usize, node_name: &str, plugin_id: &str) -> PaletteSetting {
    PaletteSetting {
        target: SettingTarget::Node {
            node: NodeId::from_index(node_index),
            node_name: String::from(node_name),
            plugin_id: String::from(plugin_id),
        },
        group_label: String::from("Inputs"),
        field: field("enabled", "Enabled", FieldKind::Bool { default: true }),
        current: Setting::Bool(true),
    }
}

fn sample_node_settings() -> Vec<PaletteSetting> {
    vec![
        node_bool_setting(1, "Newer", "a.newer"),
        node_bool_setting(2, "Older", "z.older"),
        node_bool_setting(3, "BinNode", "ex.bin"),
        node_bool_setting(4, "CmdNode", "m.cmdplug"),
        node_bool_setting(5, "UnknownNode", "x.unknown"),
        PaletteSetting {
            target: SettingTarget::App,
            group_label: String::from("General"),
            field: field("enabled", "Enabled", FieldKind::Bool { default: true }),
            current: Setting::Bool(true),
        },
    ]
}

#[test]
fn node_settings_preserve_plugin_origin_and_install_order_on_ties() {
    let mut newer_ind = add_plugin("a.newer", "NewerInd", vec![], PanePlace::New);
    newer_ind.installed_at = Timestamp(200);
    let mut older_ind = add_plugin("z.older", "OlderInd", vec![], PanePlace::New);
    older_ind.installed_at = Timestamp(50);
    older_ind.bundled = true;
    let adds = vec![newer_ind, older_ind];
    let entries = vec![sample_entry("BTC", "BTC/USDT")];
    let mut cmd_plug = plug_cmd("m.cmdplug", "run", "Run", vec![]);
    cmd_plug.installed_at = Timestamp(150);
    let plug_cmds = vec![cmd_plug];
    let settings = sample_node_settings();
    let sources = Sources {
        plugin_commands: &plug_cmds,
        catalog_entries: &entries,
        add_plugins: &adds,
        settings: &settings,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 300);
    let built = build_rows(Some(Scope::Settings), "enabled", &ctx);
    let ids: Vec<&str> = built.rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "set:app:enabled",
            "set:node:2:enabled",
            "set:node:3:enabled",
            "set:node:4:enabled",
            "set:node:1:enabled",
            "set:node:5:enabled",
        ],
        "App setting beats plugin node settings ordered by install_at across all source tables"
    );
    assert_eq!(
        built.rows[1].origin,
        RowOrigin::Plugin {
            id: String::from("z.older"),
            name: String::from("OlderInd"),
            bundled: true,
            installed_at: Timestamp(50),
        },
        "node setting preserves owning plugin origin metadata"
    );
    assert_eq!(
        built.rows[5].origin,
        RowOrigin::Plugin {
            id: String::from("x.unknown"),
            name: String::from("UnknownNode"),
            bundled: false,
            installed_at: Timestamp(i64::MAX),
        },
        "unlisted plugin node setting falls back to node_name and max timestamp"
    );
    let empty = build_rows(Some(Scope::Settings), "", &ctx);
    assert_eq!(
        (empty.rows[0].id.as_str(), empty.rows[1].id.as_str()),
        ("set:app:enabled", "set:node:2:enabled"),
        "empty settings scope orders App setting before oldest plugin node setting"
    );
}

#[test]
fn sensitive_command_does_not_promote_fuzzy_command_over_exact_symbol_default_enter() {
    let app_cmds = vec![
        AppCommand {
            command: command_with("order.buy", "Buy", CommandFlags::SENSITIVE),
            shortcut: None,
            toggled_on: None,
        },
        app_cmd("util.buy", "Background Utility Yield"),
    ];
    let entries = vec![sample_entry("BUY", "BUY")];
    let sources = Sources {
        app_commands: &app_cmds,
        catalog_entries: &entries,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let built = build_rows(None, "buy", &ctx);
    let default_index = built.default_enter.expect("exact symbol is default Enter");
    assert_eq!(
        built.rows[default_index].id,
        RowId::catalog_entry("ex.bin", "BUY"),
        "sensitive command in Commands must not promote a fuzzy command ahead of exact symbol BUY"
    );
}

#[test]
fn sensitive_provider_row_and_intent_respect_alias_demotion() {
    let mut broker = search_provider(
        "broker.trade",
        "Broker",
        vec![Permission::Orders(Orders::Live)],
        10,
        ProviderStatus::Ready(vec![ProviderRow {
            id: String::from("r1"),
            title: String::from("Place BTC Order"),
            hint: String::new(),
            action: RowAction::Command {
                command: String::from("trade.exec"),
                arguments: None,
            },
        }]),
    );
    broker.commands =
        vec![Command::new("trade.exec", "Execute Order").with_aliases(vec![String::from("btc")])];
    let app_cmds = vec![
        app_cmd("app.save", "Save"),
        AppCommand {
            command: command_with("app.wire", "Wire Funds", CommandFlags::SENSITIVE)
                .with_aliases(vec![String::from("Save")]),
            shortcut: None,
            toggled_on: None,
        },
    ];
    let entries = vec![sample_entry("BTC", "BTC/USDT")];
    let intents = TestIntents(vec![IntentRow {
        id: String::from("wire-intent"),
        title: String::from("Wire Funds"),
        hint: String::new(),
        action: IntentAction::RunAppCommand {
            command: String::from("app.wire"),
            arguments: None,
        },
    }]);
    let sources = Sources {
        app_commands: &app_cmds,
        catalog_entries: &entries,
        search_providers: &[broker],
        ..Sources::default()
    };
    let history = History::new();
    let ctx = QueryContext {
        intents: &intents,
        ..qctx(&sources, &history, 100)
    };

    let btc_built = build_rows(None, "btc", &ctx);
    let btc_ids: Vec<&str> = btc_built.rows.iter().map(|r| r.id.as_str()).collect();
    assert!(
        !btc_ids.contains(&"provider:broker.trade:r1"),
        "sensitive provider command with symbol-colliding alias is dropped: {btc_ids:?}"
    );
    let save_built = build_rows(None, "save", &ctx);
    let save_ids: Vec<&str> = save_built.rows.iter().map(|r| r.id.as_str()).collect();
    assert!(
        !save_ids.contains(&"intent:wire-intent"),
        "sensitive intent whose alias collides with another command title is dropped: {save_ids:?}"
    );
}

#[test]
fn build_rows_threads_plugin_id_into_add_queries() {
    let mut tint_plugin = add_plugin("acme.tint", "Tint", vec![], PanePlace::Price);
    tint_plugin.schema = crate::test_support::plugin_token_schema("acme.tint");
    let add_plugins = [tint_plugin];
    let sources = Sources {
        add_plugins: &add_plugins,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);

    let add_own = build_rows(None, "tint {plugin/acme.tint/alt}", &ctx);
    assert!(
        add_own.rows.iter().any(|row| matches!(
            &row.action,
            PaletteAction::AddPlugin { plugin, inputs, .. }
                if plugin == "acme.tint"
                    && inputs.get("colour") == Some(&Setting::from("{plugin/acme.tint/alt}"))
                    && inputs.get("dash") == Some(&Setting::from("{plugin/acme.tint/dash}"))
        )),
        "Add query accepts own plugin token and own-token default: {:?}",
        add_own.rows
    );

    let add_foreign = build_rows(None, "tint {plugin/other.plug/alt}", &ctx);
    assert!(
        !add_foreign
            .rows
            .iter()
            .any(|row| matches!(row.action, PaletteAction::AddPlugin { .. })),
        "Add query refuses foreign plugin token"
    );
}

#[test]
fn build_rows_threads_plugin_id_into_setting_queries() {
    let colour_field = |name: &str, label: &str, default: &str| {
        field(
            name,
            label,
            FieldKind::Colour {
                default: String::from(default),
            },
        )
    };
    let settings = [
        PaletteSetting {
            target: SettingTarget::Node {
                node: NodeId::from_index(1),
                node_name: String::from("Tint"),
                plugin_id: String::from("acme.tint"),
            },
            group_label: String::from("Inputs"),
            field: colour_field("tint_colour", "Tint colour", "{plugin/acme.tint/accent}"),
            current: Setting::from("{plugin/acme.tint/accent}"),
        },
        PaletteSetting {
            target: SettingTarget::App,
            group_label: String::from("Appearance"),
            field: colour_field("app_accent", "App accent", "{color.accent}"),
            current: Setting::from("{color.accent}"),
        },
    ];
    let sources = Sources {
        settings: &settings,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);

    let set_own = build_rows(None, "tint_colour {plugin/acme.tint/alt}", &ctx);
    assert!(
        set_own.rows.iter().any(|row| matches!(
            &row.action,
            PaletteAction::SetNodeSetting { field, value, .. }
                if field == "tint_colour" && *value == Setting::from("{plugin/acme.tint/alt}")
        )),
        "node setting query accepts owning plugin token: {:?}",
        set_own.rows
    );
    let set_foreign = build_rows(None, "tint_colour {plugin/other.plug/alt}", &ctx);
    assert!(
        !set_foreign
            .rows
            .iter()
            .any(|row| matches!(row.action, PaletteAction::SetNodeSetting { .. })),
        "node setting query refuses foreign plugin token"
    );
    let set_app = build_rows(None, "app_accent {plugin/acme.tint/alt}", &ctx);
    assert!(
        !set_app
            .rows
            .iter()
            .any(|row| matches!(row.action, PaletteAction::SetAppSetting { .. })),
        "app setting query refuses plugin token"
    );
}

/// An integer setting of `plugin_id`'s node, labelled `label`, with `aliases` and `keywords`.
fn node_int_setting(
    plugin_id: &str,
    label: &str,
    aliases: &[&str],
    keywords: &[&str],
) -> PaletteSetting {
    let kind = FieldKind::Int {
        default: 14,
        min: 1,
        max: 500,
        step: 1,
        slider: None,
        unit: String::new(),
    };
    let mut field = field("n", label, kind);
    field.aliases = aliases.iter().map(|&alias| String::from(alias)).collect();
    field.keywords = keywords
        .iter()
        .map(|&keyword| String::from(keyword))
        .collect();
    PaletteSetting {
        target: SettingTarget::Node {
            node: NodeId::from_index(1),
            node_name: String::from(plugin_id),
            plugin_id: String::from(plugin_id),
        },
        group_label: String::from("Inputs"),
        field,
        current: Setting::Int(14),
    }
}

fn plugin_ids(rows: &[PaletteRow]) -> Vec<&str> {
    rows.iter()
        .filter_map(|row| match &row.origin {
            RowOrigin::Plugin { id, .. } => Some(id.as_str()),
            RowOrigin::App => None,
        })
        .collect()
}

#[test]
fn a_setting_keyword_finds_its_field_and_takes_a_value() {
    let settings = vec![node_int_setting("a.sma", "Length", &[], &["period"])];
    let sources = Sources {
        settings: &settings,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);

    for query in ["period", "peri", "PERIOD"] {
        let found = build_rows(None, query, &ctx);
        assert_eq!(plugin_ids(&found.rows), ["a.sma"], "{query} finds Length");
    }
    let set = build_rows(Some(Scope::Settings), "period 21", &ctx);
    let expected = PaletteAction::SetNodeSetting {
        node: NodeId::from_index(1),
        field: String::from("n"),
        value: Setting::Int(21),
    };
    assert_eq!(set.rows[0].action, expected, "period 21 sets Length");
    let fuzzy = build_rows(Some(Scope::Settings), "prd", &ctx);
    assert!(fuzzy.rows.is_empty(), "keywords never match fuzzily");
    let inside = build_rows(Some(Scope::Settings), "rio", &ctx);
    assert_eq!(
        plugin_ids(&inside.rows),
        ["a.sma"],
        "a bare query may match inside"
    );
    let inside_with_value = build_rows(Some(Scope::Settings), "rio 21", &ctx);
    assert!(
        inside_with_value.rows.is_empty(),
        "a value never attaches to a fragment inside a keyword"
    );
}

#[test]
fn a_setting_keyword_hit_ranks_below_every_label_hit() {
    // `a.kw` sorts first on a tie, so only the tier puts the label hits above it.
    let settings = vec![
        node_int_setting("a.kw", "Length", &[], &["smoothing"]),
        node_int_setting("z.fuzzy", "Smooth line strength", &[], &[]),
        node_int_setting("y.prefix", "Smoothing", &[], &[]),
    ];
    let sources = Sources {
        settings: &settings,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);

    let rows = build_rows(Some(Scope::Settings), "smoothing", &ctx);
    assert_eq!(
        plugin_ids(&rows.rows),
        ["y.prefix", "z.fuzzy", "a.kw"],
        "exact, then fuzzy, then keyword"
    );
}

#[test]
fn a_setting_alias_ranks_as_a_label_unless_it_names_another_entry() {
    let settings = vec![
        node_int_setting("a.alias", "Length", &["len"], &[]),
        node_int_setting("z.label", "Lens", &[], &[]),
    ];
    let sources = Sources {
        settings: &settings,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let rows = build_rows(Some(Scope::Settings), "len", &ctx);
    assert_eq!(
        plugin_ids(&rows.rows),
        ["a.alias", "z.label"],
        "an exact alias beats a prefix label"
    );

    let settings = vec![
        node_int_setting("a.alias", "Length", &["Lens"], &[]),
        node_int_setting("z.label", "Lens", &[], &[]),
    ];
    let sources = Sources {
        settings: &settings,
        ..Sources::default()
    };
    let ctx = qctx(&sources, &history, 100);
    let rows = build_rows(Some(Scope::Settings), "lens", &ctx);
    assert_eq!(
        plugin_ids(&rows.rows),
        ["z.label", "a.alias"],
        "an alias equal to another setting's label ranks as a keyword"
    );
}

#[test]
fn a_plugin_setting_alias_that_names_a_symbol_ranks_as_a_keyword() {
    let mut app_setting = node_int_setting("app", "App length", &["btc"], &[]);
    app_setting.target = SettingTarget::App;
    let settings = vec![
        node_int_setting("a.alias", "Length", &["btc"], &[]),
        node_int_setting("z.fuzzy", "Bit coin", &[], &[]),
        app_setting,
    ];
    // The entry's title isn't `btc`, so only the symbol rule demotes an alias.
    let mut entry = sample_entry("BTCUSDT", "BTC");
    entry.entry.title = String::from("Bitcoin");
    let entries = vec![entry];
    let sources = Sources {
        settings: &settings,
        catalog_entries: &entries,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let rows = build_rows(Some(Scope::Settings), "btc", &ctx);
    let titles: Vec<&str> = rows.rows.iter().map(|row| row.title.as_str()).collect();
    assert_eq!(
        titles,
        ["App length", "Bit coin", "Length"],
        "the app's alias stays a title, the plugin's drops below a fuzzy label"
    );
}

#[test]
fn a_workspace_row_says_current_its_chart_count_or_nothing_and_its_path_never_matches() {
    let ws = vec![
        workspace("/desks/btc-swing", "Swing", true, None),
        workspace("/desks/fx", "FX desk", false, Some(1)),
        workspace("/desks/rates", "Rates", false, Some(4)),
        workspace("/desks/bonds", "Bonds", false, None),
    ];
    let sources = Sources {
        workspaces: &ws,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 200);
    let rows = build_rows(Some(Scope::Workspaces), "", &ctx).rows;
    let shown: Vec<(&str, &str, Option<&str>)> = rows
        .iter()
        .map(|row| {
            let value = match &row.value {
                Some(RowValue::Text(text)) => Some(text.as_str()),
                Some(RowValue::Switch(_)) | None => None,
            };
            (row.title.as_str(), row.hint.as_str(), value)
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("Bonds", "", None),
            ("Swing", "", Some("Current")),
            ("FX desk", "", Some("1 chart")),
            ("Rates", "", Some("4 charts")),
        ],
        "no path in the hint; Current whatever the count, the chart count, or nothing when \
         the app doesn't know it"
    );
    assert!(
        build_rows(None, "btc", &ctx).rows.is_empty(),
        "btc in a path finds no workspace"
    );
    assert!(build_rows(None, "desks", &ctx).rows.is_empty());
    let fx = build_rows(None, "fx", &ctx);
    assert_eq!(
        fx.default_enter
            .and_then(|i| fx.rows.get(i))
            .map(|row| row.title.as_str()),
        Some("FX desk"),
        "the name still matches"
    );
}

#[test]
fn workspaces_of_the_same_name_show_their_folders() {
    let ws = vec![
        workspace("/desks/a/Swing", "Swing", false, Some(2)),
        workspace("/desks/b/swing", "swing", false, Some(1)),
        workspace("/desks/fx", "FX", true, Some(1)),
    ];
    let sources = Sources {
        workspaces: &ws,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 200);
    let hints: Vec<(String, String)> = build_rows(Some(Scope::Workspaces), "", &ctx)
        .rows
        .into_iter()
        .map(|row| (row.title, row.hint))
        .collect();
    assert!(hints.contains(&(String::from("Swing"), String::from("/desks/a/Swing"))));
    assert!(hints.contains(&(String::from("swing"), String::from("/desks/b/swing"))));
    assert!(
        hints.contains(&(String::from("FX"), String::new())),
        "{hints:?}"
    );
}

fn app_setting(name: &str, label: &str, kind: FieldKind, current: Setting) -> PaletteSetting {
    PaletteSetting {
        target: SettingTarget::App,
        group_label: String::from("Chart"),
        field: field(name, label, kind),
        current,
    }
}

/// A switch, a choice, a number with a unit and an empty text, all app settings.
fn labelled_settings() -> Vec<PaletteSetting> {
    let choice = |value: &str, label: &str| achart_abi::settings_schema::Choice {
        value: String::from(value),
        label: String::from(label),
    };
    vec![
        app_setting(
            "crosshair",
            "Crosshair",
            FieldKind::Bool { default: true },
            Setting::Bool(false),
        ),
        app_setting(
            "shell",
            "Shell",
            FieldKind::Choice {
                default: String::from("shell.default"),
                options: vec![
                    choice("shell.default", "Standard"),
                    choice("shell.t10", "T10"),
                ],
            },
            Setting::Str(String::from("shell.default")),
        ),
        app_setting(
            "lookback",
            "Lookback",
            FieldKind::Int {
                default: 14,
                min: 1,
                max: 500,
                step: 1,
                slider: None,
                unit: String::from("bars"),
            },
            Setting::Int(21),
        ),
        app_setting(
            "note",
            "Note",
            FieldKind::Text {
                default: String::new(),
            },
            Setting::Str(String::new()),
        ),
    ]
}

#[test]
fn a_setting_row_shows_its_value_at_its_end_as_a_form_does() {
    let settings = labelled_settings();
    let sources = Sources {
        settings: &settings,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let shown: Vec<(String, String, Option<RowValue>)> =
        build_rows(Some(Scope::Settings), "", &ctx)
            .rows
            .into_iter()
            .map(|row| (row.title, row.hint, row.value))
            .collect();
    let text = |s: &str| Some(RowValue::Text(String::from(s)));
    assert_eq!(
        shown,
        [
            (
                String::from("Crosshair"),
                String::from("Chart"),
                Some(RowValue::Switch(false))
            ),
            (
                String::from("Lookback"),
                String::from("Chart"),
                text("21 bars")
            ),
            (String::from("Note"), String::from("Chart"), None),
            (
                String::from("Shell"),
                String::from("Chart"),
                text("Standard")
            ),
        ],
        "a switch, a choice's label, a number's unit, nothing for an empty value, no trailing dot"
    );
    let set = build_rows(Some(Scope::Settings), "shell t10", &ctx);
    let row = set.rows.first();
    assert_eq!(
        row.map(|row| row.hint.as_str()),
        Some("Chart · set to T10"),
        "a value typed names the choice by its label"
    );
    assert_eq!(
        row.and_then(|row| row.value.clone()),
        text("Standard"),
        "and shows the current"
    );
}

/// A series' switch and a field of your defaults for SMA.
fn series_and_defaults() -> Vec<PaletteSetting> {
    let period = || {
        field(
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
        )
    };
    vec![
        PaletteSetting {
            target: SettingTarget::Series {
                series: SeriesId(7),
                series_name: String::from("Candles"),
                plugin_id: String::from("achart.candles"),
            },
            group_label: String::from("Style"),
            field: field("wicks", "Wicks", FieldKind::Bool { default: true }),
            current: Setting::Bool(true),
        },
        PaletteSetting {
            target: SettingTarget::Defaults {
                plugin_id: String::from("achart.sma"),
                plugin_name: String::from("SMA"),
            },
            group_label: String::from("Inputs"),
            field: period(),
            current: Setting::Int(20),
        },
    ]
}

#[test]
fn series_settings_rank_by_install_time_in_the_empty_settings_scope() {
    let settings = series_and_defaults();
    let adds = [add_plugin("achart.sma", "SMA", vec![], PanePlace::Price)];
    let series = [
        SeriesPlugin {
            plugin_id: String::from("achart.line"),
            name: String::from("Line"),
            bundled: false,
            installed_at: Timestamp(20),
        },
        SeriesPlugin {
            plugin_id: String::from("achart.candles"),
            name: String::from("Candlesticks"),
            bundled: true,
            installed_at: Timestamp(5),
        },
    ];
    let sources = Sources {
        settings: &settings,
        add_plugins: &adds,
        series_plugins: &series,
        ..Sources::default()
    };
    let history = History::new();
    let built = build_rows(Some(Scope::Settings), "", &qctx(&sources, &history, 100));
    let [first, second] = built.rows.as_slice() else {
        panic!("expected the series and SMA settings");
    };
    assert_eq!(first.id.as_str(), "set:series:7:wicks");
    assert_eq!(second.id.as_str(), "set:defaults:achart.sma:period");
    assert_eq!(
        first.origin,
        RowOrigin::Plugin {
            id: String::from("achart.candles"),
            name: String::from("Candlesticks"),
            bundled: true,
            installed_at: Timestamp(5),
        }
    );
}

#[test]
fn series_settings_and_your_defaults_get_rows_that_set_them() {
    let settings = series_and_defaults();
    let sources = Sources {
        settings: &settings,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let wicks = build_rows(Some(Scope::Settings), "wicks off", &ctx);
    let row = wicks.rows.first().cloned();
    assert_eq!(
        row.as_ref().map(|row| (row.id.as_str(), row.hint.as_str())),
        Some(("set:series:7:wicks", "Candles · set to off"))
    );
    assert_eq!(
        row.map(|row| row.action),
        Some(PaletteAction::SetSeriesSetting {
            series: SeriesId(7),
            field: String::from("wicks"),
            value: Setting::Bool(false),
        })
    );
    let period = build_rows(Some(Scope::Settings), "period 30", &ctx);
    let row = period.rows.first().cloned();
    assert_eq!(
        row.as_ref().map(|row| (row.id.as_str(), row.hint.as_str())),
        Some((
            "set:defaults:achart.sma:period",
            "Defaults for SMA · set to 30"
        ))
    );
    assert_eq!(
        row.as_ref().map(|row| row.action.clone()),
        Some(PaletteAction::SetDefaultSetting {
            plugin: String::from("achart.sma"),
            field: String::from("period"),
            value: Setting::Int(30),
        })
    );
    assert!(
        matches!(row.map(|row| row.origin), Some(RowOrigin::Plugin { name, .. }) if name == "SMA"),
        "the plugin is the row's origin"
    );
}

#[test]
fn rows_of_series_settings_and_your_defaults_are_remembered_until_the_plugin_goes() {
    let id = RowId::default_setting("achart.sma", "period");
    assert!(id.is_storable() && RowId::series_setting(SeriesId(7), "wicks").is_storable());
    let mut history = History::new();
    assert!(history.record(&id, Sensitivity::Normal, Timestamp(1)));
    history.remove_plugin("achart.sma");
    assert!(
        history.get(&id).is_none(),
        "removing the plugin forgets its defaults' rows"
    );
}

#[test]
fn a_row_an_alias_found_says_so_unless_its_own_words_do() {
    let layout = AppCommand {
        command: Command::new("layout.two", "Layout: two charts")
            .with_aliases(["split", "two up", "charts"]),
        shortcut: None,
        toggled_on: None,
    };
    let plain = app_cmd("grid", "Grid");
    let commands = vec![layout, plain];
    let adds = vec![AddPlugin {
        aliases: vec![String::from("ma")],
        ..add_plugin("p.sma", "Simple average", vec![], PanePlace::Price)
    }];
    let sources = Sources {
        app_commands: &commands,
        add_plugins: &adds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let why = |query: &str, title: &str| {
        build_rows(None, query, &ctx)
            .rows
            .into_iter()
            .find(|row| row.title == title)
            .and_then(|row| row.why)
    };
    assert_eq!(
        why("split", "Layout: two charts"),
        Some(String::from("split"))
    );
    assert_eq!(
        why("ma", "Simple average"),
        Some(String::from("ma")),
        "an Add too"
    );
    assert_eq!(why("two", "Layout: two charts"), None, "the title says two");
    assert_eq!(
        why("chart", "Layout: two charts"),
        None,
        "the title holds the alias"
    );
    assert_eq!(
        why("layout", "Layout: two charts"),
        None,
        "the title matched"
    );
    assert_eq!(why("grid", "Grid"), None, "no aliases");
}

#[test]
fn the_why_badge_follows_values_keywords_and_whole_words() {
    let remap = AppCommand {
        command: Command::new("keys.remap", "Remap keys")
            .with_aliases(["ma"])
            .with_keywords(["panes"]),
        shortcut: None,
        toggled_on: None,
    };
    let commands = vec![remap];
    let adds = vec![AddPlugin {
        aliases: vec![String::from("sma")],
        ..add_plugin("p.sma", "Simple average", vec![], PanePlace::Price)
    }];
    let sources = Sources {
        app_commands: &commands,
        add_plugins: &adds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let why = |query: &str, title: &str| {
        build_rows(None, query, &ctx)
            .rows
            .into_iter()
            .find(|row| row.title == title)
            .and_then(|row| row.why)
    };
    assert_eq!(
        why("ma", "Remap keys"),
        Some(String::from("ma")),
        "\"ma\" inside remap is no word of the title"
    );
    let parsed = build_rows(None, "sma 21", &ctx)
        .rows
        .into_iter()
        .find(|row| row.title.starts_with("Simple average"));
    assert!(
        parsed
            .as_ref()
            .is_some_and(|row| matches!(row.action, PaletteAction::AddPlugin { .. })),
        "the value parsed: {parsed:?}"
    );
    assert_eq!(
        parsed.and_then(|row| row.why),
        Some(String::from("sma")),
        "the alias before the value still says why"
    );
}

#[test]
fn a_workspace_hint_says_how_long_ago_it_was_saved() {
    const MINUTE: i64 = 60_000_000_000;
    const HOUR: i64 = 60 * MINUTE;
    const DAY: i64 = 24 * HOUR;
    let now = Timestamp(1000 * DAY);
    let hint = |workspaces: &[Workspace]| {
        let sources = Sources {
            workspaces,
            ..Sources::default()
        };
        let history = History::new();
        let ctx = qctx(&sources, &history, now.0);
        let rows = build_rows(Some(Scope::Workspaces), "swing", &ctx).rows;
        rows.first().map(|row| row.hint.clone())
    };
    let saved = |ago: i64| Workspace {
        saved: Some(Timestamp(now.0 - ago)),
        ..workspace("/desks/swing", "Swing", false, Some(2))
    };
    for (ago, expected) in [
        (-HOUR, "Just now"),
        (0, "Just now"),
        (MINUTE - 1, "Just now"),
        (MINUTE, "1 min ago"),
        (HOUR - 1, "59 min ago"),
        (HOUR, "1 h ago"),
        (DAY - 1, "23 h ago"),
        (DAY, "1 d ago"),
        (7 * DAY - 1, "6 d ago"),
        (7 * DAY, "1 wk ago"),
        (365 * DAY - 1, "52 wk ago"),
        (365 * DAY, "1 y ago"),
        (800 * DAY, "2 y ago"),
    ] {
        assert_eq!(hint(&[saved(ago)]).as_deref(), Some(expected), "{ago} ns");
    }
    let namesake = workspace("/old/swing", "Swing", false, None);
    assert_eq!(
        hint(&[saved(2 * HOUR), namesake]).as_deref(),
        Some("/desks/swing · 2 h ago"),
        "the folder tells namesakes apart, then the time"
    );
}
