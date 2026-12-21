use std::fs;

use achart_abi::{Setting, Settings, SettingsCodec};
use achart_core::{ChartId, HistoryDropped, NodeId, Owner, SettingsLayer};
use achart_host::settings_schema::{Rename, Step};

use super::{
    PLUGINS, WORKSPACE_FILE, add_sma, add_window_charts, empty_folder, reopening_host, windows,
};
use crate::{Host, LayerTarget, Subject, TargetScope, Variant};

const SMA: &str = "achart.sma";
const BACKUP: &str = "workspace.achart.sma-v1.json";

fn upgrade(host: &mut Host) {
    let mut schema = host.schema_of(SMA).unwrap().clone();
    schema.version = 2;
    schema.steps.push(Step {
        to: 2,
        renames: vec![Rename {
            old: "length".into(),
            new: "period".into(),
        }],
        transforms: vec![],
        resets: vec![],
    });
    host.set_schema_for_test(SMA, schema);
}

fn rule(host: &mut Host, scope: TargetScope, variant: Variant, settings: &Settings) -> LayerTarget {
    let target = LayerTarget {
        plugin: SMA.into(),
        scope,
        variant,
    };
    host.graph_mut()
        .set_layer(
            target.key(),
            SettingsLayer {
                scope: target.graph_scope(),
                version: 1,
                values: settings.encode().unwrap(),
            },
        )
        .unwrap();
    target
}

fn add_rules(host: &mut Host) -> (NodeId, LayerTarget, LayerTarget) {
    add_window_charts(host);
    let node = add_sma(host, 3);
    host.graph_mut()
        .set_owner(node, Some(Owner::Chart(ChartId(0))))
        .unwrap();
    let own = rule(
        host,
        TargetScope::Node(node),
        Variant::All,
        &Settings::new().with("gone", true),
    );
    rule(
        host,
        TargetScope::Chart(ChartId(0)),
        Variant::Both {
            symbol: "walk".into(),
            timeframe: "1m".into(),
        },
        &Settings::new().with("length", 17_i64),
    );
    let inactive = rule(
        host,
        TargetScope::Defaults,
        Variant::Symbol("ETH".into()),
        &Settings::new().with("length", 41_i64),
    );
    (node, own, inactive)
}

#[test]
fn active_and_inactive_rules_upgrade_before_build_and_back_up_on_overwrite() {
    let folder = empty_folder("open-migrate");
    let mut host = reopening_host(&folder.join("stores"), &[PLUGINS[1]]);
    let (node, own, inactive) = add_rules(&mut host);
    host.save_workspace(&folder, &windows()).unwrap();
    let path = folder.join(WORKSPACE_FILE);
    let original = fs::read(&path).unwrap();
    upgrade(&mut host);
    let opened = host.open_workspace(&folder).unwrap();
    assert!(opened.settings_changed());
    assert_eq!(opened.rewritten_nodes, [node]);
    assert!(opened.unbuilt.is_empty());
    assert_eq!(opened.migrated_layers.len(), 3);
    let changed = opened
        .migrated_layers
        .iter()
        .find(|m| m.target == own)
        .unwrap();
    assert_eq!((changed.from, changed.to), (1, 2));
    let [loss] = changed.dropped.as_slice() else {
        panic!("one loss")
    };
    assert_eq!(loss.field, "gone");
    assert_eq!(loss.value, Setting::Bool(true));
    let layer = host.graph().layer(&inactive.key()).unwrap();
    assert_eq!(layer.version, 2);
    assert_eq!(
        Settings::decode(&layer.values).unwrap(),
        Settings::new().with("period", 41_i64)
    );
    assert_period(&host, node, 17);
    assert_eq!(
        opened.history_dropped,
        Some(HistoryDropped::SettingsVersion {
            kind: SMA.into(),
            saved: 1,
            installed: 2,
        })
    );
    assert!(!host.graph().can_undo());
    assert!(host.take_journal().steps.is_empty());
    assert!(host.graph_mut().begin_repair().is_ok());
    host.graph_mut().end_repair();
    let backup = folder.join(BACKUP);
    assert!(!backup.exists());
    assert_eq!(fs::read(&path).unwrap(), original);
    host.save_workspace(&folder, &opened.windows).unwrap();
    assert_eq!(fs::read(backup).unwrap(), original);
    assert!(!host.open_workspace(&folder).unwrap().settings_changed());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_rule_only_in_redo_still_checks_its_saved_version() {
    let mut host = reopening_host(&empty_folder("redo-layer-version"), &[PLUGINS[1]]);
    let target = rule(
        &mut host,
        TargetScope::Defaults,
        Variant::Symbol("ETH".into()),
        &Settings::new().with("length", 41_i64),
    );
    assert!(host.undo().unwrap().is_step());
    let mut graph = host.graph().save();
    assert!(!graph.layers.contains_key(&target.key()));
    let history = graph.history.clone();
    assert_eq!(host.check_layer_history(&mut graph), None);
    assert_eq!(graph.history, history);

    upgrade(&mut host);
    assert_eq!(
        host.check_layer_history(&mut graph),
        Some(HistoryDropped::SettingsVersion {
            kind: SMA.into(),
            saved: 1,
            installed: 2,
        })
    );
    assert!(graph.history.redo.is_empty());
}

#[test]
fn implicit_values_migrate_without_creating_a_layer_or_overwriting_on_save_as() {
    let folder = empty_folder("open-implicit");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(WORKSPACE_FILE);
    let original = r#"{"version":6,"seed":0,"windows":[],"connections":[],"drawings":[],
        "charts":[],"series":[],"layers":[],"layouts":[],
        "nodes":[{"id":0,"kind":"achart.sma","settings_version":1,
            "settings":{"length":7,"extra":42,"column":"close"}}],
        "history":{"undo":[],"redo":[]}}"#;
    fs::write(&path, original).unwrap();
    let mut host = reopening_host(&folder.join("stores"), &[PLUGINS[1]]);
    upgrade(&mut host);
    let opened = host.open_workspace(&folder).unwrap();
    let node = NodeId::from_index(0);
    assert_eq!(opened.rewritten_nodes, [node]);
    assert_eq!(opened.migrated_layers[0].dropped[0].field, "extra");
    assert_eq!(host.graph().layers().count(), 0);
    assert_eq!(
        host.resolve_settings(Subject::Node(node))
            .unwrap()
            .settings
            .int("period")
            .unwrap(),
        7
    );
    let other = folder.join("other");
    host.save_workspace(&other, &[]).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    assert!(!folder.join(BACKUP).exists());
    assert!(!other.join(BACKUP).exists());
    assert!(!host.open_workspace(&other).unwrap().settings_changed());
    host.open_workspace(&folder).unwrap();
    host.save_workspace(&folder, &[]).unwrap();
    assert_eq!(fs::read_to_string(folder.join(BACKUP)).unwrap(), original);
    fs::remove_dir_all(folder).unwrap();
}

