use achart_abi::{Setting, Settings, SettingsCodec};
use achart_core::{
    ChartError, ChartId, ChartState, HostEdit, LayerError, LayerScope, NodeDescription, NodeId,
    Owner, OwnerError, ReplaceError, Series, SeriesId, SettingsLayer, Timestamp, UndoError, Walked,
    WindowId,
};
use achart_host::{LayerValues, MAX_LAYER_BYTES, Source, View, read_manifest};

use super::{LayerTarget, StackError, Subject, TargetScope, Variant};
use crate::YourDefaults;
use crate::host::tests::{host, wasm};
use crate::tests::empty_folder;
use crate::{DesktopError, Host};

const SMA: &str = "achart.sma";
/// The settings version of the SMA plugin.
const SMA_VERSION: u32 = 2;
const ALERT: &str = "achart.alert";

/// A host with the SMA plugin loaded, a window 1 with a chart of `BTCUSDT` at `1h`, and an
/// empty window 2.
fn charted(name: &str) -> (Host, ChartId) {
    let mut host = host(&empty_folder(name));
    let sma = wasm("achart-plugin-sma");
    host.load_plugin(&sma, &[]).unwrap();
    let graph = host.graph_mut();
    assert!(graph.add_window(WindowId(1)));
    assert!(graph.add_window(WindowId(2)));
    let chart = graph
        .add_chart(ChartState {
            symbol: "BTCUSDT".into(),
            timeframe: "1h".into(),
            window: WindowId(1),
        })
        .unwrap();
    (host, chart)
}

fn target(scope: TargetScope, variant: Variant) -> LayerTarget {
    LayerTarget {
        plugin: SMA.into(),
        scope,
        variant,
    }
}

fn period(value: i64) -> Settings {
    Settings::new().with("period", value)
}

/// The period `node`'s description holds.
fn period_of(host: &Host, node: NodeId) -> Setting {
    let description = host.graph().description(node).unwrap();
    Settings::decode(&description.settings)
        .unwrap()
        .get("period")
        .cloned()
        .unwrap()
}

/// Checks that an undo or a redo walked a step.
fn walk(walked: &Result<Walked, UndoError>) {
    assert!(matches!(walked, Ok(Walked::Step { .. })), "{walked:?}");
}

/// Whether `subject`'s description holds what its stack resolves to.
fn resolves(host: &Host, subject: Subject) -> bool {
    let settings = host
        .resolve_settings(subject)
        .unwrap()
        .settings
        .encode()
        .unwrap();
    match subject {
        Subject::Node(node) => host.graph().description(node).unwrap().settings == settings,
        Subject::Series(series) => host.graph().series(series).unwrap().settings == settings,
    }
}

/// The nodes the host replaced since the last step, through a step and its journal.
fn replaced(host: &mut Host, now: i64) -> Vec<NodeId> {
    host.step(Timestamp(now)).unwrap();
    let journal = host.take_journal();
    journal
        .steps
        .last()
        .unwrap()
        .edits
        .iter()
        .filter_map(|edit| {
            if let HostEdit::Replace { node, .. } = edit {
                Some(*node)
            } else {
                None
            }
        })
        .collect()
}

/// An SMA series owned by `owner`, added with its resolved settings.
fn chart_series(host: &mut Host, owner: Option<Owner>) -> SeriesId {
    host.add_resolved_series(Series {
        kind: SMA.into(),
        settings_version: None,
        settings: Vec::new(),
        inputs: Vec::new(),
        owner,
        placements: Vec::new(),
    })
    .unwrap()
}

/// The period `series` holds.
fn series_period(host: &Host, series: SeriesId) -> Setting {
    let series = host.graph().series(series).unwrap();
    Settings::decode(&series.settings)
        .unwrap()
        .get("period")
        .cloned()
        .unwrap()
}

/// SMA settings with every field, the period at `period`.
fn full(period: i64) -> Settings {
    Settings::new()
        .with("column", "close")
        .with("period", period)
}

#[test]
fn a_key_holds_each_part_as_a_netstring() {
    let key = target(
        TargetScope::Chart(ChartId(3)),
        Variant::Both {
            symbol: "BTC".into(),
            timeframe: "1h".into(),
        },
    )
    .key();
    assert_eq!(key, b"10:achart.sma,5:chart,1:3,4:both,3:BTC,2:1h,");
    let keys: [(TargetScope, Variant, &[u8]); 6] = [
        (
            TargetScope::Defaults,
            Variant::All,
            b"10:achart.sma,8:defaults,3:all,",
        ),
        (
            TargetScope::Workspace,
            Variant::Timeframe("1d".into()),
            b"10:achart.sma,9:workspace,9:timeframe,2:1d,",
        ),
        (
            TargetScope::Window(WindowId(12)),
            Variant::Symbol("ETH".into()),
            b"10:achart.sma,6:window,2:12,6:symbol,3:ETH,",
        ),
        (
            TargetScope::Chart(ChartId(3)),
            Variant::All,
            b"10:achart.sma,5:chart,1:3,3:all,",
        ),
        (
            TargetScope::Node(NodeId::from_index(4)),
            Variant::All,
            b"10:achart.sma,4:node,1:4,3:all,",
        ),
        (
            TargetScope::Series(SeriesId(5)),
            Variant::All,
            b"10:achart.sma,6:series,1:5,3:all,",
        ),
    ];
    for (scope, variant, expected) in keys {
        let key = target(scope, variant).key();
        assert_eq!(key, expected, "{}", String::from_utf8_lossy(&key));
    }
    // A symbol holding what a naive join would split on can't stand for another target.
    let tricky = target(TargetScope::Workspace, Variant::Symbol("1h,".into()));
    let plain = target(TargetScope::Workspace, Variant::Timeframe("1h".into()));
    assert_ne!(tricky.key(), plain.key());
    let defaults = target(TargetScope::Defaults, Variant::All);
    assert_ne!(
        defaults.key(),
        target(TargetScope::Workspace, Variant::All).key()
    );
    assert_eq!(defaults.graph_scope(), LayerScope::Workspace);
}

