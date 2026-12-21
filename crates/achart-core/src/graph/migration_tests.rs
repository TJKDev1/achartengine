//! Live settings migrations and their journal (ADR 0062).

use alloc::vec;
use alloc::vec::Vec;
use core::ptr;

use super::derive_tests::build;
use super::replay_tests::describe;
use super::settings_version_tests::upgraded;
use super::undo_tests::{as_orders, chain};
use crate::{
    ConnectError, Connection, Graph, HistoryDropped, HostEdit, LayerScope, MigrationError,
    NodeDescription, NodeId, NodeMigration, Owner, SavedEdit, SavedNode, SettingsLayer, Timestamp,
    UndoError, WindowId,
};

fn add(graph: &mut Graph, kind: &str) -> NodeId {
    graph.add_described(describe(kind), &mut build).unwrap()
}

fn candidate(id: NodeId, kind: &str) -> SavedNode {
    SavedNode {
        id,
        description: NodeDescription {
            settings_version: 2,
            ..describe(kind)
        },
    }
}

fn layer(version: u32) -> SettingsLayer {
    SettingsLayer {
        scope: LayerScope::Workspace,
        version,
        values: vec![1],
    }
}

#[test]
fn migration_rolls_back_a_late_derived_mismatch_without_rebuilding() {
    let mut graph = Graph::new();
    let source = add(&mut graph, "volume");
    let pass = add(&mut graph, "pass");
    let reader = add(&mut graph, "reader");
    let series = graph
        .add_series(super::series_queue_tests::reading(0, &[source]))
        .unwrap();
    graph.connect(source.output(0), pass.input(0)).unwrap();
    graph.connect(pass.output(0), reader.input(0)).unwrap();
    graph.step(Timestamp(1)).unwrap();
    graph.load_older(source, Timestamp(0));
    graph.rngs.first_mut().unwrap().next_u64();
    graph.read.first_mut().unwrap().export = crate::LicenceRule::Forbidden;
    graph.set_layer(vec![1], layer(1)).unwrap();
    assert!(graph.undo(&mut build).unwrap().is_step());
    check_rollback(graph, source, pass, reader, series);
}

fn check_rollback(
    mut graph: Graph,
    source: NodeId,
    pass: NodeId,
    reader: NodeId,
    series: crate::SeriesId,
) {
    let read = graph.read.clone();
    let started = graph.started_at.clone();
    let old = graph.nodes.first().unwrap().as_deref().map(ptr::from_ref);
    let revision = graph.revision();
    let edits = graph.edits.clone();
    let before = graph.save();
    let inboxes = graph.inboxes.clone();
    let rngs = graph.rngs.clone();
    let version = graph.output_version(source.output(0)).unwrap();
    let outputs = graph.outputs_hash();
    let mut builds = Vec::new();
    let plan = NodeMigration {
        replace: vec![candidate(source, "close"), candidate(pass, "pass")],
        ..NodeMigration::default()
    };
    let result = graph.migrate_nodes(
        &plan,
        &mut |description: &NodeDescription| {
            builds.push(description.kind.clone());
            build(description)
        },
        |_, _| None,
    );
    assert!(
        matches!(result, Err(MigrationError::Connect(wire, ConnectError::Mismatch { .. }))
        if wire == Connection::forward(pass.output(0), reader.input(0)))
    );
    assert_eq!(builds, ["close", "pass"]);
    assert_eq!(
        graph.nodes.first().unwrap().as_deref().map(ptr::from_ref),
        old
    );
    assert_eq!(graph.save(), before);
    assert_eq!(graph.revision(), revision);
    assert_eq!(graph.edits, edits);
    assert_eq!(graph.inboxes, inboxes);
    assert_eq!(graph.rngs, rngs);
    assert_eq!(graph.read, read);
    assert_eq!(graph.started_at, started);
    let queued = graph.take_series_changes(series).unwrap();
    assert_eq!(
        queued,
        vec![vec![crate::Change::Reset(
            graph.output(source.output(0)).unwrap().clone()
        )]]
    );
    assert_eq!(graph.output_version(source.output(0)), Some(version));
    assert_eq!(graph.outputs_hash(), outputs);
    assert_eq!(
        graph.output_schema(pass.output(0)),
        graph.output_schema(source.output(0))
    );
    assert!(graph.take_dropped().is_empty());
    assert!(graph.redo(&mut build).unwrap().is_step());
    graph.step(Timestamp(2)).unwrap();
}

