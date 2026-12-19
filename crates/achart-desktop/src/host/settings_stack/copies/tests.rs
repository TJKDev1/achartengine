use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use achart_abi::{Setting, Settings, SettingsCodec};
use achart_core::{ChartId, ChartState, NodeId, Owner, Walked, WindowId};
use achart_host::LayerValues;

use crate::host::tests::{host, wasm};
use crate::host::{LayerTarget, TargetScope, Variant};
use crate::tests::empty_folder;
use crate::{Host, Preferences, YourDefaults};

const SMA: &str = "achart.sma";

/// A host with the SMA plugin loaded and a chart on BTCUSDT at 1h in window 1, and the path of
/// the preferences file in `folder`.
fn setup(name: &str) -> (Host, ChartId, PathBuf) {
    let folder = empty_folder(name);
    fs::create_dir_all(&folder).unwrap();
    let mut host = host(&folder);
    host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    let graph = host.graph_mut();
    assert!(graph.add_window(WindowId(1)));
    let chart = graph
        .add_chart(ChartState {
            symbol: "BTCUSDT".into(),
            timeframe: "1h".into(),
            window: WindowId(1),
        })
        .unwrap();
    (host, chart, folder.join("preferences.toml"))
}

/// Writes a preferences file with your defaults for the SMA: `all` for every symbol and
/// timeframe, and `hour` for 1h if it's given.
fn write_defaults(path: &Path, all: i64, hour: Option<i64>) -> Preferences {
    let mut text = format!(
        "version = 2\n[settings-versions]\n\"{SMA}\" = 1\n[plugin.\"{SMA}\"]\nperiod = {all}\n"
    );
    if let Some(hour) = hour {
        writeln!(text, "[plugin.\"{SMA}\".timeframe.\"1h\"]\nperiod = {hour}").unwrap();
    }
    fs::write(path, text).unwrap();
    Preferences::open(path).unwrap()
}

/// Your defaults for the SMA in the host's preferences.
fn saved_defaults(host: &Host) -> crate::SavedDefaults {
    host.preferences()
        .unwrap()
        .your_defaults(SMA, host.schema_of(SMA).unwrap())
}

/// The period the workspace's copy holds for `variant`, if it holds one.
fn copy_period(host: &Host, variant: Variant) -> Option<Setting> {
    let target = LayerTarget {
        plugin: SMA.into(),
        scope: TargetScope::Defaults,
        variant,
    };
    match host.settings_layer(&target).unwrap() {
        None => None,
        Some(LayerValues::Applied(values)) => values.get("period").cloned(),
        Some(other) => panic!("the copy doesn't read: {other:?}"),
    }
}

/// Undoes a step, which there must be.
fn undo(host: &mut Host) {
    let walked = host.undo();
    assert!(matches!(walked, Ok(Walked::Step { .. })), "{walked:?}");
}

/// The variant for the 1h timeframe.
fn hour() -> Variant {
    Variant::Timeframe("1h".into())
}

/// The period `node`'s description holds.
fn node_period(host: &Host, node: NodeId) -> Option<Setting> {
    let description = host.graph().description(node).unwrap();
    Settings::decode(&description.settings)
        .unwrap()
        .get("period")
        .cloned()
}

