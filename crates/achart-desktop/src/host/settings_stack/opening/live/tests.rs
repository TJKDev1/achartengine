use std::collections::BTreeMap;

use achart_abi::{Settings, SettingsCodec};
use achart_core::{
    HistoryDropped, NodeDescription, NodeError, NodeId, NodeMigration, Owner, SavedEdit,
    SavedHistory, SavedNode, SavedStep, SettingsLayer, Unbuilt, WindowId,
};
use achart_host::settings_schema::{SettingsSchema, Step};

use super::{Host, LayerTarget};
use crate::host::tests::host;
use crate::host::{TargetScope, Variant};
use crate::tests::empty_folder;

const PLUGIN: &str = "test.live";

fn target(plugin: &str, scope: TargetScope) -> LayerTarget {
    LayerTarget {
        plugin: plugin.into(),
        scope,
        variant: Variant::All,
    }
}

fn layer(target: &LayerTarget, version: u32) -> SettingsLayer {
    SettingsLayer {
        scope: target.graph_scope(),
        version,
        values: Settings::new().encode().unwrap(),
    }
}

fn reserved(index: usize, description_version: u32, layer_version: u32) -> Unbuilt {
    let id = NodeId::from_index(index);
    let own = target(PLUGIN, TargetScope::Node(id));
    Unbuilt {
        node: SavedNode {
            id,
            description: NodeDescription {
                kind: PLUGIN.into(),
                settings: Settings::new().encode().unwrap(),
                settings_version: description_version,
            },
        },
        owner: None,
        layers: BTreeMap::from([(own.key(), layer(&own, layer_version))]),
        error: NodeError {
            message: "plugin unavailable".into(),
        },
    }
}

#[test]
fn node_upgrade_only_migrates_older_layers_of_the_compiled_plugin() {
    let mut host = host(&empty_folder("live-layer-upgrade"));
    let old = target(PLUGIN, TargetScope::Workspace);
    let current = target(PLUGIN, TargetScope::Defaults);
    let other = target("test.other", TargetScope::Workspace);
    for (rule, version) in [(&old, 1), (&current, 2), (&other, 1)] {
        host.graph_mut()
            .set_layer(rule.key(), layer(rule, version))
            .unwrap();
    }
    let schema = SettingsSchema {
        version: 2,
        steps: vec![Step {
            to: 2,
            renames: vec![],
            transforms: vec![],
            resets: vec![],
        }],
        ..SettingsSchema::default()
    };

    let (plan, changes) = host.node_upgrade(PLUGIN, &schema).unwrap();
    assert_eq!(
        plan.layers,
        BTreeMap::from([(old.key(), Some(layer(&old, 2)))])
    );
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].target, old);
    assert_eq!((changes[0].from, changes[0].to), (1, 2));
}

#[test]
fn upgrade_layers_keeps_missing_owners_and_future_settings_reserved() {
    let mut host = host(&empty_folder("live-reserved-layers"));
    assert!(host.graph_mut().add_window(WindowId(1)));
    let mut current = reserved(0, 2, 2);
    current.owner = Some(Owner::Window(WindowId(1)));
    let mut missing = reserved(1, 2, 2);
    missing.owner = Some(Owner::Window(WindowId(2)));
    let expected = (current.node.clone(), current.owner);
    let expected_layers = current.layers.clone();
    host.left_out
        .parts_mut()
        .0
        .extend([current, missing, reserved(2, 3, 2), reserved(3, 2, 3)]);

    let mut plan = NodeMigration::default();
    let layers = host.upgrade_layers(PLUGIN, 2, &mut plan);
    assert_eq!(plan.activate, [expected]);
    assert_eq!(layers, expected_layers);
}

#[test]
fn upgrade_history_checks_reserved_removals_and_ignores_other_plugins() {
    let host = host(&empty_folder("live-reserved-history"));
    let entry = reserved(0, 2, 1);
    let own = target(PLUGIN, TargetScope::Node(entry.node.id));
    let other = target("test.other", TargetScope::Workspace);
    let mut history = SavedHistory::default();
    history.undo.push(SavedStep {
        edits: vec![SavedEdit::SetLayer {
            key: other.key(),
            layer: layer(&other, 1),
        }],
        label: None,
    });
    history.redo.push(SavedStep {
        edits: vec![SavedEdit::RemoveLayer { key: own.key() }],
        label: None,
    });
    let unbuilt = [entry];
    assert_eq!(
        Host::upgrade_history(host.graph(), &history, &[], PLUGIN, 2),
        None
    );
    assert_eq!(
        Host::upgrade_history(host.graph(), &history, &unbuilt, PLUGIN, 1),
        None
    );
    assert_eq!(
        Host::upgrade_history(host.graph(), &history, &unbuilt, PLUGIN, 2),
        Some(HistoryDropped::SettingsVersion {
            kind: PLUGIN.into(),
            saved: 1,
            installed: 2,
        })
    );
}
