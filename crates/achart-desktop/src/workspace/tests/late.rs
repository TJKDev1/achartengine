//! A newer version of a plugin loading while the workspace it was saved in is open (#331).

use std::fs;
use std::path::Path;

use achart_abi::manifest::{self, Role, StaticManifest};
use achart_abi::settings_schema::{
    self, OutOfRange, StaticField, StaticGroup, StaticSettingsSchema, StaticStep, StaticTransform,
    encode_static, static_len,
};
use achart_abi::{Setting, Settings, SettingsCodec as _};
use achart_core::{ColumnType, HistoryDropped, NodeId, Walked};
use achart_host::with_section;

use super::{
    PLUGINS, WORKSPACE_FILE, add, add_sma, empty_folder, reopening_host, sma_version_1, wasm,
};
use crate::host::loading::tests::{finish_after_wakes, rings};
use crate::install::fixtures::encoded;
use crate::{Approval, DesktopError, Host, LayerTarget, LoadUpgrade, TargetScope, Variant};

const SMA: &str = "achart.sma";

/// Version 2 counts the period in half bars, so each saved period doubles.
const SCHEMA: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
    "Inputs",
    &[
        StaticField::column("column", "Source", "close", &[ColumnType::F64]),
        StaticField::int("period", "Period", 20, 1..=500, 1),
    ],
)])
.with_version(2)
.with_steps(&[StaticStep {
    to: 2,
    renames: &[],
    transforms: &[StaticTransform::LinearMap {
        field: "period",
        multiply: 2.0,
        offset: 0.0,
        out_of_range: OutOfRange::Clamp,
    }],
    resets: &[],
}]);

fn version_2(module: &[u8]) -> Vec<u8> {
    let bytes = encode_static::<{ static_len(&SCHEMA) }>(&SCHEMA).unwrap();
    with_section(module, settings_schema::SECTION, &bytes).unwrap()
}

/// A module that compiles but exports nothing a node needs.
fn version_2_that_cannot_start() -> Vec<u8> {
    const MANIFEST: StaticManifest = StaticManifest {
        id: SMA,
        version: "2.0.0",
        roles: &[Role::Compute],
        permissions: &[],
        name: None,
        icon: None,
    };
    let module = with_section(b"\0asm\x01\0\0\0", manifest::SECTION, &encoded!(MANIFEST));
    version_2(&module.unwrap())
}

fn eth_rule() -> LayerTarget {
    LayerTarget {
        plugin: SMA.into(),
        scope: TargetScope::Defaults,
        variant: Variant::Symbol("ETH".into()),
    }
}

/// A walk feeding a 3-bar average, and a rule no chart uses that holds a setting version 2
/// drops, saved in `folder`.
fn saved(folder: &Path) -> (Host, NodeId, NodeId) {
    let mut host = reopening_host(&folder.join("stores"), &[]);
    let walk = add(&mut host, PLUGINS[0]);
    let sma = add_sma(&mut host, 3);
    host.graph_mut()
        .connect(walk.output(0), sma.input(0))
        .unwrap();
    let rule = Settings::new().with("period", 5_i64).with("gone", true);
    host.set_settings_layer(&eth_rule(), &rule).unwrap();
    host.save_workspace(folder, &[]).unwrap();
    (host, walk, sma)
}

fn period_and_version(host: &Host, node: NodeId) -> (Option<Setting>, u32) {
    let description = host.graph().description(node).unwrap();
    let settings = Settings::decode(&description.settings).unwrap();
    (
        settings.get("period").cloned(),
        description.settings_version,
    )
}

fn only_upgrade(host: &mut Host) -> LoadUpgrade {
    let mut upgrades = host.take_load_upgrades();
    assert_eq!(upgrades.len(), 1, "{upgrades:?}");
    assert!(host.take_load_upgrades().is_empty(), "taken once");
    upgrades.remove(0)
}

