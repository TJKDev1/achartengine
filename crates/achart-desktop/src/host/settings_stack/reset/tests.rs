use std::fs;
use std::path::{Path, PathBuf};

use achart_abi::{Setting, Settings, SettingsCodec};
use achart_core::{ChartId, ChartState, NodeId, Owner, Series, SeriesId, Walked, WindowId};

use super::{ChartReset, target_in};
use crate::YourDefaults;
use crate::host::tests::{host, wasm};
use crate::host::{DefaultsError, LayerTarget, TargetScope, Variant};
use crate::tests::empty_folder;
use crate::{Host, Preferences, PreferencesError};

const SMA: &str = "achart.sma";

/// Three charts in window 1, each with an SMA node: `reset`, the one a test resets, shows
/// `BTCUSDT` at `1h`; `same_symbol` shows `BTCUSDT` at `4h`; `same_timeframe` shows `ETHUSDT`
/// at `1h`.
struct Charts {
    host: Host,
    path: PathBuf,
    reset: ChartId,
    same_symbol: ChartId,
    same_timeframe: ChartId,
    node: NodeId,
    same_symbol_node: NodeId,
    same_timeframe_node: NodeId,
}

fn setup(name: &str) -> Charts {
    let folder = empty_folder(name);
    let mut host = host(&folder);
    host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    assert!(host.graph_mut().add_window(WindowId(1)));
    let mut chart = |symbol: &str, timeframe: &str| {
        let chart = host
            .graph_mut()
            .add_chart(ChartState {
                symbol: symbol.into(),
                timeframe: timeframe.into(),
                window: WindowId(1),
            })
            .unwrap();
        let node = host
            .add_resolved(SMA, Some(Owner::Chart(chart)), YourDefaults::none())
            .unwrap();
        (chart, node)
    };
    let (reset, node) = chart("BTCUSDT", "1h");
    let (same_symbol, same_symbol_node) = chart("BTCUSDT", "4h");
    let (same_timeframe, same_timeframe_node) = chart("ETHUSDT", "1h");
    Charts {
        host,
        path: folder.join("preferences.toml"),
        reset,
        same_symbol,
        same_timeframe,
        node,
        same_symbol_node,
        same_timeframe_node,
    }
}

fn target(scope: TargetScope, variant: Variant) -> LayerTarget {
    LayerTarget {
        plugin: SMA.into(),
        scope,
        variant,
    }
}

fn set_period(host: &mut Host, target: &LayerTarget, period: i64) {
    host.set_layer_value(target, "period", Some(Setting::Int(period)))
        .unwrap();
}

fn period_of(host: &Host, node: NodeId) -> Setting {
    let description = host.graph().description(node).unwrap();
    Settings::decode(&description.settings)
        .unwrap()
        .get("period")
        .cloned()
        .unwrap()
}

fn series_period(host: &Host, series: SeriesId) -> Setting {
    let series = host.graph().series(series).unwrap();
    Settings::decode(&series.settings)
        .unwrap()
        .get("period")
        .cloned()
        .unwrap()
}

fn default_period(host: &Host) -> Setting {
    let schema = host.schema_of(SMA).unwrap();
    schema.field("period").unwrap().default_value()
}

/// The period new nodes start with, read from the file at `path`.
fn file_period(host: &Host, path: &Path) -> Setting {
    let schema = host.schema_of(SMA).unwrap();
    let preferences = Preferences::open(path).unwrap();
    preferences
        .plugin(SMA, schema)
        .get("period")
        .cloned()
        .unwrap()
}

/// The keys of every layer the graph holds.
fn layer_keys(host: &Host) -> Vec<Vec<u8>> {
    host.graph().layers().map(|(key, _)| key.to_vec()).collect()
}

/// Clears the history, so a test can tell whether an edit left a step.
fn forget_history(host: &mut Host) {
    host.graph_mut().set_undo_limit(0);
    host.graph_mut().set_undo_limit(100);
}

/// The layers a reset of the chart showing `BTCUSDT` at `1h` removes, and the ones it keeps,
/// each set to a period of its own.
struct Rules {
    removed: Vec<LayerTarget>,
    kept: Vec<LayerTarget>,
}