fn feedback_plan() -> (Graph, NodeMigration, NodeId) {
    let mut graph = Graph::new();
    let reader = add(&mut graph, "reader");
    let source = add(&mut graph, "volume");
    let looped = add(&mut graph, "looped");
    let pass = add(&mut graph, "pass");
    graph.connect(source.output(0), reader.input(0)).unwrap();
    let mut missing = Vec::new();
    assert!(graph.unbuild(
        looped,
        crate::NodeError {
            message: "missing".into()
        },
        &mut missing,
        &mut Vec::new()
    ));
    graph.set_layer(vec![1], layer(1)).unwrap();
    graph.set_layer(vec![2], layer(1)).unwrap();
    assert!(graph.undo(&mut build).unwrap().is_step());
    let plan = NodeMigration {
        replace: vec![candidate(source, "volume")],
        activate: vec![(candidate(looped, "looped"), None)],
        layers: [(
            vec![3],
            Some(SettingsLayer {
                scope: LayerScope::Node(looped),
                ..layer(2)
            }),
        )]
        .into(),
        disconnect: vec![Connection::forward(source.output(0), reader.input(0))],
        connect: vec![
            Connection::forward(looped.output(0), reader.input(0)),
            Connection::forward(source.output(0), looped.input(0)),
            Connection::feedback(pass.output(0), looped.input(1)),
            Connection::forward(looped.output(0), pass.input(0)),
        ],
    };
    (graph, plan, looped)
}

#[test]
fn migration_builds_once_and_replays_activation_feedback_and_rewiring() {
    let (mut graph, plan, looped) = feedback_plan();
    let mut builds = 0;
    let dropped = graph
        .migrate_nodes(
            &plan,
            &mut |description: &NodeDescription| {
                builds += 1;
                build(description)
            },
            |_, _| None,
        )
        .unwrap();
    assert_eq!(builds, 2);
    assert_eq!(
        dropped,
        Some(HistoryDropped::Mismatched { undo: 5, redo: 0 })
    );
    assert_eq!(graph.save().connections, plan.connect);
    assert_eq!(graph.description(looped).unwrap().settings_version, 2);
    assert_eq!(graph.layer(&[3]).unwrap().version, 2);
    assert!(matches!(
        graph.edits.last(),
        Some(HostEdit::SetHistory { .. })
    ));
    assert!(graph.redo(&mut build).unwrap().is_step());
    assert_eq!(graph.layer(&[2]), Some(&layer(1)));
    assert!(graph.undo(&mut build).unwrap().is_step());
    assert!(graph.undo(&mut build).unwrap().is_step());
    assert!(!graph.can_undo());
    assert!(graph.layer(&[1]).is_none());
    graph.step(Timestamp(2)).unwrap();
    let mut replayed = Graph::new();
    for step in &graph.journal().steps {
        replayed.replay(step, &mut build).unwrap();
    }
    assert_eq!(replayed.save(), graph.save());
    assert_eq!(replayed.outputs_hash(), graph.outputs_hash());
}

#[test]
fn migration_checks_original_layers_and_redo_before_flooring() {
    let mut graph = Graph::new();
    graph.set_layer(vec![1], layer(1)).unwrap();
    graph.remove_layer(&[1]);
    assert!(graph.undo(&mut build).unwrap().is_step());
    let plan = NodeMigration {
        layers: [(vec![1], Some(layer(2)))].into(),
        ..NodeMigration::default()
    };
    let why = HistoryDropped::SettingsVersion {
        kind: "plugin".into(),
        saved: 1,
        installed: 2,
    };
    let result = graph
        .migrate_nodes(&plan, &mut build, |original, history| {
            assert_eq!(original.layer(&[1]), Some(&layer(1)));
            assert!(
                history
                    .redo
                    .iter()
                    .flat_map(|step| &step.edits)
                    .any(|edit| matches!(edit, SavedEdit::RemoveLayer { key } if *key == [1]))
            );
            Some(why.clone())
        })
        .unwrap();
    assert_eq!(result, Some(why));
    assert_eq!(graph.layer(&[1]), Some(&layer(2)));
    assert!(!graph.can_undo());
    assert!(!graph.can_redo());
}

#[test]
fn migration_checks_old_descriptions_even_in_redo() {
    let (mut graph, [_, jitter, ..]) = chain();
    graph
        .replace(jitter, describe("jitter"), &mut upgraded())
        .unwrap();
    assert!(graph.undo(&mut upgraded()).unwrap().is_step());
    let plan = NodeMigration {
        replace: vec![candidate(jitter, "jitter")],
        ..NodeMigration::default()
    };
    assert!(matches!(
        graph.migrate_nodes(&plan, &mut upgraded(), |_, _| None),
        Ok(Some(HistoryDropped::SettingsVersion {
            saved: 1,
            installed: 2,
            ..
        }))
    ));
    assert!(!graph.can_undo());
    assert!(!graph.can_redo());
}

