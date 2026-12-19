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

fn your_defaults(host: &Host, preferences: &Preferences) -> crate::SavedDefaults {
    preferences.your_defaults(SMA, host.schema_of(SMA).unwrap())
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

fn hour() -> Variant {
    Variant::Timeframe("1h".into())
}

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
    let preferences = write_defaults(&path, 12, Some(5));
    let saved = your_defaults(&host, &preferences);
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

    let other = write_defaults(&path, 40, None);
    let second = host
        .add_resolved(SMA, owner, your_defaults(&host, &other).as_your_defaults())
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
    let preferences = write_defaults(&path, 12, None);
    let saved = your_defaults(&host, &preferences);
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

#[test]
fn a_copy_that_differs_from_the_file_is_listed_until_updated() {
    let (mut host, chart, path) = setup("copy-outdated");
    let preferences = write_defaults(&path, 12, Some(5));
    assert!(
        host.outdated_defaults_copies(&preferences).is_empty(),
        "a workspace that took no copy has none to update"
    );
    let node = host
        .add_resolved(
            SMA,
            Some(Owner::Chart(chart)),
            your_defaults(&host, &preferences).as_your_defaults(),
        )
        .unwrap();
    assert!(host.outdated_defaults_copies(&preferences).is_empty());

    let changed = write_defaults(&path, 20, Some(5));
    assert_eq!(host.outdated_defaults_copies(&changed), [SMA]);
    let fewer = write_defaults(&path, 12, None);
    assert_eq!(
        host.outdated_defaults_copies(&fewer),
        [SMA],
        "a variant the copy holds and the file doesn't counts"
    );
    let more = write_defaults(&path, 12, Some(5));
    host.update_defaults_copy(SMA, YourDefaults::none())
        .unwrap();
    assert_eq!(copy_period(&host, Variant::All), None);
    assert_eq!(
        host.outdated_defaults_copies(&more),
        [SMA],
        "a variant the file holds and the copy doesn't counts"
    );
    undo(&mut host);

    host.update_defaults_copy(SMA, your_defaults(&host, &fewer).as_your_defaults())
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
    assert!(host.outdated_defaults_copies(&fewer).is_empty());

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
fn a_node_without_a_copy_lists_the_file_and_a_newer_file_isnt_listed() {
    let (mut host, chart, path) = setup("copy-outdated-no-copy");
    host.add_resolved(SMA, Some(Owner::Chart(chart)), YourDefaults::none())
        .unwrap();
    let preferences = write_defaults(&path, 12, None);
    assert_eq!(
        host.outdated_defaults_copies(&preferences),
        [SMA],
        "a node added before the file held your defaults took an empty copy"
    );

    fs::write(
        &path,
        format!(
            "version = 2\n[settings-versions]\n\"{SMA}\" = 9\n[plugin.\"{SMA}\"]\nperiod = 12\n"
        ),
    )
    .unwrap();
    let newer = Preferences::open(&path).unwrap();
    assert!(
        host.outdated_defaults_copies(&newer).is_empty(),
        "the plugin can't read your defaults for a newer version"
    );
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
}