fn set_rules(charts: &mut Charts) -> Rules {
    let btc = || Variant::Symbol("BTCUSDT".into());
    let one_hour = || Variant::Timeframe("1h".into());
    let removed = vec![
        target(TargetScope::Defaults, btc()),
        target(TargetScope::Workspace, one_hour()),
        target(
            TargetScope::Window(WindowId(1)),
            Variant::Both {
                symbol: "BTCUSDT".into(),
                timeframe: "1h".into(),
            },
        ),
        target(TargetScope::Chart(charts.reset), Variant::All),
        // A chart's rule for another symbol is still the chart's.
        target(
            TargetScope::Chart(charts.reset),
            Variant::Symbol("ETHUSDT".into()),
        ),
        target(TargetScope::Node(charts.node), Variant::All),
        target(TargetScope::Node(charts.node), one_hour()),
    ];
    let kept = vec![
        target(TargetScope::Defaults, Variant::All),
        target(TargetScope::Workspace, Variant::All),
        target(TargetScope::Workspace, Variant::Timeframe("4h".into())),
        target(
            TargetScope::Workspace,
            Variant::Both {
                symbol: "BTCUSDT".into(),
                timeframe: "4h".into(),
            },
        ),
        target(TargetScope::Window(WindowId(1)), Variant::All),
        target(TargetScope::Chart(charts.same_symbol), Variant::All),
        target(TargetScope::Node(charts.same_timeframe_node), btc()),
    ];
    for (period, target) in (5..).zip(removed.iter().chain(&kept)) {
        set_period(&mut charts.host, target, period);
    }
    Rules { removed, kept }
}

fn sorted(mut targets: Vec<LayerTarget>) -> Vec<LayerTarget> {
    targets.sort_by_key(LayerTarget::key);
    targets
}

#[test]
fn a_reset_removes_the_values_that_apply_to_the_chart_and_keeps_the_rest() {
    let mut charts = setup("reset-exact");
    let rules = set_rules(&mut charts);
    let host = &mut charts.host;
    let same_symbol_period = period_of(host, charts.same_symbol_node);
    let window_period = Setting::Int(50);
    let window = target(TargetScope::Window(WindowId(1)), Variant::All);
    set_period(host, &window, 50);
    let _held = host.set_preferences(Preferences::open(&charts.path).unwrap());
    let preview = host.chart_reset(charts.reset).unwrap();
    assert!(
        !preview.is_empty(),
        "a chart with values has something to reset"
    );

    let reset = host.reset_chart(charts.reset).unwrap();

    assert_eq!(reset, preview, "the reset removes what the preview lists");
    assert_eq!(
        reset.layers,
        sorted(rules.removed.clone()),
        "the reset lists what it removed"
    );
    assert_eq!(
        reset.other_charts,
        vec![charts.same_symbol, charts.same_timeframe],
        "the symbol and timeframe rules reach the other charts"
    );
    for target in &rules.removed {
        assert!(
            host.graph().layer(&target.key()).is_none(),
            "{target} is removed"
        );
    }
    for target in &rules.kept {
        assert!(
            host.graph().layer(&target.key()).is_some(),
            "{target} stays"
        );
    }
    assert_eq!(
        period_of(host, charts.node),
        window_period,
        "the chart's node resolves from the window's values for every chart"
    );
    assert_eq!(
        period_of(host, charts.same_symbol_node),
        same_symbol_period,
        "another chart's own values stay"
    );
    assert_eq!(
        period_of(host, charts.same_timeframe_node),
        window_period,
        "a node on another chart loses the workspace's 1h rule"
    );
    assert_eq!(host.graph().undo_label(), Some("Reset chart"));
}

#[test]
fn an_undo_restores_the_layers_and_the_nodes_and_a_redo_resets_again() {
    let mut charts = setup("reset-undo");
    set_rules(&mut charts);
    let host = &mut charts.host;
    let layers = layer_keys(host);
    let periods = [charts.node, charts.same_timeframe_node].map(|node| period_of(host, node));
    let _held = host.set_preferences(Preferences::open(&charts.path).unwrap());
    host.reset_chart(charts.reset).unwrap();
    let after = layer_keys(host);

    let undone = host.undo_with_preferences().unwrap();
    let Walked::Step { label, .. } = undone else {
        panic!("the undo walked nothing");
    };
    assert_eq!(label.as_deref(), Some("Reset chart"));
    assert_eq!(layer_keys(host), layers, "the undo puts every layer back");
    assert_eq!(
        [charts.node, charts.same_timeframe_node].map(|node| period_of(host, node)),
        periods,
        "the undo puts the nodes back, on this chart and the other"
    );

    let redone = host.redo_with_preferences().unwrap();
    assert!(redone.is_step(), "the redo walked nothing");
    assert_eq!(layer_keys(host), after, "the redo removes them again");
}