#[test]
fn a_newer_version_migrates_the_nodes_and_rules_kept_without_the_plugin() {
    for removed in [true, false] {
        let folder = empty_folder("late-upgrade");
        let (mut host, walk, sma) = saved(&folder);
        if removed {
            host.unload_plugin_keeping(SMA).unwrap();
        } else {
            host = reopening_host(&folder.join("late-stores"), &[PLUGINS[0]]);
            host.open_workspace(&folder).unwrap();
        }
        assert_eq!(host.unbuilt_nodes().len(), 1, "removed: {removed}");
        let original = fs::read(folder.join(WORKSPACE_FILE)).unwrap();

        host.load_plugin(&version_2(&wasm(PLUGINS[1])), &[])
            .unwrap();

        let upgrade = only_upgrade(&mut host);
        assert_eq!(upgrade.plugin, SMA);
        let report = upgrade.result.unwrap();
        assert_eq!(report.activated, [sma]);
        assert_eq!(period_and_version(&host, sma), (Some(Setting::Int(6)), 2));
        assert!(host.unbuilt_nodes().is_empty());
        assert!(host.removed_plugins().is_empty());
        assert_eq!(
            host.graph().connections(sma)[0].from,
            walk.output(0),
            "the average reads the walk again"
        );
        let rule = host.graph().layer(&eth_rule().key()).unwrap();
        assert_eq!(rule.version, 2);
        assert_eq!(
            Settings::decode(&rule.values).unwrap(),
            Settings::new().with("period", 10_i64)
        );
        let lost: Vec<_> = report
            .migrated_layers
            .iter()
            .flat_map(|change| &change.dropped)
            .map(|dropped| dropped.field.as_str())
            .collect();
        assert_eq!(lost, ["gone"]);
        // A workspace that opens without a plugin has already dropped its history.
        if removed {
            assert!(matches!(
                report.history_dropped,
                Some(HistoryDropped::SettingsVersion {
                    saved: 1,
                    installed: 2,
                    ..
                })
            ));
        }
        assert!(!host.graph().can_undo());

        host.save_workspace(&folder, &[]).unwrap();
        let backup = folder.join("workspace.achart.sma-v1.json");
        assert_eq!(
            host.workspace_migration_backups(),
            std::slice::from_ref(&backup)
        );
        assert_eq!(fs::read(backup).unwrap(), original);
        fs::remove_dir_all(folder).unwrap();
    }
}

fn clear_history(host: &mut Host) {
    host.graph_mut().set_undo_limit(0);
    host.graph_mut().set_undo_limit(10);
}

fn load_version_2(host: &mut Host) -> crate::Reloaded {
    host.load_plugin(&version_2(&wasm(PLUGINS[1])), &[])
        .unwrap();
    only_upgrade(host).result.unwrap()
}