fn assert_period(host: &Host, node: NodeId, expected: i64) {
    let description = host.graph().description(node).unwrap();
    assert_eq!(description.settings_version, 2);
    assert_eq!(
        Settings::decode(&description.settings)
            .unwrap()
            .int("period")
            .unwrap(),
        expected
    );
    assert_eq!(
        host.resolve_settings(Subject::Node(node))
            .unwrap()
            .settings
            .int("period")
            .unwrap(),
        expected
    );
}

#[test]
fn legacy_layers_migrate_after_seeding_and_protect_the_original_description() {
    let folder = empty_folder("open-migrate-legacy");
    fs::create_dir_all(&folder).unwrap();
    let original = r#"{"version":5,"seed":0,"windows":[],"connections":[],"drawings":[],
        "nodes":[{"id":0,"kind":"achart.sma","settings":{"length":9,"extra":42,"column":"close"}}],
        "history":{"undo":[],"redo":[]}}"#;
    fs::write(folder.join(WORKSPACE_FILE), original).unwrap();
    let mut host = reopening_host(&folder.join("stores"), &[PLUGINS[1]]);
    upgrade(&mut host);
    let opened = host.open_workspace(&folder).unwrap();
    let node = NodeId::from_index(0);
    assert_eq!(opened.seeded_layers, [node]);
    assert_eq!(opened.rewritten_nodes, [node]);
    assert_eq!(opened.migrated_layers.len(), 1);
    assert_eq!(opened.migrated_layers[0].dropped[0].field, "extra");
    assert_eq!(
        host.graph().save().layers.values().next().unwrap().version,
        2
    );
    assert_period(&host, node, 9);
    host.save_workspace(&folder, &[]).unwrap();
    assert_eq!(fs::read_to_string(folder.join(BACKUP)).unwrap(), original);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_current_own_layer_repairs_a_stale_cache_without_migrating_or_losing_undo() {
    let folder = empty_folder("open-refresh");
    let mut host = reopening_host(&folder.join("stores"), &[PLUGINS[1]]);
    let node = add_sma(&mut host, 3);
    rule(
        &mut host,
        TargetScope::Node(node),
        Variant::All,
        &Settings::new().with("period", 11_i64),
    );
    let before = host.graph().save().history;
    host.save_workspace(&folder, &[]).unwrap();
    let opened = host.open_workspace(&folder).unwrap();
    assert_eq!(opened.rewritten_nodes, [node]);
    assert!(opened.settings_changed());
    assert!(opened.migrated_layers.is_empty());
    assert_eq!(opened.history_dropped, None);
    assert_eq!(host.graph().save().history, before);
    let description = host.graph().description(node).unwrap();
    assert_eq!(
        Settings::decode(&description.settings)
            .unwrap()
            .int("period")
            .unwrap(),
        11
    );
    host.save_workspace(&folder, &[]).unwrap();
    assert!(!folder.join(BACKUP).exists());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn opening_uses_the_saved_preset_even_when_the_running_graph_has_none() {
    let folder = empty_folder("open-preset");
    let mut host = reopening_host(&folder.join("stores"), &[PLUGINS[1]]);
    let node = add_sma(&mut host, 3);
    rule(
        &mut host,
        TargetScope::Node(node),
        Variant::All,
        &Settings::new(),
    );
    let id = achart_host::PresetId::User("slow".into());
    let preset = rule(
        &mut host,
        TargetScope::Preset(node, Box::new(id)),
        Variant::All,
        &Settings::new().with("length", 23_i64),
    );
    host.save_workspace(&folder, &[]).unwrap();
    host.graph_mut().remove_layer(&preset.key()).unwrap();
    upgrade(&mut host);
    host.open_workspace(&folder).unwrap();
    assert_period(&host, node, 23);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn changing_symbols_restores_an_implicit_value_hidden_on_open() {
    let folder = empty_folder("open-shadowed");
    let mut host = reopening_host(&folder.join("stores"), &[PLUGINS[1]]);
    add_window_charts(&mut host);
    let node = add_sma(&mut host, 7);
    let chart = ChartId(0);
    host.graph_mut()
        .set_owner(node, Some(Owner::Chart(chart)))
        .unwrap();
    let own = LayerTarget {
        plugin: SMA.into(),
        scope: TargetScope::Node(node),
        variant: Variant::All,
    };
    host.graph_mut().remove_layer(&own.key());
    rule(
        &mut host,
        TargetScope::Node(node),
        Variant::Symbol("walk".into()),
        &Settings::new().with("period", 17_i64),
    );
    host.save_workspace(&folder, &windows()).unwrap();
    upgrade(&mut host);
    host.open_workspace(&folder).unwrap();
    assert_period(&host, node, 17);
    let saved = host.graph().layer(&own.key()).unwrap();
    assert_eq!(
        Settings::decode(&saved.values).unwrap(),
        Settings::new().with("period", 7_i64)
    );
    host.set_chart_symbol(chart, "ETH".into()).unwrap();
    assert_period(&host, node, 7);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn an_oversized_legacy_description_is_not_replaced_with_defaults() {
    let folder = empty_folder("open-large-legacy");
    fs::create_dir_all(&folder).unwrap();
    let original = r#"{"version":5,"seed":0,"windows":[],"connections":[],"drawings":[],
        "nodes":[{"id":0,"kind":"achart.sma","settings":{"length":9,"extra":"LONG","column":"close"}}],
        "history":{"undo":[],"redo":[]}}"#.replace("LONG", &"x".repeat(achart_host::MAX_LAYER_BYTES));
    fs::write(folder.join(WORKSPACE_FILE), original).unwrap();
    let mut host = reopening_host(&folder.join("stores"), &[PLUGINS[1]]);
    upgrade(&mut host);
    let opened = host.open_workspace(&folder).unwrap();
    assert!(!opened.settings_changed());
    assert_eq!(opened.unbuilt.len(), 1);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn an_inactive_layer_at_the_byte_limit_still_upgrades() {
    let folder = empty_folder("open-full-layer");
    let mut host = reopening_host(&folder.join("stores"), &[PLUGINS[1]]);
    // One map byte, seven for the key and three for the str16 header.
    let values = Settings::new().with("column", "x".repeat(achart_host::MAX_LAYER_BYTES - 11));
    let bytes = values.encode().unwrap();
    assert_eq!(bytes.len(), achart_host::MAX_LAYER_BYTES);
    let target = rule(
        &mut host,
        TargetScope::Workspace,
        Variant::Symbol("ETH".into()),
        &values,
    );
    host.save_workspace(&folder, &[]).unwrap();
    upgrade(&mut host);
    let opened = host.open_workspace(&folder).unwrap();
    assert_eq!(opened.migrated_layers.len(), 1);
    assert_eq!(opened.migrated_layers[0].target, target);
    let layer = host.graph().layer(&target.key()).unwrap();
    assert_eq!(layer.version, 2);
    assert_eq!(layer.values, bytes);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn filling_a_missing_default_is_a_rewrite_not_a_version_migration() {
    let folder = empty_folder("open-implicit-current");
    fs::create_dir_all(&folder).unwrap();
    let original = r#"{"version":7,"seed":0,"windows":[],"connections":[],"drawings":[],
        "charts":[],"series":[],"layers":[],"layouts":[],
        "nodes":[{"id":0,"kind":"achart.sma","settings_version":1,"settings":{"period":7}}],
        "history":{"undo":[],"redo":[]}}"#;
    fs::write(folder.join(WORKSPACE_FILE), original).unwrap();
    let mut host = reopening_host(&folder.join("stores"), &[PLUGINS[1]]);
    let opened = host.open_workspace(&folder).unwrap();
    let node = NodeId::from_index(0);
    assert_eq!(opened.rewritten_nodes, [node]);
    assert!(opened.migrated_layers.is_empty());
    assert!(opened.unbuilt.is_empty());
    let description = host.graph().description(node).unwrap();
    assert_eq!(
        Settings::decode(&description.settings).unwrap(),
        Settings::new()
            .with("period", 7_i64)
            .with("column", "close")
    );
    fs::remove_dir_all(folder).unwrap();
}
