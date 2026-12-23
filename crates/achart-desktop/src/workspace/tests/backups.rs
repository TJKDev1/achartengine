use std::fs;
use std::path::Path;

use achart_abi::settings_schema::Preset;
use achart_abi::{Setting, Settings};
use achart_core::{ColumnType, LayerScope, NodeId};
use achart_host::LayerValues;
use achart_host::settings_schema::{
    StaticField, StaticGroup, StaticSettingsSchema, StaticStep, ToSchema,
};

use super::{
    PLUGINS, PLUGINS_FOLDER, SMA_1, WORKSPACE_FILE, WorkspaceError, empty_folder, reopening_host,
    sma_version_1,
};
use crate::{Host, LayerTarget, PresetId, TargetScope, UserShareFolders, Variant, YourDefaults};

const SMA: &str = "achart.sma";
const BACKUP: &str = "workspace.achart.sma-v1.json";

/// A version 2 made up for these tests, whose lower cap drops a longer period.
const SMA_2: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
    "Inputs",
    &[
        StaticField::column("column", "Source", "close", &[ColumnType::F64]),
        StaticField::int("period", "Period", 20, 1..=500, 1),
    ],
)])
.with_version(2)
.with_steps(&[StaticStep::to(2)]);

fn rule(symbol: &str) -> LayerTarget {
    LayerTarget {
        plugin: SMA.into(),
        scope: TargetScope::Defaults,
        variant: Variant::Symbol(symbol.into()),
    }
}

fn open_old(folder: &Path) -> Host {
    let mut host = reopening_host(&folder.join("stores"), &[PLUGINS[1]]);
    for (symbol, period) in [("BTC", 501_i64), ("ETH", 502), ("SOL", 10)] {
        host.set_settings_layer(&rule(symbol), &Settings::new().with("period", period))
            .unwrap();
    }
    host.save_workspace(folder, &[]).unwrap();
    let path = folder.join(WORKSPACE_FILE);
    let text = fs::read_to_string(&path).unwrap();
    fs::write(path, format!("  {text}\n")).unwrap();
    // Exercise edits after a plugin becomes available, outside migration on open.
    host.open_workspace(folder).unwrap();
    host.set_schema_for_test(SMA, SMA_2.to_schema());
    host
}

fn edit(host: &mut Host, symbol: &str) {
    host.set_layer_value(&rule(symbol), "period", Some(Setting::Int(30)))
        .unwrap();
}

#[test]
fn preset_keys_must_be_canonical_and_match_the_node_scope() {
    let node = NodeId::from_index(3);
    for id in [
        PresetId::BuiltIn("fast".into()),
        PresetId::User("fast".into()),
    ] {
        let target = LayerTarget {
            plugin: SMA.into(),
            scope: TargetScope::Preset(node, Box::new(id)),
            variant: Variant::All,
        };
        let mut key = target.key();
        let scope = LayerScope::Node(node);
        assert_eq!(LayerTarget::from_key(&key, scope), Some(target));
        assert_eq!(LayerTarget::from_key(&key, LayerScope::Workspace), None);
        let other = LayerScope::Node(NodeId::from_index(4));
        assert_eq!(LayerTarget::from_key(&key, other), None);
        key.extend_from_slice(b"3:all,");
        assert_eq!(LayerTarget::from_key(&key, scope), None);
    }
}

#[test]
fn refreshing_a_saved_preset_keeps_the_original_only_when_migration_drops_a_value() {
    for period in [500_i64, 501] {
        let folder = empty_folder(&format!("workspace-preset-{period}"));
        let folders = UserShareFolders::beside(&folder.join("preferences.toml"));
        let mut host = reopening_host(&folder.join("stores"), &[PLUGINS[1]]);
        let preset = |value: i64| Preset {
            name: "slow".into(),
            label: "Slow".into(),
            values: Settings::new().with("period", value),
        };
        let mut old = host.schema_of(SMA).unwrap().clone();
        old.presets.push(preset(period));
        host.set_schema_for_test(SMA, old);
        let node = host.add_resolved(SMA, None, YourDefaults::none()).unwrap();
        let id = PresetId::BuiltIn("slow".into());
        host.pick_preset(node, &id, &folders).unwrap();
        host.save_workspace(&folder, &[]).unwrap();
        let path = folder.join(WORKSPACE_FILE);
        let original = fs::read(&path).unwrap();
        host.open_workspace(&folder).unwrap();

        let mut new = SMA_2.to_schema();
        new.presets.push(preset(30));
        host.set_schema_for_test(SMA, new);
        host.update_preset_copies(SMA, &id, &folders).unwrap();
        host.save_workspace(&folder, &[]).unwrap();
        let saved =
            achart_workspace::Workspace::from_json(&fs::read_to_string(path).unwrap()).unwrap();
        let key = id.key(SMA, node);
        assert_eq!(saved.workspace.graph.layers.get(&key).unwrap().version, 2);
        let backup = folder.join(BACKUP);
        if period > 500 {
            assert_eq!(
                host.workspace_migration_backups(),
                std::slice::from_ref(&backup)
            );
            assert_eq!(fs::read(backup).unwrap(), original);
        } else {
            assert!(host.workspace_migration_backups().is_empty());
            assert!(!backup.exists());
        }
        fs::remove_dir_all(folder).unwrap();
    }
}