#[test]
fn an_old_node_alone_needs_an_upgrade() {
    let folder = empty_folder("late-upgrade-node");
    let (mut host, _, sma) = saved(&folder);
    assert!(host.graph_mut().remove_layer(&eth_rule().key()).is_some());
    clear_history(&mut host);
    host.unload_plugin_keeping(SMA).unwrap();
    let report = load_version_2(&mut host);
    assert_eq!(report.activated, [sma]);
    assert_eq!(report.history_dropped, None);
    assert_eq!(period_and_version(&host, sma), (Some(Setting::Int(6)), 2));
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn an_old_rule_alone_needs_an_upgrade() {
    let folder = empty_folder("late-upgrade-rule");
    let (mut host, _, sma) = saved(&folder);
    assert!(host.graph_mut().remove(sma));
    clear_history(&mut host);
    host.unload_plugin(SMA).unwrap();
    let report = load_version_2(&mut host);
    assert_eq!(report.migrated_layers.len(), 1);
    assert_eq!(report.migrated_layers[0].target, eth_rule());
    assert_eq!(report.history_dropped, None);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn an_undo_step_with_an_old_node_or_rule_alone_needs_an_upgrade() {
    let folder = empty_folder("late-upgrade-undo");
    for step in ["node", "rule"] {
        let (mut host, _, sma) = saved(&folder);
        if step == "node" {
            // The node's own layer would need the upgrade too, so no layer may be left.
            let layers: Vec<_> = host.graph().layers().map(|(key, _)| key.to_vec()).collect();
            for key in layers {
                host.graph_mut().remove_layer(&key);
            }
            // The removal below is then the only step.
            clear_history(&mut host);
            assert!(host.graph_mut().remove(sma));
        } else {
            assert!(host.graph_mut().remove(sma));
            clear_history(&mut host);
            assert!(host.graph_mut().remove_layer(&eth_rule().key()).is_some());
        }
        host.unload_plugin(SMA).unwrap();
        let report = load_version_2(&mut host);
        assert!(report.migrated_layers.is_empty(), "{step}");
        assert!(report.history_dropped.is_some(), "{step}");
        assert!(!host.graph().can_undo(), "{step}");
    }
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_reload_after_a_failed_upgrade_does_not_try_it_again() {
    let folder = empty_folder("late-upgrade-then-reload");
    let (mut host, ..) = saved(&folder);
    host.unload_plugin_keeping(SMA).unwrap();
    host.load_plugin(&version_2_that_cannot_start(), &[])
        .unwrap();
    assert!(only_upgrade(&mut host).result.is_err());
    let rings = rings(&host);
    host.begin_reload(SMA, version_2(&wasm(PLUGINS[1])), &Approval::default())
        .unwrap();
    let mut reloads = finish_after_wakes(&mut host, &rings, 1);
    assert!(reloads.remove(0).result.is_ok());
    assert!(host.take_load_upgrades().is_empty());
    assert!(host.graph().can_undo(), "a reload keeps the history");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_plugin_compiled_in_the_background_upgrades_too() {
    let folder = empty_folder("late-upgrade-background");
    let (mut host, _, sma) = saved(&folder);
    host.unload_plugin_keeping(SMA).unwrap();
    let rings = rings(&host);
    host.begin_load(version_2(&wasm(PLUGINS[1])), Vec::new())
        .unwrap();
    let mut loads = finish_after_wakes(&mut host, &rings, 1);
    assert_eq!(loads.remove(0).result.unwrap(), None);
    assert_eq!(only_upgrade(&mut host).result.unwrap().activated, [sma]);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn the_same_version_and_other_plugins_start_without_an_upgrade() {
    let folder = empty_folder("late-same-version");
    let (mut host, _, sma) = saved(&folder);
    host.unload_plugin_keeping(SMA).unwrap();
    // Loading another plugin must not upgrade the average's waiting node.
    add(&mut host, PLUGINS[2]);
    host.load_plugin(&sma_version_1(), &[]).unwrap();
    assert!(host.take_load_upgrades().is_empty());
    assert_eq!(period_and_version(&host, sma), (Some(Setting::Int(3)), 1));
    assert!(matches!(host.undo().unwrap(), Walked::Step { .. }));
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn an_undo_step_at_the_same_version_survives_a_load() {
    let folder = empty_folder("late-same-version-undo");
    let (mut host, _, sma) = saved(&folder);
    assert!(host.graph_mut().remove(sma));
    host.unload_plugin(SMA).unwrap();
    host.load_plugin(&sma_version_1(), &[]).unwrap();
    assert!(host.take_load_upgrades().is_empty());
    assert!(matches!(host.undo().unwrap(), Walked::Step { .. }));
    assert_eq!(period_and_version(&host, sma), (Some(Setting::Int(3)), 1));
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_version_that_cannot_start_loads_and_keeps_the_saved_settings() {
    let folder = empty_folder("late-upgrade-fails");
    let (mut host, _, sma) = saved(&folder);
    host.unload_plugin_keeping(SMA).unwrap();
    let rule = host.graph().layer(&eth_rule().key()).cloned();

    host.load_plugin(&version_2_that_cannot_start(), &[])
        .unwrap();

    let upgrade = only_upgrade(&mut host);
    assert!(
        matches!(upgrade.result, Err(DesktopError::Migration(_))),
        "{upgrade:?}"
    );
    assert!(host.manifest(SMA).is_some(), "loaded for new nodes");
    let [kept] = host.unbuilt_nodes() else {
        panic!("{:?}", host.unbuilt_nodes());
    };
    assert_eq!(kept.node.id, sma);
    assert_eq!(kept.node.description.settings_version, 1);
    assert_eq!(host.graph().layer(&eth_rule().key()).cloned(), rule);
    assert!(host.graph().can_undo());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn opening_a_workspace_forgets_the_last_ones_upgrades() {
    let folder = empty_folder("late-upgrade-cleared");
    let (mut host, ..) = saved(&folder);
    host.unload_plugin_keeping(SMA).unwrap();
    host.load_plugin(&version_2(&wasm(PLUGINS[1])), &[])
        .unwrap();
    host.open_workspace(&folder).unwrap();
    assert!(host.take_load_upgrades().is_empty());
    fs::remove_dir_all(folder).unwrap();
}
