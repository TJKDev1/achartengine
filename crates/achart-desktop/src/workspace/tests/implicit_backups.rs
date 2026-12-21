use std::fs;

use achart_abi::{Setting, Settings, SettingsCodec};
use achart_core::{Series, SettingsLayer};
use achart_host::{DropReason, Dropped};
use achart_workspace::Workspace;

use super::{WORKSPACE_FILE, add_sma, empty_folder, reopening_host};
use crate::workspace::{LayerMigration, WorkspaceError};
use crate::{Host, LayerTarget, TargetScope, Variant};

const BACKUP: &str = "workspace.achart.sma-v1.json";

fn settings(period: i64) -> Vec<u8> {
    Settings::new().with("period", period).encode().unwrap()
}

fn lost(scope: TargetScope) -> LayerMigration {
    // The live plugin already upgraded once without saving. The file is still v1.
    LayerMigration {
        target: LayerTarget {
            plugin: "achart.sma".into(),
            scope,
            variant: Variant::All,
        },
        from: 2,
        to: 3,
        dropped: vec![Dropped {
            field: "period".into(),
            value: Setting::Int(7),
            reason: DropReason::Reset { step: 3 },
        }],
    }
}

fn add_series(host: &mut Host, version: Option<u32>) -> LayerMigration {
    let id = host
        .graph_mut()
        .add_series(Series {
            kind: "achart.sma".into(),
            settings_version: version,
            settings: settings(7),
            inputs: Vec::new(),
            owner: None,
            placements: Vec::new(),
        })
        .unwrap();
    lost(TargetScope::Series(id))
}

#[test]
fn upgrade_only_protects_versioned_settings_already_on_disk() {
    let folder = empty_folder("workspace-implicit-after-save");
    let mut host = reopening_host(&folder.join("stores"), &[]);
    let unversioned = add_series(&mut host, None);
    host.save_workspace(&folder, &[]).unwrap();

    let series = add_series(&mut host, Some(1));
    host.workspace_file
        .record_upgrade(&[unversioned, series.clone()]);
    host.save_workspace(&folder, &[]).unwrap();
    assert!(host.workspace_migration_backups().is_empty());

    let original = fs::read(folder.join(WORKSPACE_FILE)).unwrap();
    host.workspace_file.record_upgrade(&[series]);
    host.save_workspace(&folder, &[]).unwrap();
    let backup = folder.join(BACKUP);
    assert_eq!(
        host.workspace_migration_backups(),
        std::slice::from_ref(&backup)
    );
    assert_eq!(fs::read(backup).unwrap(), original);
    host.save_workspace(&folder, &[]).unwrap();
    assert!(host.workspace_migration_backups().is_empty());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn reopened_upgrade_reuses_only_a_backup_covering_both_implicit_descriptions() {
    let folder = empty_folder("workspace-implicit-reuse");
    let path = folder.join(WORKSPACE_FILE);
    let backup = folder.join(BACKUP);
    let mut writer = reopening_host(&folder.join("stores"), &[]);
    let node = lost(TargetScope::Node(add_sma(&mut writer, 7)));
    let series = add_series(&mut writer, Some(1));
    writer.save_workspace(&folder, &[]).unwrap();
    let original = fs::read_to_string(&path).unwrap();
    let saved = Workspace::from_json(&original).unwrap().workspace;

    // A fresh host must learn both versions from the file before a later upgrade.
    let mut host = reopening_host(&folder.join("other-stores"), &[]);
    host.open_workspace(&folder).unwrap();
    host.workspace_file
        .record_upgrade(&[node.clone(), series.clone()]);

    let reject = |host: &mut Host, candidate: Workspace| {
        let text = candidate.to_json();
        fs::write(&backup, &text).unwrap();
        assert!(matches!(host.save_workspace(&folder, &[]),
            Err(WorkspaceError::Io { path, .. }) if path == backup));
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        assert_eq!(fs::read_to_string(&backup).unwrap(), text);
        assert!(host.workspace_migration_backups().is_empty());
    };

    let mut other = saved.clone();
    other.graph.nodes[0].description.settings_version = 2;
    reject(&mut host, other);
    let mut other = saved.clone();
    other.graph.nodes[0].description.settings = settings(8);
    reject(&mut host, other);
    let mut other = saved.clone();
    other.graph.series[0].series.settings_version = Some(2);
    reject(&mut host, other);
    let mut other = saved.clone();
    other.graph.series[0].series.settings = settings(8);
    reject(&mut host, other);

    // An explicit layer makes the matching description a cache, not the saved rule.
    for change in [node, series] {
        let mut other = saved.clone();
        other.graph.layers.insert(
            change.target.key(),
            SettingsLayer {
                scope: change.target.graph_scope(),
                version: 1,
                values: settings(8),
            },
        );
        reject(&mut host, other);
    }

    // The backup need not have the same undo history to protect both settings.
    let mut earlier = saved;
    earlier.graph.history.undo.clear();
    let earlier = earlier.to_json();
    assert_ne!(earlier, original);
    fs::write(&backup, &earlier).unwrap();
    host.save_workspace(&folder, &[]).unwrap();
    assert_eq!(
        host.workspace_migration_backups(),
        std::slice::from_ref(&backup)
    );
    assert_eq!(fs::read_to_string(backup).unwrap(), earlier);
    fs::remove_dir_all(folder).unwrap();
}