#[test]
fn a_reset_removes_values_a_description_gives_and_resets_the_charts_series() {
    let mut charts = setup("reset-seeded");
    let host = &mut charts.host;
    let chart_layer = target(TargetScope::Chart(charts.reset), Variant::All);
    set_period(host, &chart_layer, 30);
    // The layer gone without a replace, as in a workspace saved before version 6: the node's
    // description holds 30 and no layer gives it.
    drop(host.graph_mut().remove_layer(&chart_layer.key()));
    let mut add_series = |owner: ChartId| {
        host.add_resolved_series(Series {
            kind: SMA.into(),
            settings_version: None,
            settings: Vec::new(),
            inputs: Vec::new(),
            owner: Some(Owner::Chart(owner)),
            placements: Vec::new(),
        })
        .unwrap()
    };
    let series = add_series(charts.reset);
    let other_series = add_series(charts.same_symbol);
    let series_layer = target(TargetScope::Series(series), Variant::All);
    let other_series_layer = target(TargetScope::Series(other_series), Variant::All);
    set_period(host, &series_layer, 40);
    set_period(host, &other_series_layer, 45);
    let _held = host.set_preferences(Preferences::open(&charts.path).unwrap());

    let reset = host.reset_chart(charts.reset).unwrap();

    let node_layer = target(TargetScope::Node(charts.node), Variant::All);
    assert_eq!(reset.layers, sorted(vec![node_layer, series_layer]));
    assert!(reset.other_charts.is_empty(), "{:?}", reset.other_charts);
    let default = default_period(host);
    assert_eq!(period_of(host, charts.node), default);
    assert_eq!(series_period(host, series), default);
    assert!(
        host.graph().layer(&other_series_layer.key()).is_some(),
        "a series on another chart keeps its own layer"
    );
    assert_eq!(series_period(host, other_series), Setting::Int(45));
}

#[test]
fn a_windows_rule_reaches_the_charts_in_that_window_only() {
    let mut charts = setup("reset-window");
    let host = &mut charts.host;
    assert!(host.graph_mut().add_window(WindowId(2)));
    let elsewhere = host
        .graph_mut()
        .add_chart(ChartState {
            symbol: "BTCUSDT".into(),
            timeframe: "1h".into(),
            window: WindowId(2),
        })
        .unwrap();
    let one_hour = || Variant::Timeframe("1h".into());
    let here = target(TargetScope::Window(WindowId(1)), one_hour());
    let there = target(TargetScope::Window(WindowId(2)), one_hour());
    set_period(host, &here, 30);
    set_period(host, &there, 40);

    let reset = host.chart_reset(charts.reset).unwrap();

    assert_eq!(reset.layers, vec![here], "window 2's rule stays");
    assert_eq!(
        reset.other_charts,
        vec![charts.same_timeframe],
        "the chart at 1h in window 2 isn't reached: {elsewhere}"
    );
}

#[test]
fn a_chart_with_nothing_to_reset_leaves_no_step_and_doesnt_read_the_file() {
    let mut charts = setup("reset-nothing");
    let host = &mut charts.host;
    forget_history(host);
    // A folder where the file is, which can't be read.
    fs::create_dir_all(&charts.path).unwrap();
    let _held = host.set_preferences(Preferences::empty(&charts.path));

    let preview = host.chart_reset(charts.reset).unwrap();
    assert!(preview.is_empty(), "{preview:?}");
    let reset = host.reset_chart(charts.reset).unwrap();
    assert_eq!(reset, ChartReset::default());
    assert!(!host.graph().can_undo(), "a reset of nothing is no step");
}

#[test]
fn a_reset_of_no_such_chart_is_refused() {
    let mut charts = setup("reset-no-chart");
    let _held = charts
        .host
        .set_preferences(Preferences::open(&charts.path).unwrap());
    let error = charts.host.reset_chart(ChartId(99)).unwrap_err();
    assert!(matches!(error, DefaultsError::Stack(_)), "{error:?}");
}

/// Your defaults' rules in the file at `path`, each with its period, which the preferences the
/// host holds read the same.
fn rule_periods(host: &Host, path: &Path) -> Vec<(Variant, Option<Setting>)> {
    let in_file = periods(host, &Preferences::open(path).unwrap());
    assert_eq!(
        periods(host, host.preferences().unwrap()),
        in_file,
        "the host's preferences are the file's"
    );
    in_file
}

/// Your defaults' rules in `preferences`, each with its period.
fn periods(host: &Host, preferences: &Preferences) -> Vec<(Variant, Option<Setting>)> {
    let schema = host.schema_of(SMA).unwrap();
    preferences
        .your_defaults(SMA, schema)
        .variants
        .into_iter()
        .map(|(variant, values)| (variant, values.get("period").cloned()))
        .collect()
}

/// Sets in the file your defaults' period for the SMA to 12, a rule of 9 for the reset chart's
/// timeframe and one of 5 for another, and a chart layer of 30 for the reset to remove.
fn with_file_rule(charts: &mut Charts) {
    let _held = charts
        .host
        .set_preferences(Preferences::open(&charts.path).unwrap());
    for (variant, period) in [
        (Variant::All, 12),
        (Variant::Timeframe("1h".into()), 9),
        (Variant::Timeframe("15m".into()), 5),
    ] {
        charts
            .host
            .set_your_defaults(SMA, &variant, &[("period", Some(Setting::Int(period)))])
            .unwrap();
    }
    let chart_layer = target(TargetScope::Chart(charts.reset), Variant::All);
    set_period(&mut charts.host, &chart_layer, 30);
    forget_history(&mut charts.host);
}