#[test]
fn a_stack_follows_the_owner() {
    let (mut host, chart) = charted("stack-owner");
    let on_chart = host
        .add_resolved(SMA, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();
    let variants = || {
        vec![
            Variant::All,
            Variant::Timeframe("1h".into()),
            Variant::Symbol("BTCUSDT".into()),
            Variant::Both {
                symbol: "BTCUSDT".into(),
                timeframe: "1h".into(),
            },
        ]
    };
    let scopes = [
        TargetScope::Defaults,
        TargetScope::Workspace,
        TargetScope::Window(WindowId(1)),
        TargetScope::Chart(chart),
        TargetScope::Node(on_chart),
    ];
    let expected: Vec<LayerTarget> = scopes
        .into_iter()
        .flat_map(|scope| {
            variants()
                .into_iter()
                .map(move |variant| target(scope.clone(), variant))
        })
        .collect();
    assert_eq!(
        host.settings_stack(Subject::Node(on_chart)).unwrap(),
        expected
    );
}

#[test]
fn a_node_outside_a_chart_has_no_variants() {
    let (mut host, _chart) = charted("stack-unowned");
    let in_window = host
        .add_resolved(SMA, Some(Owner::Window(WindowId(2))), YourDefaults::none())
        .unwrap();
    let alone = host.add_resolved(SMA, None, YourDefaults::none()).unwrap();
    let all = |scopes: &[TargetScope]| -> Vec<LayerTarget> {
        scopes
            .iter()
            .map(|scope| target(scope.clone(), Variant::All))
            .collect()
    };
    assert_eq!(
        host.settings_stack(Subject::Node(in_window)).unwrap(),
        all(&[
            TargetScope::Defaults,
            TargetScope::Workspace,
            TargetScope::Window(WindowId(2)),
            TargetScope::Node(in_window),
        ]),
        "a window's node skips the chart and every variant"
    );
    assert_eq!(
        host.settings_stack(Subject::Node(alone)).unwrap(),
        all(&[
            TargetScope::Defaults,
            TargetScope::Workspace,
            TargetScope::Node(alone),
        ]),
        "a node with no owner skips the window too"
    );
    assert!(host.graph_mut().remove(alone));
    assert!(matches!(
        host.settings_stack(Subject::Node(alone)),
        Err(StackError::NoSuchSubject(Subject::Node(gone))) if gone == alone
    ));
}

#[test]
fn a_chart_without_a_symbol_or_timeframe_has_no_variants_for_it() {
    let (mut host, _chart) = charted("stack-empty-variants");
    let timeframe = Variant::Timeframe("1h".into());
    let symbol = Variant::Symbol("SAMPLE".into());
    for (state, expected) in [
        (("SAMPLE", ""), vec![Variant::All, symbol]),
        (("", "1h"), vec![Variant::All, timeframe]),
        (("", ""), vec![Variant::All]),
    ] {
        let chart = host
            .graph_mut()
            .add_chart(ChartState {
                symbol: state.0.into(),
                timeframe: state.1.into(),
                window: WindowId(1),
            })
            .unwrap();
        let node = host
            .add_resolved(SMA, Some(Owner::Chart(chart)), YourDefaults::none())
            .unwrap();
        let own: Vec<Variant> = host
            .settings_stack(Subject::Node(node))
            .unwrap()
            .into_iter()
            .filter(|target| target.scope == TargetScope::Node(node))
            .map(|target| target.variant)
            .collect();
        assert_eq!(own, expected, "a chart of {state:?}");
    }
}

#[test]
fn a_scope_beats_a_variant_of_a_broader_scope() {
    let (mut host, chart) = charted("stack-order");
    let node = host
        .add_resolved(SMA, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();
    let btc = Variant::Symbol("BTCUSDT".into());
    for (scope, variant, value) in [
        (TargetScope::Defaults, Variant::All, 10),
        (TargetScope::Workspace, Variant::All, 20),
        (TargetScope::Workspace, btc.clone(), 30),
        (TargetScope::Chart(chart), Variant::All, 40),
    ] {
        host.set_settings_layer(&target(scope, variant), &period(value))
            .unwrap();
    }
    assert_eq!(period_of(&host, node), Setting::Int(40));
    let resolved = host.resolve_settings(Subject::Node(node)).unwrap();
    // Defaults' 4 layers, the workspace's 4 and the window's 4 come before the chart's All.
    assert_eq!(resolved.source("period"), Source::Layer(12));
    assert_eq!(resolved.setters("period"), [12, 6, 4, 0]);
    host.set_settings_layer(&target(TargetScope::Node(node), btc), &period(50))
        .unwrap();
    assert_eq!(period_of(&host, node), Setting::Int(50));
    assert!(resolves(&host, Subject::Node(node)));
}

#[test]
fn a_layer_edit_replaces_only_the_nodes_whose_settings_change() {
    let (mut host, chart) = charted("stack-replace");
    let other = host
        .graph_mut()
        .add_chart(ChartState {
            symbol: "ETHUSDT".into(),
            timeframe: "1h".into(),
            window: WindowId(1),
        })
        .unwrap();
    let first = host
        .add_resolved(SMA, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();
    let second = host
        .add_resolved(SMA, Some(Owner::Chart(other)), YourDefaults::none())
        .unwrap();
    let _added = replaced(&mut host, 0);
    let chart_layer = target(TargetScope::Chart(chart), Variant::All);
    host.set_settings_layer(&chart_layer, &period(9)).unwrap();
    assert_eq!(replaced(&mut host, 1), [first]);
    assert_eq!(period_of(&host, first), Setting::Int(9));
    assert_eq!(period_of(&host, second), Setting::Int(20));

    host.set_settings_layer(&chart_layer, &period(9)).unwrap();
    assert_eq!(replaced(&mut host, 2), [], "the same values change nothing");

    walk(&host.undo());
    assert_eq!(
        period_of(&host, first),
        Setting::Int(20),
        "one undo takes back both"
    );
    assert_eq!(host.graph().layer(&chart_layer.key()), None);
    walk(&host.undo());
    assert_eq!(
        host.graph().description(second),
        None,
        "the edit and its replace were one step, so the next undo takes back the add"
    );
    walk(&host.redo());
    walk(&host.redo());
    assert_eq!(period_of(&host, first), Setting::Int(9));

    host.set_settings_layer(&chart_layer, &Settings::new())
        .unwrap();
    assert_eq!(
        host.graph().layer(&chart_layer.key()),
        None,
        "empty values remove it"
    );
    assert_eq!(period_of(&host, first), Setting::Int(20));
    for node in [first, second] {
        assert!(resolves(&host, Subject::Node(node)));
    }
}

#[test]
fn a_symbol_or_timeframe_switch_resolves_the_charts_nodes_again() {
    let (mut host, chart) = charted("stack-switch");
    let node = host
        .add_resolved(SMA, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();
    let series = chart_series(&mut host, Some(Owner::Chart(chart)));
    let eth = target(TargetScope::Workspace, Variant::Symbol("ETHUSDT".into()));
    host.set_settings_layer(&eth, &period(7)).unwrap();
    let daily = target(TargetScope::Workspace, Variant::Timeframe("1d".into()));
    host.set_settings_layer(&daily, &period(30)).unwrap();
    assert_eq!(
        period_of(&host, node),
        Setting::Int(20),
        "neither variant applies yet"
    );

    host.set_chart_timeframe(chart, "1d".into()).unwrap();
    assert_eq!(period_of(&host, node), Setting::Int(30), "the timeframe's");
    assert_eq!(series_period(&host, series), Setting::Int(30));
    host.set_chart_symbol(chart, "ETHUSDT".into()).unwrap();
    assert_eq!(
        period_of(&host, node),
        Setting::Int(7),
        "the symbol variant sits above"
    );
    assert_eq!(series_period(&host, series), Setting::Int(7));

    walk(&host.undo());
    assert_eq!(period_of(&host, node), Setting::Int(30));
    assert_eq!(series_period(&host, series), Setting::Int(30));
    assert_eq!(host.graph().chart(chart).unwrap().symbol, "BTCUSDT");
    walk(&host.undo());
    assert_eq!(
        period_of(&host, node),
        Setting::Int(20),
        "the switch and its replace"
    );
    assert_eq!(series_period(&host, series), Setting::Int(20));
    assert_eq!(host.graph().chart(chart).unwrap().timeframe, "1h");
    let missing: Result<(), _> = Err(StackError::Chart(ChartError::NoSuchChart(ChartId(99))));
    for refused in [
        host.set_chart_symbol(ChartId(99), "X".into()),
        host.set_chart_timeframe(ChartId(99), "X".into()),
    ] {
        assert_eq!(format!("{refused:?}"), format!("{missing:?}"));
    }
}

#[test]
fn moving_a_chart_or_a_panel_takes_the_other_windows_layers() {
    let (mut host, chart) = charted("stack-move");
    let node = host
        .add_resolved(SMA, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();
    let series = chart_series(&mut host, Some(Owner::Chart(chart)));
    let panel = host
        .add_resolved(SMA, Some(Owner::Window(WindowId(1))), YourDefaults::none())
        .unwrap();
    let second = target(TargetScope::Window(WindowId(2)), Variant::All);
    host.set_settings_layer(&second, &period(11)).unwrap();

    host.move_chart(chart, WindowId(2)).unwrap();
    assert_eq!(period_of(&host, node), Setting::Int(11));
    assert_eq!(series_period(&host, series), Setting::Int(11));
    assert!(
        host.graph().has_window(WindowId(1)),
        "the panel keeps window 1 open"
    );
    host.set_owner(Subject::Node(panel), Some(Owner::Window(WindowId(2))))
        .unwrap();
    assert_eq!(period_of(&host, panel), Setting::Int(11));
    host.set_owner(Subject::Node(panel), None).unwrap();
    assert_eq!(
        period_of(&host, panel),
        Setting::Int(20),
        "no owner, no window"
    );

    walk(&host.undo());
    walk(&host.undo());
    walk(&host.undo());
    assert_eq!(period_of(&host, node), Setting::Int(20));
    assert_eq!(series_period(&host, series), Setting::Int(20));
    assert_eq!(host.graph().chart(chart).unwrap().window, WindowId(1));
    assert!(matches!(
        host.move_chart(chart, WindowId(9)),
        Err(StackError::Chart(ChartError::NoSuchWindow(WindowId(9))))
    ));
    assert!(matches!(
        host.move_chart(ChartId(99), WindowId(2)),
        Err(StackError::Chart(ChartError::NoSuchChart(ChartId(99))))
    ));
}

#[test]
fn an_edit_is_refused_if_a_node_doesnt_build() {
    let mut host = host(&empty_folder("stack-refused"));
    let alert = wasm("achart-plugin-alert");
    let manifest = read_manifest(&alert).unwrap();
    host.load_plugin(&alert, &manifest.permissions).unwrap();
    let node = host
        .add_resolved(ALERT, None, YourDefaults::none())
        .unwrap();
    let before = host.graph().description(node).unwrap().clone();
    let workspace = LayerTarget {
        plugin: ALERT.into(),
        scope: TargetScope::Workspace,
        variant: Variant::All,
    };
    // A `{` without a `}` fits the text field, and the plugin's Init refuses it.
    let refused = host.set_settings_layer(&workspace, &Settings::new().with("text", "{"));
    assert!(
        matches!(refused, Err(StackError::Build { node: built, .. }) if built == node),
        "{refused:?}"
    );
    assert_eq!(host.graph().layer(&workspace.key()), None, "no layer");
    assert_eq!(host.graph().description(node), Some(&before), "no replace");
    walk(&host.undo());
    assert_eq!(
        host.graph().description(node),
        None,
        "the edit made no step"
    );
}

#[test]
fn a_layer_edit_checks_its_target() {
    let (mut host, chart) = charted("stack-checks");
    let node = host
        .add_resolved(SMA, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();
    let unknown = LayerTarget {
        plugin: "test.none".into(),
        scope: TargetScope::Workspace,
        variant: Variant::All,
    };
    assert!(matches!(
        host.set_settings_layer(&unknown, &period(3)),
        Err(StackError::NoSchema(_))
    ));
    let workspace = LayerTarget {
        plugin: SMA.into(),
        ..unknown.clone()
    };
    assert!(host.set_settings_layer(&workspace, &period(3)).is_ok());
    let wrong = LayerTarget {
        plugin: ALERT.into(),
        scope: TargetScope::Node(node),
        variant: Variant::All,
    };
    assert!(matches!(
        host.set_settings_layer(&wrong, &period(3)),
        Err(StackError::NoSchema(_))
    ));
    let missing = [
        (
            TargetScope::Chart(ChartId(99)),
            LayerScope::Chart(ChartId(99)),
        ),
        (
            TargetScope::Window(WindowId(9)),
            LayerScope::Window(WindowId(9)),
        ),
        (
            TargetScope::Node(NodeId::from_index(99)),
            LayerScope::Node(NodeId::from_index(99)),
        ),
        (
            TargetScope::Series(SeriesId(9)),
            LayerScope::Series(SeriesId(9)),
        ),
    ];
    for (scope, graph_scope) in missing {
        let gone = target(scope, Variant::All);
        let refused = host.set_settings_layer(&gone, &period(3));
        assert!(
            matches!(
                refused,
                Err(StackError::Layer(LayerError::NoSuchScope(found))) if found == graph_scope
            ),
            "{refused:?}"
        );
        assert!(matches!(
            host.settings_layer(&gone),
            Err(StackError::Layer(_))
        ));
    }
}

#[test]
fn a_layer_takes_at_most_max_layer_bytes() {
    let (mut host, _chart) = charted("stack-size");
    let workspace = target(TargetScope::Workspace, Variant::All);
    // A map of one entry (1 byte), the name `x` (2) and a str16 (3 and its bytes).
    let filler = |len: usize| Settings::new().with("x", "y".repeat(len - 6));
    assert_eq!(
        filler(MAX_LAYER_BYTES).encode().unwrap().len(),
        MAX_LAYER_BYTES
    );
    host.set_settings_layer(&workspace, &filler(MAX_LAYER_BYTES))
        .unwrap();
    assert!(matches!(
        host.set_settings_layer(&workspace, &filler(MAX_LAYER_BYTES + 1)),
        Err(StackError::TooLarge { len }) if len == MAX_LAYER_BYTES + 1
    ));
}

#[test]
fn a_layer_of_another_plugins_node_is_refused() {
    let (mut host, _chart) = charted("stack-wrong");
    let alert = wasm("achart-plugin-alert");
    let manifest = read_manifest(&alert).unwrap();
    host.load_plugin(&alert, &manifest.permissions).unwrap();
    let node = host.add_resolved(SMA, None, YourDefaults::none()).unwrap();
    let wrong = LayerTarget {
        plugin: ALERT.into(),
        scope: TargetScope::Node(node),
        variant: Variant::All,
    };
    assert!(matches!(
        host.set_settings_layer(&wrong, &Settings::new().with("text", "x")),
        Err(StackError::WrongPlugin(_))
    ));
}

#[test]
fn a_series_resolves_by_its_owner_and_is_set_in_the_group() {
    let (mut host, chart) = charted("stack-series");
    let series = chart_series(&mut host, Some(Owner::Chart(chart)));
    let unrelated = host
        .graph_mut()
        .add_series(Series {
            kind: "chart.candles".into(),
            settings_version: None,
            settings: Settings::new().encode().unwrap(),
            inputs: Vec::new(),
            owner: Some(Owner::Chart(chart)),
            placements: Vec::new(),
        })
        .unwrap();
    host.set_settings_layer(&target(TargetScope::Chart(chart), Variant::All), &period(5))
        .unwrap();
    assert!(resolves(&host, Subject::Series(series)));
    assert_eq!(
        host.graph().series(unrelated).unwrap().settings,
        Settings::new().encode().unwrap(),
        "a kind without a schema has no stack"
    );
    let own = target(TargetScope::Series(series), Variant::All);
    host.set_settings_layer(&own, &period(6)).unwrap();
    assert_eq!(series_period(&host, series), Setting::Int(6));
    walk(&host.undo());
    assert_eq!(series_period(&host, series), Setting::Int(5));
    assert_eq!(host.graph().layer(&own.key()), None, "one undo took both");
    walk(&host.redo());
    assert_eq!(series_period(&host, series), Setting::Int(6));
    assert!(host.graph().layer(&own.key()).is_some());
    assert!(matches!(
        host.resolve_settings(Subject::Series(SeriesId(99))),
        Err(StackError::NoSuchSubject(Subject::Series(SeriesId(99))))
    ));
}

#[test]
fn a_series_takes_its_new_owners_layers() {
    let (mut host, chart) = charted("stack-series-owner");
    let series = chart_series(&mut host, Some(Owner::Chart(chart)));
    let second = target(TargetScope::Window(WindowId(2)), Variant::All);
    host.set_settings_layer(&second, &period(11)).unwrap();
    host.set_owner(Subject::Series(series), Some(Owner::Window(WindowId(2))))
        .unwrap();
    let moved = host.graph().series(series).unwrap();
    assert_eq!(moved.owner, Some(Owner::Window(WindowId(2))));
    assert_eq!(series_period(&host, series), Setting::Int(11));
    walk(&host.undo());
    let back = host.graph().series(series).unwrap();
    assert_eq!(back.owner, Some(Owner::Chart(chart)));
    assert_eq!(series_period(&host, series), Setting::Int(20));
    // The graph would refuse these as a series error: the host names the owner.
    for owner in [Owner::Window(WindowId(9)), Owner::Chart(ChartId(99))] {
        let refused = host.set_owner(Subject::Series(series), Some(owner));
        assert!(
            matches!(refused, Err(StackError::Owner(OwnerError::NoSuchOwner(found))) if found == owner),
            "{refused:?}"
        );
    }
    let refused = host.set_owner(Subject::Node(NodeId::from_index(99)), None);
    assert!(matches!(
        refused,
        Err(StackError::NoSuchSubject(Subject::Node(_)))
    ));
}

#[test]
fn a_series_stack_follows_the_graphs_chain() {
    let (mut host, chart) = charted("stack-series-chain");
    host.set_settings_layer(&target(TargetScope::Workspace, Variant::All), &period(9))
        .unwrap();
    for owner in [
        Some(Owner::Chart(chart)),
        Some(Owner::Window(WindowId(2))),
        None,
    ] {
        let series = chart_series(&mut host, owner);
        assert_eq!(
            series_period(&host, series),
            Setting::Int(9),
            "added resolved"
        );
        let stack: Vec<TargetScope> = host
            .settings_stack(Subject::Series(series))
            .unwrap()
            .into_iter()
            .filter(|layer| layer.variant == Variant::All)
            .map(|layer| layer.scope)
            .rev()
            .collect();
        let mut chain: Vec<TargetScope> = host
            .graph()
            .series_layer_scopes(series)
            .unwrap()
            .into_iter()
            .map(super::target_scope)
            .collect();
        chain.push(TargetScope::Defaults);
        assert_eq!(stack, chain, "{owner:?}");
    }
    let unknown = Series {
        kind: "test.none".into(),
        settings_version: None,
        settings: Settings::new().encode().unwrap(),
        inputs: Vec::new(),
        owner: None,
        placements: Vec::new(),
    };
    assert!(matches!(
        host.add_resolved_series(unknown),
        Err(StackError::NoSchema(_))
    ));
}

#[test]
fn a_form_edits_one_layer_of_the_stack() {
    let (mut host, chart) = charted("stack-form");
    let node = host
        .add_resolved(SMA, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();
    let chart_layer = target(TargetScope::Chart(chart), Variant::All);
    host.set_settings_layer(&chart_layer, &period(9)).unwrap();
    host.set_settings_layer(&target(TargetScope::Node(node), Variant::All), &period(12))
        .unwrap();
    let form = host
        .settings_form(Subject::Node(node), &chart_layer, View::Full, None)
        .unwrap();
    let entry = form
        .sections
        .iter()
        .flat_map(|section| &section.entries)
        .find(|entry| entry.field.name == "period")
        .unwrap();
    assert_eq!(entry.value, Setting::Int(12));
    assert!(entry.own, "the chart holds its own period");
    assert_eq!(
        entry.overridden_by,
        Some(16),
        "the node's All layer overrides it"
    );
    let elsewhere = target(TargetScope::Chart(ChartId(99)), Variant::All);
    assert!(matches!(
        host.settings_form(Subject::Node(node), &elsewhere, View::Primary, None),
        Err(StackError::NotInStack(_))
    ));
}

#[test]
fn closing_a_chart_takes_its_layers_and_nodes_and_leaves_the_rest() {
    let (mut host, chart) = charted("stack-close");
    let node = host
        .add_resolved(SMA, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();
    let panel = host
        .add_resolved(SMA, Some(Owner::Window(WindowId(1))), YourDefaults::none())
        .unwrap();
    let chart_layer = target(TargetScope::Chart(chart), Variant::All);
    host.set_settings_layer(&chart_layer, &period(9)).unwrap();
    host.graph_mut().remove_chart(chart).unwrap();
    assert_eq!(host.graph().description(node), None);
    assert_eq!(host.graph().layer(&chart_layer.key()), None);
    assert!(
        resolves(&host, Subject::Node(panel)),
        "a chart's layers reach only the nodes it owns, which go with it"
    );
}

#[test]
fn moving_a_windows_last_chart_closes_it_in_the_group() {
    let (mut host, chart) = charted("stack-last-chart");
    let first = target(TargetScope::Window(WindowId(1)), Variant::All);
    host.set_settings_layer(&first, &period(5)).unwrap();
    host.move_chart(chart, WindowId(1)).unwrap();
    assert!(host.graph().has_window(WindowId(1)), "it didn't leave");
    host.move_chart(chart, WindowId(2)).unwrap();
    assert!(!host.graph().has_window(WindowId(1)));
    assert_eq!(host.graph().layer(&first.key()), None);
    walk(&host.undo());
    assert!(host.graph().has_window(WindowId(1)));
    assert_eq!(host.graph().chart(chart).unwrap().window, WindowId(1));
    assert!(host.graph().layer(&first.key()).is_some());

    let kept = chart_series(&mut host, Some(Owner::Window(WindowId(1))));
    host.move_chart(chart, WindowId(2)).unwrap();
    assert!(host.graph().has_window(WindowId(1)), "its series keeps it");
    walk(&host.undo());
    assert!(host.graph_mut().remove_series(kept).is_some());
    let other = host
        .graph_mut()
        .add_chart(ChartState {
            symbol: "ETHUSDT".into(),
            timeframe: "1h".into(),
            window: WindowId(1),
        })
        .unwrap();
    host.move_chart(chart, WindowId(2)).unwrap();
    assert!(host.graph().has_window(WindowId(1)), "{other} keeps it");
}

#[test]
fn a_node_added_with_its_settings_keeps_them_through_an_edit() {
    let (mut host, _chart) = charted("stack-keeps");
    let node = host
        .add_node(SMA, full(21).encode().unwrap(), YourDefaults::none())
        .unwrap();
    let own = target(TargetScope::Node(node), Variant::All);
    assert_eq!(
        host.graph().layers().count(),
        0,
        "a workspace whose layers no one edits has none to save"
    );
    assert_eq!(
        host.settings_layer(&own).unwrap(),
        Some(LayerValues::Applied(period(21))),
        "the values the stack doesn't give"
    );
    let workspace = target(TargetScope::Workspace, Variant::All);
    host.set_settings_layer(&workspace, &Settings::new().with("column", "open"))
        .unwrap();
    assert_eq!(period_of(&host, node), Setting::Int(21));
    assert!(resolves(&host, Subject::Node(node)));
    assert!(
        host.graph().layer(&own.key()).is_some(),
        "the edit wrote it"
    );
    walk(&host.undo());
    assert_eq!(host.graph().layer(&own.key()), None, "in its group");
    walk(&host.undo());
    assert_eq!(host.graph().description(node), None);
    assert_eq!(
        host.graph().layer(&own.key()),
        None,
        "one undo takes the add and its layer"
    );
}

#[test]
fn a_node_without_an_own_layer_keeps_its_description_through_an_edit() {
    let (mut host, _chart) = charted("stack-seed");
    let description = NodeDescription {
        kind: SMA.into(),
        settings: full(21).encode().unwrap(),
        settings_version: SMA_VERSION,
    };
    // As a workspace saved before version 6 adds it: without an own layer.
    let node = host
        .with_factory(|graph, factory| graph.add_described(description, factory))
        .unwrap();
    let own = target(TargetScope::Node(node), Variant::All);
    assert_eq!(host.graph().layer(&own.key()), None);
    assert_eq!(
        host.settings_layer(&own).unwrap(),
        Some(LayerValues::Applied(period(21))),
        "it reads as its description gives it"
    );
    assert!(resolves(&host, Subject::Node(node)));
    let workspace = target(TargetScope::Workspace, Variant::All);
    host.set_settings_layer(&workspace, &Settings::new().with("column", "open"))
        .unwrap();
    assert_eq!(period_of(&host, node), Setting::Int(21));
    assert!(
        host.graph().layer(&own.key()).is_some(),
        "the edit wrote it"
    );
    walk(&host.undo());
    assert_eq!(host.graph().layer(&own.key()), None, "in its group");
    assert_eq!(period_of(&host, node), Setting::Int(21));
}

#[test]
fn a_replace_keeps_the_nodes_own_layer_up_to_date() {
    let (mut host, chart) = charted("stack-replace-own");
    let node = host
        .add_resolved(SMA, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();
    let own = target(TargetScope::Node(node), Variant::All);
    assert_eq!(
        host.graph().layer(&own.key()),
        None,
        "the stack gives it all"
    );
    let described = |period| NodeDescription {
        kind: SMA.into(),
        settings: full(period).encode().unwrap(),
        settings_version: SMA_VERSION,
    };
    host.replace(node, described(33)).unwrap();
    assert_eq!(
        host.graph().layer(&own.key()),
        None,
        "none to keep up to date"
    );
    assert_eq!(
        host.settings_layer(&own).unwrap(),
        Some(LayerValues::Applied(period(33)))
    );
    host.set_settings_layer(&target(TargetScope::Chart(chart), Variant::All), &period(8))
        .unwrap();
    assert_eq!(period_of(&host, node), Setting::Int(33), "it keeps its own");
    host.replace(node, described(40)).unwrap();
    assert_eq!(
        host.settings_layer(&own).unwrap(),
        Some(LayerValues::Applied(period(40))),
        "the replace keeps the layer the edit wrote up to date"
    );
    host.replace(node, described(8)).unwrap();
    assert_eq!(
        host.graph().layer(&own.key()),
        None,
        "the chart gives it 8, so the own layer goes"
    );
    walk(&host.undo());
    assert!(host.graph().layer(&own.key()).is_some(), "in one step");
}

#[test]
fn an_edit_of_something_missing_makes_no_edit() {
    let (mut host, _chart) = charted("stack-missing");
    let described = NodeDescription {
        kind: SMA.into(),
        settings: full(1).encode().unwrap(),
        settings_version: SMA_VERSION,
    };
    let gone = NodeId::from_index(99);
    assert!(matches!(
        host.replace(gone, described),
        Err(StackError::Replace(ReplaceError::NoSuchNode { node })) if node == gone
    ));
    for owner in [Owner::Chart(ChartId(99)), Owner::Window(WindowId(9))] {
        let refused = host.add_resolved(SMA, Some(owner), YourDefaults::none());
        assert!(
            matches!(
                refused,
                Err(DesktopError::Settings(StackError::Owner(OwnerError::NoSuchOwner(found))))
                    if found == owner
            ),
            "{refused:?}"
        );
    }
    assert_eq!(host.graph().descriptions().count(), 0, "no node was added");
    host.step(Timestamp(1)).unwrap();
    let journal = host.take_journal();
    let edits: Vec<&HostEdit> = journal.steps.iter().flat_map(|step| &step.edits).collect();
    assert!(
        edits.iter().all(|edit| !matches!(
            edit,
            HostEdit::BeginGroup { .. } | HostEdit::EndGroup | HostEdit::Replace { .. }
        )),
        "no group was opened: {edits:?}"
    );
}

#[test]
fn a_value_of_a_layer_is_set_or_reset() {
    let (mut host, chart) = charted("stack-value");
    let node = host
        .add_resolved(SMA, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();
    let chart_layer = target(TargetScope::Chart(chart), Variant::All);
    assert_eq!(host.settings_layer(&chart_layer).unwrap(), None);
    host.set_layer_value(&chart_layer, "period", Some(Setting::Int(8)))
        .unwrap();
    assert_eq!(period_of(&host, node), Setting::Int(8));
    host.set_layer_value(&chart_layer, "column", Some("open".into()))
        .unwrap();
    let Some(LayerValues::Applied(values)) = host.settings_layer(&chart_layer).unwrap() else {
        panic!("the layer reads");
    };
    assert_eq!(values.get("period"), Some(&Setting::Int(8)));
    assert_eq!(values.get("column"), Some(&Setting::from("open")));
    host.set_layer_value(&chart_layer, "period", None).unwrap();
    assert_eq!(period_of(&host, node), Setting::Int(20));
    assert!(
        host.graph().layer(&chart_layer.key()).is_some(),
        "the column stays"
    );
    host.set_layer_value(&chart_layer, "column", None).unwrap();
    assert_eq!(host.graph().layer(&chart_layer.key()), None, "nothing left");
}

#[test]
fn a_layer_the_host_cant_read_is_kept_from_edits() {
    let (mut host, _chart) = charted("stack-unwritable");
    let workspace = target(TargetScope::Workspace, Variant::All);
    let layers = [
        (
            SettingsLayer {
                scope: LayerScope::Workspace,
                version: u32::MAX,
                values: period(3).encode().unwrap(),
            },
            LayerValues::Newer(u32::MAX),
        ),
        (
            SettingsLayer {
                scope: LayerScope::Workspace,
                version: 1,
                values: vec![0xc1],
            },
            LayerValues::Unreadable,
        ),
    ];
    for (layer, read) in layers {
        host.graph_mut()
            .set_layer(workspace.key(), layer.clone())
            .unwrap();
        assert_eq!(host.settings_layer(&workspace).unwrap(), Some(read));
        assert!(matches!(
            host.set_layer_value(&workspace, "period", Some(Setting::Int(4))),
            Err(StackError::Unwritable(_))
        ));
        assert!(matches!(
            host.set_settings_layer(&workspace, &period(4)),
            Err(StackError::Unwritable(_))
        ));
        assert_eq!(host.graph().layer(&workspace.key()), Some(&layer));
        host.set_settings_layer(&workspace, &Settings::new())
            .unwrap();
        assert_eq!(
            host.graph().layer(&workspace.key()),
            None,
            "removing it works"
        );
    }
}

#[test]
fn an_edit_replaces_no_node_if_one_doesnt_build() {
    let mut host = host(&empty_folder("stack-refused-two"));
    let alert = wasm("achart-plugin-alert");
    let manifest = read_manifest(&alert).unwrap();
    host.load_plugin(&alert, &manifest.permissions).unwrap();
    let first = host
        .add_resolved(ALERT, None, YourDefaults::none())
        .unwrap();
    let second = host
        .add_resolved(ALERT, None, YourDefaults::none())
        .unwrap();
    let alert_target = |scope| LayerTarget {
        plugin: ALERT.into(),
        scope,
        variant: Variant::All,
    };
    host.set_settings_layer(
        &alert_target(TargetScope::Node(first)),
        &Settings::new().with("text", "fine"),
    )
    .unwrap();
    let before: Vec<NodeDescription> = [first, second]
        .map(|node| host.graph().description(node).unwrap().clone())
        .to_vec();
    // The first builds with the new webhook and its own text; the second takes the `{`.
    let values = Settings::new()
        .with("text", "{")
        .with("webhook", "https://example.com/hook");
    let refused = host.set_settings_layer(&alert_target(TargetScope::Workspace), &values);
    assert!(
        matches!(refused, Err(StackError::Build { node, .. }) if node == second),
        "{refused:?}"
    );
    let after: Vec<NodeDescription> = [first, second]
        .map(|node| host.graph().description(node).unwrap().clone())
        .to_vec();
    assert_eq!(after, before, "neither was replaced");
}

#[test]
fn a_stack_error_says_what_went_wrong() {
    let node = NodeId::from_index(2);
    let both = Variant::Both {
        symbol: "BTC".into(),
        timeframe: "1h".into(),
    };
    let cases = [
        (
            StackError::NoSuchSubject(Subject::Node(node)),
            "the graph has no node 2".to_owned(),
        ),
        (
            StackError::NoSuchSubject(Subject::Series(SeriesId(3))),
            "the graph has no series 3".to_owned(),
        ),
        (
            StackError::NoSchema("test.none".into()),
            "`test.none` has no settings schema loaded".to_owned(),
        ),
        (
            StackError::WrongPlugin(target(
                TargetScope::Chart(ChartId(1)),
                Variant::Symbol("BTC".into()),
            )),
            "chart 1 for BTC is of another plugin".to_owned(),
        ),
        (
            StackError::NotInStack(target(
                TargetScope::Workspace,
                Variant::Timeframe("1h".into()),
            )),
            "the workspace at 1h doesn't reach it".to_owned(),
        ),
        (
            StackError::TooLarge { len: 70_000 },
            format!("the values take 70000 bytes, more than {MAX_LAYER_BYTES}"),
        ),
        (
            StackError::Unencodable,
            "the values are too large to encode".to_owned(),
        ),
        (
            StackError::Unwritable(target(TargetScope::Defaults, both)),
            "your defaults for BTC at 1h is from a newer version or doesn't read, so an edit \
             would lose it"
                .to_owned(),
        ),
        (
            StackError::Build {
                node,
                error: achart_core::NodeError {
                    message: "no".into(),
                },
            },
            "node 2 didn't build: no".to_owned(),
        ),
    ];
    for (error, expected) in cases {
        assert_eq!(error.to_string(), expected);
    }
}

#[test]
fn an_overridden_replace_names_the_layer() {
    let overridden = StackError::Overridden {
        field: "period".into(),
        target: target(
            TargetScope::Node(NodeId::from_index(2)),
            Variant::Timeframe("1h".into()),
        ),
    };
    assert_eq!(
        overridden.to_string(),
        "node 2 at 1h overrides `period`, which the replace sets"
    );
}

#[test]
fn a_stack_error_passes_on_what_the_graph_said() {
    let node = NodeId::from_index(2);
    let cases = [
        (
            StackError::Layer(LayerError::EmptyKey),
            LayerError::EmptyKey.to_string(),
        ),
        (
            StackError::Chart(ChartError::NoSuchChart(ChartId(4))),
            ChartError::NoSuchChart(ChartId(4)).to_string(),
        ),
        (
            StackError::Owner(OwnerError::NoSuchNode(node)),
            OwnerError::NoSuchNode(node).to_string(),
        ),
        (
            StackError::Replace(ReplaceError::NoSuchNode { node }),
            ReplaceError::NoSuchNode { node }.to_string(),
        ),
        (
            StackError::Series(achart_core::SeriesError::NoSuchSeries(SeriesId(5))),
            achart_core::SeriesError::NoSuchSeries(SeriesId(5)).to_string(),
        ),
    ];
    for (error, expected) in cases {
        assert_eq!(error.to_string(), expected);
    }
}

#[test]
fn a_target_names_its_scope() {
    let node = NodeId::from_index(2);
    let cases = [
        (
            StackError::NotInStack(target(TargetScope::Node(node), Variant::All)),
            "node 2 doesn't reach it".to_owned(),
        ),
        (
            StackError::NotInStack(target(TargetScope::Window(WindowId(6)), Variant::All)),
            "window 6 doesn't reach it".to_owned(),
        ),
        (
            StackError::NotInStack(target(TargetScope::Series(SeriesId(7)), Variant::All)),
            "series 7 doesn't reach it".to_owned(),
        ),
    ];
    for (error, expected) in cases {
        assert_eq!(error.to_string(), expected);
    }
}

#[test]
fn an_edit_reaches_only_the_nodes_its_scope_covers() {
    // An edit writes the own layer of each node and series it reaches, and of no other. Each
    // edit runs on a fresh host, so one edit's layers don't stand in for another's.
    let edits = [
        (TargetScope::Chart(ChartId(0)), vec![0]),
        (TargetScope::Window(WindowId(1)), vec![0, 1]),
        (TargetScope::Window(WindowId(2)), vec![2, 3, 5]),
        (TargetScope::Workspace, vec![0, 1, 2, 3, 4, 5]),
    ];
    for (scope, reached) in edits {
        let (mut host, chart) = charted("stack-reach");
        let other = host
            .graph_mut()
            .add_chart(ChartState {
                symbol: "ETHUSDT".into(),
                timeframe: "1h".into(),
                window: WindowId(2),
            })
            .unwrap();
        let mut add = |owner| {
            let description = NodeDescription {
                kind: SMA.into(),
                settings: full(21).encode().unwrap(),
                settings_version: SMA_VERSION,
            };
            let node = host.add_started(description, owner, Vec::new()).unwrap();
            target(TargetScope::Node(node), Variant::All)
        };
        // 0 in the chart in window 1, 1 in window 1, 2 in window 2, 3 in the chart in window
        // 2, 4 with no owner, and 5 a series in window 2.
        let mut owns = vec![
            add(Some(Owner::Chart(chart))),
            add(Some(Owner::Window(WindowId(1)))),
            add(Some(Owner::Window(WindowId(2)))),
            add(Some(Owner::Chart(other))),
            add(None),
        ];
        let series = host
            .graph_mut()
            .add_series(Series {
                kind: SMA.into(),
                settings_version: None,
                settings: full(21).encode().unwrap(),
                inputs: Vec::new(),
                owner: Some(Owner::Window(WindowId(2))),
                placements: Vec::new(),
            })
            .unwrap();
        owns.push(target(TargetScope::Series(series), Variant::All));
        let open = Settings::new().with("column", "open");
        host.set_settings_layer(&target(scope.clone(), Variant::All), &open)
            .unwrap();
        let written: Vec<usize> = owns
            .iter()
            .enumerate()
            .filter(|(_, own)| host.graph().layer(&own.key()).is_some())
            .map(|(index, _)| index)
            .collect();
        assert_eq!(written, reached, "{scope:?}");
    }
}

#[test]
fn a_series_moved_to_an_owner_without_layers_keeps_its_settings() {
    let (mut host, chart) = charted("stack-series-bare-move");
    let series = chart_series(&mut host, Some(Owner::Chart(chart)));
    let before = host.graph().series(series).unwrap().settings.clone();
    host.set_owner(Subject::Series(series), Some(Owner::Window(WindowId(2))))
        .unwrap();
    let moved = host.graph().series(series).unwrap();
    assert_eq!(moved.owner, Some(Owner::Window(WindowId(2))));
    assert_eq!(moved.settings, before, "no layer changes them");
    walk(&host.undo());
    assert_eq!(
        host.graph().series(series).unwrap().owner,
        Some(Owner::Chart(chart)),
        "one undo takes the move back"
    );
}

#[test]
fn a_seed_keeps_out_what_the_subjects_own_variants_give() {
    let (mut host, chart) = charted("stack-own-variant");
    let node = host
        .add_resolved(SMA, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();
    let series = chart_series(&mut host, Some(Owner::Chart(chart)));
    let hourly = Variant::Timeframe("1h".into());
    for scope in [TargetScope::Node(node), TargetScope::Series(series)] {
        host.set_settings_layer(&target(scope, hourly.clone()), &period(50))
            .unwrap();
    }
    assert_eq!(period_of(&host, node), Setting::Int(50));
    assert_eq!(series_period(&host, series), Setting::Int(50));

    host.set_chart_timeframe(chart, "4h".into()).unwrap();
    assert_eq!(
        period_of(&host, node),
        Setting::Int(20),
        "1h's 50 stays at 1h"
    );
    assert_eq!(series_period(&host, series), Setting::Int(20));
    for scope in [TargetScope::Node(node), TargetScope::Series(series)] {
        let own = target(scope, Variant::All);
        assert_eq!(host.graph().layer(&own.key()), None, "nothing to seed");
    }
    host.set_chart_timeframe(chart, "1h".into()).unwrap();
    assert_eq!(period_of(&host, node), Setting::Int(50));
    assert_eq!(series_period(&host, series), Setting::Int(50));
}

#[test]
fn a_replace_an_own_variant_overrides_is_refused() {
    let (mut host, chart) = charted("stack-replace-overridden");
    let node = host
        .add_resolved(SMA, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();
    let all = target(TargetScope::Node(node), Variant::All);
    let hourly = target(TargetScope::Node(node), Variant::Timeframe("1h".into()));
    host.set_settings_layer(&hourly, &period(50)).unwrap();
    let described = |period| NodeDescription {
        kind: SMA.into(),
        settings: full(period).encode().unwrap(),
        settings_version: SMA_VERSION,
    };
    for own_all in [None, Some(30)] {
        if let Some(value) = own_all {
            host.set_settings_layer(&all, &period(value)).unwrap();
        }
        let before = host.graph().description(node).unwrap().clone();
        let layer = host.graph().layer(&all.key()).cloned();
        let refused = host.replace(node, described(21));
        assert!(
            matches!(
                &refused,
                Err(StackError::Overridden { field, target }) if field == "period" && *target == hourly
            ),
            "{own_all:?}: {refused:?}"
        );
        assert_eq!(host.graph().description(node), Some(&before), "no replace");
        assert_eq!(host.graph().layer(&all.key()).cloned(), layer);
        host.replace(node, described(50)).unwrap();
        assert!(resolves(&host, Subject::Node(node)), "{own_all:?}");
    }
}

#[test]
fn a_replace_keeps_an_own_layer_the_host_cant_read() {
    let (mut host, _chart) = charted("stack-replace-unwritable");
    let node = host.add_resolved(SMA, None, YourDefaults::none()).unwrap();
    let own = target(TargetScope::Node(node), Variant::All);
    let newer = SettingsLayer {
        scope: LayerScope::Node(node),
        version: u32::MAX,
        values: period(3).encode().unwrap(),
    };
    host.graph_mut()
        .set_layer(own.key(), newer.clone())
        .unwrap();
    let before = host.graph().description(node).unwrap().clone();
    let replaced = NodeDescription {
        kind: SMA.into(),
        settings: full(9).encode().unwrap(),
        settings_version: SMA_VERSION,
    };
    assert!(matches!(
        host.replace(node, replaced),
        Err(StackError::Unwritable(found)) if found == own
    ));
    assert_eq!(host.graph().layer(&own.key()), Some(&newer));
    assert_eq!(host.graph().description(node), Some(&before));
}

mod opening;
mod presets;