#[test]
fn inactive_rules_keep_one_original_before_any_store_moves() {
    let folder = empty_folder("workspace-backup-retry");
    let mut host = open_old(&folder);
    let path = folder.join(WORKSPACE_FILE);
    let original = fs::read(&path).unwrap();
    let backup = folder.join(BACKUP);
    edit(&mut host, "BTC");
    edit(&mut host, "ETH");
    assert!(host.open_workspace(&folder.join("missing")).is_err());
    let plugin = folder.join(PLUGINS_FOLDER).join(SMA);
    fs::create_dir_all(&plugin).unwrap();
    let store = plugin.join("store");
    fs::write(&store, "original store").unwrap();
    let witness = folder.join("before");
    fs::hard_link(&store, &witness).unwrap();
    fs::write(&backup, "earlier copy").unwrap();
    assert!(matches!(host.save_workspace(&folder, &[]),
        Err(WorkspaceError::Io { path, .. }) if path == backup));
    fs::write(&witness, "still linked").unwrap();
    assert_eq!(fs::read_to_string(store).unwrap(), "still linked");
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(fs::read_to_string(&backup).unwrap(), "earlier copy");
    assert!(host.workspace_migration_backups().is_empty());
    fs::remove_file(&backup).unwrap();
    fs::create_dir(folder.join("workspace.json.partial")).unwrap();
    assert!(host.save_workspace(&folder, &[]).is_err());
    assert!(!backup.exists());
    fs::remove_dir(folder.join("workspace.json.partial")).unwrap();
    host.save_workspace(&folder, &[]).unwrap();
    assert_eq!(
        host.workspace_migration_backups(),
        std::slice::from_ref(&backup)
    );
    assert_eq!(fs::read(&backup).unwrap(), original);
    assert_ne!(fs::read(path).unwrap(), original);
    host.save_workspace(&folder, &[]).unwrap();
    assert!(host.workspace_migration_backups().is_empty());
    assert_eq!(fs::read(backup).unwrap(), original);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_second_rule_reuses_the_original_after_reopening_only_if_it_matches() {
    let folder = empty_folder("workspace-backup-second-rule");
    let mut host = open_old(&folder);
    let path = folder.join(WORKSPACE_FILE);
    let original = fs::read_to_string(&path).unwrap();
    edit(&mut host, "BTC");
    host.save_workspace(&folder, &[]).unwrap();
    let first_save = fs::read(&path).unwrap();
    let backup = folder.join(BACKUP);
    assert_eq!(fs::read_to_string(&backup).unwrap(), original);
    host = reopening_host(&folder.join("other-stores"), &[PLUGINS[1]]);
    host.open_workspace(&folder).unwrap();
    host.set_schema_for_test(SMA, SMA_2.to_schema());
    edit(&mut host, "ETH");

    // A valid workspace with different values for ETH cannot protect this edit.
    let mut other = achart_workspace::Workspace::from_json(&original)
        .unwrap()
        .workspace;
    other.graph.layers.remove(&rule("ETH").key());
    fs::write(&backup, other.to_json()).unwrap();
    assert!(host.save_workspace(&folder, &[]).is_err());
    assert_eq!(fs::read(&path).unwrap(), first_save);
    fs::write(&backup, &original).unwrap();
    host.save_workspace(&folder, &[]).unwrap();
    assert_eq!(fs::read_to_string(&backup).unwrap(), original);
    assert_eq!(host.workspace_migration_backups(), &[backup]);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn resetting_the_last_field_keeps_values_dropped_by_migration() {
    let folder = empty_folder("workspace-backup-field-reset");
    let mut host = reopening_host(&folder.join("stores"), &[PLUGINS[1]]);
    let target = rule("BTC");
    let old = Settings::new()
        .with("period", 15_i64)
        .with("obsolete", 42_i64);
    host.set_settings_layer(&target, &old).unwrap();
    host.save_workspace(&folder, &[]).unwrap();
    let original = fs::read(folder.join(WORKSPACE_FILE)).unwrap();
    host.set_schema_for_test(SMA, SMA_2.to_schema());
    host.open_workspace(&folder).unwrap();
    edit(&mut host, "BTC");
    host.set_layer_value(&target, "period", None).unwrap();
    host.save_workspace(&folder, &[]).unwrap();
    assert_eq!(fs::read(folder.join(BACKUP)).unwrap(), original);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn unloading_a_late_plugin_keeps_the_original_when_an_edit_drops_values() {
    let folder = empty_folder("workspace-backup-late-plugin");
    let mut host = reopening_host(&folder.join("stores"), &[PLUGINS[1]]);
    let old = Settings::new().with("obsolete", 42_i64);
    host.set_settings_layer(&rule("BTC"), &old).unwrap();
    host.save_workspace(&folder, &[]).unwrap();
    let path = folder.join(WORKSPACE_FILE);
    let original = fs::read(&path).unwrap();

    let mut host = reopening_host(&folder.join("late-stores"), &[]);
    host.open_workspace(&folder).unwrap();
    host.load_plugin(&super::wasm(PLUGINS[1]), &[]).unwrap();
    host.set_schema_for_test(SMA, SMA_2.to_schema());
    edit(&mut host, "BTC");
    host.unload_plugin_keeping(SMA).unwrap();
    host.save_workspace(&folder, &[]).unwrap();

    let backup = folder.join(BACKUP);
    assert_eq!(
        host.workspace_migration_backups(),
        std::slice::from_ref(&backup)
    );
    assert_eq!(fs::read(backup).unwrap(), original);
    let saved = achart_workspace::Workspace::from_json(&fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(
        saved
            .workspace
            .graph
            .layers
            .get(&rule("BTC").key())
            .unwrap()
            .version,
        2
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn an_unloaded_schema_only_protects_its_own_upgrade() {
    let folder = empty_folder("workspace-backup-other-version");
    let mut host = open_old(&folder);
    edit(&mut host, "BTC");
    host.unload_plugin_keeping(SMA).unwrap();
    let key = rule("BTC").key();
    let mut layer = host.graph().layer(&key).unwrap().clone();
    layer.version = 3;
    host.graph_mut().set_layer(key, layer).unwrap();
    host.save_workspace(&folder, &[]).unwrap();
    assert!(host.workspace_migration_backups().is_empty());
    assert!(!folder.join(BACKUP).exists());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn replacing_a_saved_layer_forgets_losses_for_its_previous_values() {
    let folder = empty_folder("workspace-backup-replaced-layer");
    let mut host = open_old(&folder);
    host.unload_plugin_keeping(SMA).unwrap();
    host.load_plugin(&sma_version_1(), &[]).unwrap();
    // The original plugin writes a valid period at version 1.
    edit(&mut host, "BTC");
    host.save_workspace(&folder, &[]).unwrap();
    host.set_schema_for_test(SMA, SMA_2.to_schema());
    edit(&mut host, "BTC");
    host.unload_plugin_keeping(SMA).unwrap();
    host.save_workspace(&folder, &[]).unwrap();
    assert!(host.workspace_migration_backups().is_empty());
    assert!(!folder.join(BACKUP).exists());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn only_a_saved_version_change_that_loses_values_needs_a_copy() {
    let folder = empty_folder("workspace-backup-undo");
    let mut host = open_old(&folder);
    edit(&mut host, "SOL");
    host.set_settings_layer(&rule("ETH"), &Settings::new())
        .unwrap();
    edit(&mut host, "BTC");
    assert!(matches!(
        host.undo().unwrap(),
        achart_core::Walked::Step { .. }
    ));
    host.unload_plugin_keeping(SMA).unwrap();
    host.save_workspace(&folder, &[]).unwrap();
    let backup = folder.join(BACKUP);
    assert!(!backup.exists());
    let original = fs::read(folder.join(WORKSPACE_FILE)).unwrap();
    assert!(matches!(
        host.redo().unwrap(),
        achart_core::Walked::Step { .. }
    ));
    host.load_plugin(&super::wasm(PLUGINS[1]), &[]).unwrap();
    fs::write(&backup, &original).unwrap();
    host.save_workspace(&folder, &[]).unwrap();
    assert_eq!(host.workspace_migration_backups(), &[backup]);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_saved_sma_with_too_long_a_period_opens_at_the_longest() {
    let folder = empty_folder("workspace-sma-period");
    let mut host = reopening_host(&folder.join("stores"), &[PLUGINS[1]]);
    host.set_schema_for_test(SMA, SMA_1.to_schema());
    host.set_settings_layer(&rule("BTC"), &Settings::new().with("period", 20_000_i64))
        .unwrap();
    host.save_workspace(&folder, &[]).unwrap();

    let shipped = achart_host::read_settings_schema(&super::wasm(PLUGINS[1]));
    host.set_schema_for_test(SMA, shipped.unwrap().unwrap());
    let opened = host.open_workspace(&folder).unwrap();
    let [migrated] = opened.migrated_layers.as_slice() else {
        panic!("one layer is saved: {:?}", opened.migrated_layers);
    };
    assert_eq!((migrated.from, migrated.to), (1, 2), "settings versions");
    assert_eq!(migrated.dropped, [], "a clamped value isn't a dropped one");
    let longest = Settings::new().with("period", 10_000_i64);
    assert_eq!(
        host.settings_layer(&rule("BTC")).unwrap(),
        Some(LayerValues::Applied(longest)),
        "the period the plugin gets"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn save_as_leaves_the_original_in_place() {
    let folder = empty_folder("workspace-backup-as");
    let mut host = open_old(&folder);
    let destination = folder.join("other");
    edit(&mut host, "BTC");
    host.unload_plugin_keeping(SMA).unwrap();
    host.save_workspace(&destination, &[]).unwrap();
    assert!(host.workspace_migration_backups().is_empty());
    assert!(!folder.join(BACKUP).exists());
    assert!(!destination.join(BACKUP).exists());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn retry_accepts_a_complete_workspace_larger_than_preferences() {
    let folder = empty_folder("workspace-backup-large");
    let mut host = open_old(&folder);
    let path = folder.join(WORKSPACE_FILE);
    let mut bytes = fs::read(&path).unwrap();
    bytes.extend(vec![b' '; 1 << 20]);
    fs::write(&path, &bytes).unwrap();
    host.open_workspace(&folder).unwrap();
    edit(&mut host, "BTC");
    let backup = folder.join(BACKUP);
    fs::write(&backup, bytes).unwrap();
    host.save_workspace(&folder, &[]).unwrap();
    assert_eq!(host.workspace_migration_backups(), &[backup]);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn unreadable_and_newer_rules_do_not_report_losses() {
    let folder = empty_folder("workspace-backup-unreadable");
    let mut host = open_old(&folder);
    for (symbol, version) in [("BTC", 1), ("ETH", 3)] {
        let key = rule(symbol).key();
        let mut layer = host.graph().layer(&key).unwrap().clone();
        layer.version = version;
        if version == 1 {
            layer.values = vec![0xc1];
        }
        host.graph_mut().set_layer(key, layer).unwrap();
    }
    host.save_workspace(&folder, &[]).unwrap();
    host.open_workspace(&folder).unwrap();
    for symbol in ["BTC", "ETH"] {
        assert!(
            host.set_layer_value(&rule(symbol), "period", Some(Setting::Int(30)))
                .is_err()
        );
    }
    host.save_workspace(&folder, &[]).unwrap();
    assert!(host.workspace_migration_backups().is_empty());
    assert!(!folder.join(BACKUP).exists());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_crash_leaves_a_whole_backup_or_none_and_the_next_save_goes_through() {
    for at in 0.. {
        let folder = empty_folder("workspace-backup-crash");
        let mut host = open_old(&folder);
        let path = folder.join(WORKSPACE_FILE);
        let original = fs::read(&path).unwrap();
        edit(&mut host, "BTC");
        host.disk.fault.replace(crate::disk::fault::Fault {
            at: Some(at),
            crash: true,
            ..Default::default()
        });
        let finished = host.save_workspace(&folder, &[]).is_ok();
        let steps = host.disk.fault.take().log.len();
        let backup = folder.join(BACKUP);
        if backup.exists() {
            assert_eq!(fs::read(&backup).unwrap(), original, "step {at}");
        }
        if fs::read(&path).unwrap() != original {
            assert!(backup.exists(), "step {at}: replaced without a backup");
        }
        host.save_workspace(&folder, &[]).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), original, "step {at}");
        fs::remove_dir_all(folder).unwrap();
        if finished && at >= steps {
            break;
        }
    }
}