#[test]
fn the_first_resolved_node_takes_the_copy_in_its_undo_step() {
    let (mut host, chart, path) = setup("copy-add-resolved");
    let _held = host.set_preferences(write_defaults(&path, 12, Some(5)));
    let saved = saved_defaults(&host);
    let owner = Some(Owner::Chart(chart));

    let node = host
        .add_resolved(SMA, owner, saved.as_your_defaults())
        .unwrap();
    assert_eq!(copy_period(&host, Variant::All), Some(Setting::Int(12)));
    assert_eq!(
        copy_period(&host, hour()),
        Some(Setting::Int(5)),
        "the copy keeps the file's variants"
    );
    assert_eq!(
        node_period(&host, node),
        Some(Setting::Int(5)),
        "the node resolves over the copy, its 1h variant included"
    );

    let _held = host.set_preferences(write_defaults(&path, 40, None));
    let second = host
        .add_resolved(SMA, owner, saved_defaults(&host).as_your_defaults())
        .unwrap();
    assert_eq!(
        copy_period(&host, Variant::All),
        Some(Setting::Int(12)),
        "a second node takes no copy"
    );
    assert_eq!(node_period(&host, second), Some(Setting::Int(5)));

    undo(&mut host);
    undo(&mut host);
    assert_eq!(host.graph().descriptions().count(), 0);
    assert_eq!(
        copy_period(&host, Variant::All),
        None,
        "the undo of the first add takes the copy back with it"
    );
    assert_eq!(copy_period(&host, hour()), None);
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn the_first_node_added_with_its_settings_takes_the_copy() {
    let (mut host, chart, path) = setup("copy-add-node");
    let _held = host.set_preferences(write_defaults(&path, 12, None));
    let saved = saved_defaults(&host);
    let settings = Settings::new().with("column", "close").with("period", 3);

    let node = host
        .add_node(SMA, settings.encode().unwrap(), saved.as_your_defaults())
        .unwrap();
    assert_eq!(
        node_period(&host, node),
        Some(Setting::Int(3)),
        "the node keeps the settings it's given"
    );
    assert_eq!(copy_period(&host, Variant::All), Some(Setting::Int(12)));
    let resolved = host
        .add_resolved(SMA, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();
    assert_eq!(
        node_period(&host, resolved),
        Some(Setting::Int(12)),
        "a node added after it resolves over the copy"
    );

    undo(&mut host);
    undo(&mut host);
    assert_eq!(copy_period(&host, Variant::All), None);
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

/// A host as `setup` makes it, with an SMA node on its chart that took a copy of your defaults
/// for every symbol and timeframe of 12 and for 1h of 5.
fn with_copy(name: &str) -> (Host, NodeId, PathBuf) {
    let (mut host, chart, path) = setup(name);
    let _held = host.set_preferences(write_defaults(&path, 12, Some(5)));
    let saved = saved_defaults(&host);
    let node = host
        .add_resolved(SMA, Some(Owner::Chart(chart)), saved.as_your_defaults())
        .unwrap();
    assert!(host.outdated_defaults_copies().is_empty());
    (host, node, path)
}

#[test]
fn a_workspace_that_took_no_copy_lists_none() {
    let (mut host, _, path) = setup("copy-outdated-none");
    let _held = host.set_preferences(write_defaults(&path, 12, Some(5)));
    assert!(host.outdated_defaults_copies().is_empty());
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn a_copy_is_listed_if_a_value_or_a_variant_differs_from_the_file() {
    let (mut host, _, path) = with_copy("copy-outdated-differs");
    let _held = host.set_preferences(write_defaults(&path, 20, Some(5)));
    assert_eq!(host.outdated_defaults_copies(), [SMA]);
    let _held = host.set_preferences(write_defaults(&path, 12, None));
    assert_eq!(
        host.outdated_defaults_copies(),
        [SMA],
        "a variant the copy holds and the file doesn't counts"
    );

    let _held = host.set_preferences(write_defaults(&path, 12, Some(5)));
    // An empty copy, so the file holds what the copy doesn't.
    host.update_defaults_copy(SMA, YourDefaults::none())
        .unwrap();
    assert_eq!(copy_period(&host, Variant::All), None);
    assert_eq!(
        host.outdated_defaults_copies(),
        [SMA],
        "a value or a variant the file holds and the copy doesn't counts"
    );
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn an_update_drops_variants_and_replaces_nodes_in_one_undo_step() {
    let (mut host, node, path) = with_copy("copy-update");
    let _held = host.set_preferences(write_defaults(&path, 12, None));

    let saved = saved_defaults(&host);
    host.update_defaults_copy(SMA, saved.as_your_defaults())
        .unwrap();
    assert_eq!(copy_period(&host, Variant::All), Some(Setting::Int(12)));
    assert_eq!(
        copy_period(&host, hour()),
        None,
        "the update drops the variant"
    );
    assert_eq!(
        node_period(&host, node),
        Some(Setting::Int(12)),
        "the update replaces the node"
    );
    assert!(host.outdated_defaults_copies().is_empty());

    undo(&mut host);
    assert_eq!(
        copy_period(&host, hour()),
        Some(Setting::Int(5)),
        "the update is one undo step"
    );
    assert_eq!(node_period(&host, node), Some(Setting::Int(5)));
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn a_copy_taken_before_the_file_held_your_defaults_is_listed() {
    let (mut host, chart, path) = setup("copy-outdated-empty");
    host.add_resolved(SMA, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();
    let _held = host.set_preferences(write_defaults(&path, 12, None));
    assert_eq!(host.outdated_defaults_copies(), [SMA]);
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn a_file_for_a_newer_settings_version_isnt_listed() {
    let (mut host, chart, path) = setup("copy-outdated-newer");
    host.add_resolved(SMA, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();
    let newer = format!(
        "version = 2\n[settings-versions]\n\"{SMA}\" = 9\n[plugin.\"{SMA}\"]\nperiod = 12\n"
    );
    fs::write(&path, newer).unwrap();
    let _held = host.set_preferences(Preferences::open(&path).unwrap());
    assert!(
        host.outdated_defaults_copies().is_empty(),
        "the plugin can't read your defaults for a newer version"
    );
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn a_copy_of_only_a_variant_is_one_the_workspace_took() {
    let (mut host, chart, path) = setup("copy-variant-only");
    let copy_of_hour = LayerTarget {
        plugin: SMA.into(),
        scope: TargetScope::Defaults,
        variant: hour(),
    };
    host.set_settings_layer(&copy_of_hour, &Settings::new().with("period", 5))
        .unwrap();
    let _held = host.set_preferences(write_defaults(&path, 12, None));
    let saved = saved_defaults(&host);
    host.add_resolved(SMA, Some(Owner::Chart(chart)), saved.as_your_defaults())
        .unwrap();
    assert_eq!(
        copy_period(&host, Variant::All),
        None,
        "the add keeps the copy the workspace holds"
    );
    assert_eq!(host.outdated_defaults_copies(), [SMA]);
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn another_layer_of_the_plugin_is_no_part_of_the_copy() {
    let (mut host, chart, path) = setup("copy-other-layer");
    let chart_layer = LayerTarget {
        plugin: SMA.into(),
        scope: TargetScope::Chart(chart),
        variant: Variant::All,
    };
    let thirty = Settings::new().with("period", 30);
    host.set_settings_layer(&chart_layer, &thirty).unwrap();
    let _held = host.set_preferences(write_defaults(&path, 12, None));
    let saved = saved_defaults(&host);
    host.add_resolved(SMA, Some(Owner::Chart(chart)), saved.as_your_defaults())
        .unwrap();
    assert_eq!(
        copy_period(&host, Variant::All),
        Some(Setting::Int(12)),
        "a chart's layer isn't a copy the workspace took"
    );
    assert!(host.outdated_defaults_copies().is_empty());

    host.update_defaults_copy(SMA, saved.as_your_defaults())
        .unwrap();
    assert!(
        host.settings_layer(&chart_layer).unwrap().is_some(),
        "the update leaves the chart's layer"
    );
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}