fn other_rule() -> (Variant, Option<Setting>) {
    (Variant::Timeframe("15m".into()), Some(Setting::Int(5)))
}

#[test]
fn a_reset_takes_the_charts_rules_out_of_the_file_and_an_undo_puts_them_back() {
    let mut charts = setup("reset-file-undo");
    with_file_rule(&mut charts);
    let host = &mut charts.host;
    let hour = (Variant::Timeframe("1h".into()), Some(Setting::Int(9)));
    assert_eq!(
        rule_periods(host, &charts.path),
        [other_rule(), hour.clone()]
    );
    let layers = layer_keys(host);

    let reset = host.reset_chart(charts.reset).unwrap();
    assert!(
        reset.layers.contains(&target(
            TargetScope::Defaults,
            Variant::Timeframe("1h".into())
        )),
        "the workspace's copy of the rule goes too: {reset:?}"
    );
    assert_eq!(
        rule_periods(host, &charts.path),
        [other_rule()],
        "the reset takes the chart's rule out of the file and keeps the other"
    );
    assert_eq!(
        file_period(host, &charts.path),
        Setting::Int(12),
        "your defaults for every timeframe stay"
    );
    assert_eq!(
        period_of(host, charts.node),
        Setting::Int(12),
        "the node resolves from what is left"
    );
    assert_eq!(
        period_of(host, charts.same_timeframe_node),
        Setting::Int(12),
        "the rule also left the other chart at that timeframe"
    );

    let undone = host.undo_with_preferences().unwrap();
    assert!(undone.is_step(), "the undo walked nothing");
    assert_eq!(
        rule_periods(host, &charts.path),
        [other_rule(), hour.clone()],
        "the undo puts the rule back in the file"
    );
    assert_eq!(layer_keys(host), layers, "the undo puts the layers back");
    assert_eq!(period_of(host, charts.node), Setting::Int(30));
    assert_eq!(period_of(host, charts.same_timeframe_node), Setting::Int(9));

    let redone = host.redo_with_preferences().unwrap();
    assert!(redone.is_step(), "the redo walked nothing");
    assert_eq!(
        rule_periods(host, &charts.path),
        [other_rule()],
        "the redo takes it out again"
    );
}

#[test]
fn a_file_that_cant_be_written_leaves_everything_as_it_was() {
    let mut charts = setup("reset-file-unwritable");
    with_file_rule(&mut charts);
    let host = &mut charts.host;
    let layers = layer_keys(host);
    // A folder where the file was, which reads as an error.
    fs::remove_file(&charts.path).unwrap();
    fs::create_dir(&charts.path).unwrap();

    let error = host.reset_chart(charts.reset).unwrap_err();

    assert!(matches!(error, DefaultsError::Preferences(_)), "{error:?}");
    assert_eq!(layer_keys(host), layers, "the layers are put back");
    assert_eq!(
        period_of(host, charts.node),
        Setting::Int(30),
        "the node's replace is taken back"
    );
    assert!(!host.graph().can_undo(), "nothing is left to undo");
}

#[test]
fn a_key_reads_back_as_its_target_of_its_scope_only() {
    let variants = [
        Variant::All,
        Variant::Timeframe("1h".into()),
        Variant::Symbol("BTC,USDT".into()),
        Variant::Both {
            symbol: "BTCUSDT".into(),
            timeframe: "1h".into(),
        },
    ];
    for variant in variants {
        let chart = target(TargetScope::Chart(ChartId(3)), variant);
        let key = chart.key();
        assert_eq!(
            target_in(&key, TargetScope::Chart(ChartId(3))),
            Some(chart.clone()),
            "{chart} reads back"
        );
        assert_eq!(
            target_in(&key, TargetScope::Chart(ChartId(4))),
            None,
            "{chart} isn't another chart's"
        );
        assert_eq!(
            target_in(&key, TargetScope::Workspace),
            None,
            "{chart} isn't the workspace's"
        );
    }
    let mut longer = target(TargetScope::Workspace, Variant::All).key();
    longer.extend_from_slice(b"1:x,");
    assert_eq!(
        target_in(&longer, TargetScope::Workspace),
        None,
        "extra parts"
    );
}

#[test]
fn a_reset_without_preferences_is_refused() {
    let mut charts = setup("reset-not-held");
    forget_history(&mut charts.host);
    let error = charts.host.reset_chart(charts.reset).unwrap_err();
    assert!(
        matches!(error, DefaultsError::Preferences(PreferencesError::NotHeld)),
        "{error:?}"
    );
    assert!(
        !charts.host.graph().can_undo(),
        "the refused reset left no step"
    );
}