#[test]
fn migration_rejects_busy_and_repeated_targets_before_building() {
    assert_eq!(
        alloc::format!("{}", MigrationError::Busy),
        "a group, repair or history walk is open"
    );
    let mut graph = Graph::new();
    let mut plan = NodeMigration::default();
    graph.begin_repair().unwrap();
    assert_eq!(
        graph.migrate_nodes(&plan, &mut build, |_, _| None),
        Err(MigrationError::Busy)
    );
    graph.end_repair();
    let id = add(&mut graph, "volume");
    graph.begin_group();
    assert_eq!(
        graph.migrate_nodes(&plan, &mut build, |_, _| None),
        Err(MigrationError::Busy)
    );
    graph.end_group();
    plan.replace = vec![candidate(id, "bad"), candidate(id, "bad")];
    let before = graph.save();
    assert_eq!(
        graph.migrate_nodes(&plan, &mut build, |_, _| None),
        Err(MigrationError::Target(id))
    );
    plan.replace.pop();
    assert!(
        matches!(graph.migrate_nodes(&plan, &mut build, |_, _| None), Err(MigrationError::Build(node, _)) if node == id)
    );
    assert_eq!(graph.save(), before);
}

#[test]
fn activation_requires_an_empty_slot_and_a_live_owner() {
    let (mut graph, plan, slot) = feedback_plan();
    let live = plan.replace.first().unwrap().id;
    let before = graph.save();
    for (id, owner) in [(live, None), (slot, Some(Owner::Window(WindowId(99))))] {
        let invalid = NodeMigration {
            activate: vec![(candidate(id, "bad"), owner)],
            ..NodeMigration::default()
        };
        assert_eq!(
            graph.migrate_nodes(&invalid, &mut build, |_, _| None),
            Err(MigrationError::Target(id))
        );
        assert_eq!(graph.save(), before);
    }
}

#[test]
fn invalid_endpoints_and_occupied_inputs_are_rejected_before_building() {
    let mut graph = Graph::new();
    let source = add(&mut graph, "volume");
    let reader = add(&mut graph, "reader");
    let missing = NodeId::from_index(99);
    graph.connect(source.output(0), reader.input(0)).unwrap();
    let before = graph.save();
    for wire in [
        Connection::forward(source.output(0), missing.input(0)),
        Connection::forward(missing.output(0), reader.input(1)),
        Connection::forward(source.output(0), reader.input(0)),
    ] {
        let plan = NodeMigration {
            replace: vec![candidate(source, "bad")],
            connect: vec![wire],
            ..NodeMigration::default()
        };
        assert_eq!(
            graph.migrate_nodes(&plan, &mut build, |_, _| None),
            Err(MigrationError::Wire(wire))
        );
        assert_eq!(graph.save(), before);
    }
}

#[test]
fn migration_checks_both_ports_against_the_candidate() {
    let mut graph = Graph::new();
    let source = add(&mut graph, "volume");
    let reader = add(&mut graph, "reader");
    let wire = Connection::forward(source.output(0), reader.input(0));
    graph.connect(wire.from, wire.to).unwrap();
    let before = graph.save();
    for replacement in [candidate(source, "reader"), candidate(reader, "volume")] {
        let plan = NodeMigration {
            replace: vec![replacement],
            ..NodeMigration::default()
        };
        assert_eq!(
            graph.migrate_nodes(&plan, &mut build, |_, _| None),
            Err(MigrationError::Wire(wire))
        );
        assert_eq!(graph.save(), before);
    }
}

#[test]
fn migration_requires_valid_layers_and_counts_redo_only_clashes() {
    let mut graph = Graph::new();
    graph.set_layer(vec![1], layer(1)).unwrap();
    graph.remove_layer(&[1]);
    assert!(graph.undo(&mut build).unwrap().is_step());
    let missing = SettingsLayer {
        scope: LayerScope::Node(NodeId::from_index(99)),
        ..layer(1)
    };
    for (key, value) in [
        (vec![], Some(layer(1))),
        (vec![2], None),
        (vec![2], Some(missing)),
    ] {
        let plan = NodeMigration {
            layers: [(key.clone(), value)].into(),
            ..NodeMigration::default()
        };
        assert_eq!(
            graph.migrate_nodes(&plan, &mut build, |_, _| None),
            Err(MigrationError::Layer(key))
        );
    }
    let remove = NodeMigration {
        layers: [(vec![1], None)].into(),
        ..NodeMigration::default()
    };
    assert_eq!(
        graph.migrate_nodes(&remove, &mut build, |_, _| None),
        Ok(Some(HistoryDropped::Mismatched { undo: 1, redo: 1 }))
    );
    assert!(graph.layer(&[1]).is_none());
    graph.set_layer(vec![1], layer(1)).unwrap();
    assert!(graph.undo(&mut build).unwrap().is_step());
    let restore = NodeMigration {
        layers: [(vec![1], Some(layer(2)))].into(),
        ..NodeMigration::default()
    };
    assert_eq!(
        graph.migrate_nodes(&restore, &mut build, |_, _| None),
        Ok(Some(HistoryDropped::Mismatched { undo: 0, redo: 1 }))
    );
}

