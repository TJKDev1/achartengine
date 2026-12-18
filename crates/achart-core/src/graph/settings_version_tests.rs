//! Tests of dropping an undo history that names a plugin's old settings version (ADR 0062,
//! #328).

use super::replay_tests::{RandomWalk, describe, factory, replay_all};
use super::undo_tests::chain;
use super::{Graph, HistoryDropped, Node, NodeError, NodeId, SavedEdit, SavedGraph};
use crate::column::Timestamp;
use crate::description::{NodeDescription, NodeFactory};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

/// A factory that builds this file's nodes and builds `kind` at settings `version`.
pub(super) struct AtVersion {
    kind: &'static str,
    version: u32,
}

impl NodeFactory for AtVersion {
    fn build(
        &mut self,
        _node: NodeId,
        description: &NodeDescription,
    ) -> Result<Box<dyn Node>, NodeError> {
        factory(RandomWalk::new(100.0))(description)
    }

    fn settings_version(&self, kind: &str) -> Option<u32> {
        (kind == self.kind).then_some(self.version)
    }
}

/// A factory that builds the jitter at settings version 2.
pub(super) fn upgraded() -> AtVersion {
    AtVersion {
        kind: "jitter",
        version: 2,
    }
}

/// What a history drops for naming version 1 of the jitter, which [`upgraded`] builds at 2.
fn jitter_upgraded() -> HistoryDropped {
    HistoryDropped::SettingsVersion {
        kind: "jitter".to_owned(),
        saved: 1,
        installed: 2,
    }
}

/// The chain, with an undo history that puts back a removed jitter.
pub(super) fn removed_jitter() -> SavedGraph {
    let (mut graph, [_, jitter, ..]) = chain();
    assert!(graph.remove(jitter));
    graph.save()
}

#[test]
fn a_load_drops_a_history_at_another_settings_version() {
    let saved = removed_jitter();
    let loaded = Graph::load(&saved, &mut upgraded()).unwrap();
    assert_eq!(loaded.history_dropped, Some(jitter_upgraded()));
    assert!(!loaded.graph.can_undo(), "nothing to undo");

    let cases = [
        (
            "at the same version",
            AtVersion {
                kind: "jitter",
                version: 1,
            },
        ),
        (
            "another kind upgraded",
            AtVersion {
                kind: "walk",
                version: 2,
            },
        ),
    ];
    for (case, mut nodes) in cases {
        let loaded = Graph::load(&saved, &mut nodes).unwrap();
        assert_eq!(loaded.history_dropped, None, "{case}");
        assert!(loaded.graph.can_undo(), "{case}: kept");
    }
    // A factory that knows no version skips the check, even for a description at version 2.
    let mut at_2 = saved;
    for edit in at_2
        .history
        .undo
        .iter_mut()
        .flat_map(|step| &mut step.edits)
    {
        if let SavedEdit::Restore { node } = edit {
            node.description.settings_version = 2;
        }
    }
    assert_ne!(
        at_2.history,
        removed_jitter().history,
        "a restore at version 2"
    );
    let loaded = Graph::load(&at_2, &mut factory(RandomWalk::new(100.0))).unwrap();
    assert_eq!(
        loaded.history_dropped, None,
        "a factory that knows no version"
    );
    assert!(loaded.graph.can_undo(), "kept");
}

#[test]
fn every_description_in_the_history_is_checked() {
    let (mut graph, [_, jitter, ..]) = chain();
    let mut nodes = factory(RandomWalk::new(100.0));
    graph
        .replace(jitter, describe("jitter"), &mut nodes)
        .unwrap();
    assert!(graph.undo(&mut nodes).unwrap().is_step());
    let to_redo = graph.save();
    let redo_edits: Vec<&SavedEdit> = to_redo
        .history
        .redo
        .iter()
        .flat_map(|step| &step.edits)
        .collect();
    assert!(
        matches!(redo_edits.as_slice(), [SavedEdit::Replace { .. }]),
        "a replace to redo"
    );
    graph.restart(jitter, &mut nodes).unwrap();
    let to_undo = graph.save();
    assert!(
        to_undo
            .history
            .undo
            .iter()
            .flat_map(|step| &step.edits)
            .any(|edit| matches!(edit, SavedEdit::Restart { .. })),
        "a restart to undo"
    );
    for (case, saved) in [
        ("a replace to redo", to_redo),
        ("a restart to undo", to_undo),
    ] {
        let loaded = Graph::load(&saved, &mut upgraded()).unwrap();
        assert_eq!(loaded.history_dropped, Some(jitter_upgraded()), "{case}");
    }
}

#[test]
fn an_upgrade_drops_the_live_history_and_a_replay_does_too() {
    let (mut graph, [_, jitter, ..]) = chain();
    assert!(graph.remove(jitter));
    assert_eq!(
        graph.check_history(&AtVersion {
            kind: "jitter",
            version: 1
        }),
        None,
        "the same version"
    );
    assert!(graph.can_undo(), "kept");
    assert_eq!(graph.check_history(&upgraded()), Some(jitter_upgraded()));
    assert!(!graph.can_undo(), "dropped");
    graph.step(Timestamp(10)).unwrap();
    let (replayed, results) = replay_all(&graph, RandomWalk::new(100.0));
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    assert!(!replayed.can_undo(), "the replay drops it too");
}

#[test]
fn the_reasons_read_as_sentences() {
    let messages = [
        (
            HistoryDropped::Incomplete,
            "the undo history was dropped, because a node wasn't built or a connection wasn't \
             made",
        ),
        (
            HistoryDropped::Mismatched { undo: 2, redo: 1 },
            "the load cut 2 steps to undo and 1 step to redo from the undo history, because \
             they don't match the graph",
        ),
        (
            HistoryDropped::Mismatched { undo: 1, redo: 0 },
            "the load cut 1 step to undo and 0 steps to redo from the undo history, because \
             they don't match the graph",
        ),
        (
            jitter_upgraded(),
            "the undo history was dropped, because it names settings version 1 of jitter, \
             which is at version 2 now",
        ),
    ];
    for (reason, expected) in messages {
        assert_eq!(reason.to_string(), expected);
    }
}

#[test]
fn a_history_lists_the_descriptions_it_builds_from() {
    assert_eq!(
        removed_jitter().history.descriptions().collect::<Vec<_>>(),
        vec![&describe("jitter")],
        "the description a restore builds from"
    );
}