#[test]
fn unrelated_migration_keeps_live_port_signatures_on_both_history_stacks() {
    let mut graph = Graph::new();
    let first = add(&mut graph, "volume");
    graph.remove(first);
    let second = add(&mut graph, "volume");
    assert!(graph.undo(&mut build).unwrap().is_step());
    let plan = NodeMigration {
        layers: [(vec![1], Some(layer(2)))].into(),
        ..NodeMigration::default()
    };
    assert_eq!(
        graph.migrate_nodes(&plan, &mut build, |_, _| None),
        Ok(None)
    );
    let before = graph.save();
    let other_ports = |node| UndoError::OtherPorts {
        edit: HostEdit::Restore {
            node,
            description: describe("volume"),
        },
    };
    assert_eq!(graph.undo(&mut as_orders), Err(other_ports(first)));
    assert_eq!(graph.redo(&mut as_orders), Err(other_ports(second)));
    assert_eq!(graph.save(), before);
}

#[test]
fn migration_returns_a_failed_activation_to_its_empty_slot() {
    let (mut graph, mut plan, looped) = feedback_plan();
    let before = graph.save();
    let pending = graph.edits.clone();
    plan.replace.first_mut().unwrap().description = describe("close");
    assert!(matches!(
        graph.migrate_nodes(&plan, &mut build, |_, _| None),
        Err(MigrationError::Connect(_, ConnectError::Mismatch { .. }))
    ));
    assert!(graph.is_removed(looped));
    assert_eq!(graph.save(), before);
    assert_eq!(graph.edits, pending);
    assert!(graph.take_dropped().is_empty());
    assert!(graph.redo(&mut build).unwrap().is_step());
}

#[test]
fn a_series_migration_can_change_just_the_version_or_just_the_bytes() {
    use alloc::collections::BTreeMap;

    use super::series_tests::line;
    let mut graph = Graph::new();
    let id = graph.add_series(line(1, None, &[])).unwrap();
    for byte in [1, 2] {
        graph
            .migrate_series(2, |_| Some(vec![byte]), &BTreeMap::new(), |_, _| None)
            .unwrap();
        let saved = graph.series(id).unwrap();
        assert_eq!(saved.settings_version, Some(2));
        assert_eq!(saved.settings, [byte]);
    }
}

#[test]
fn series_migration_journals_settings_and_keeps_unrelated_steps() {
    use super::series_tests::line;
    let mut graph = Graph::new();
    let id = graph.add_series(line(1, None, &[])).unwrap();
    let other = graph.add_series(line(3, None, &[])).unwrap();
    graph.set_layer(vec![1], layer(1)).unwrap();
    assert!(graph.undo(&mut build).unwrap().is_step());
    let before = graph.save();
    let invalid = [(vec![], Some(layer(2)))].into();
    assert_eq!(
        graph.migrate_series(2, |_| Some(vec![2]), &invalid, |_, _| None),
        Err(MigrationError::Layer(vec![]))
    );
    assert_eq!(graph.save(), before);
    let edits = [(vec![2], Some(layer(2)))].into();
    let dropped = graph
        .migrate_series(
            2,
            |series| (series == id).then(|| vec![2]),
            &edits,
            |_, _| None,
        )
        .unwrap();
    assert_eq!(
        dropped,
        Some(HistoryDropped::Mismatched { undo: 1, redo: 0 })
    );
    let mut expected = line(2, None, &[]);
    expected.settings_version = Some(2);
    assert_eq!(graph.series(id), Some(&expected));
    assert_eq!(graph.series(other), Some(&line(3, None, &[])));
    assert_eq!(graph.layer(&[2]), Some(&layer(2)));
    assert!(graph.can_redo());
    assert!(graph.undo(&mut build).unwrap().is_step());
    assert!(graph.series(other).is_none());
    assert!(!graph.can_undo());
    graph.step(Timestamp(1)).unwrap();
    let mut replayed = Graph::new();
    for step in &graph.journal().steps {
        replayed.replay(step, &mut build).unwrap();
    }
    assert_eq!(replayed.save(), graph.save());
}
