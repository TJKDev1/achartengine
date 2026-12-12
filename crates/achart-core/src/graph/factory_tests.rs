//! Tests that every edit building a node tells the factory the node's id (ADR 0055).

use super::replay_tests::{Jitter, RandomWalk, describe};
use super::{Graph, Node, NodeError, NodeId};
use crate::column::Timestamp;
use crate::description::{NodeDescription, NodeFactory};
use alloc::boxed::Box;
use alloc::format;
use alloc::vec::Vec;

/// Builds walks and jitters, and records the id it was given for each node it built.
#[derive(Default)]
struct Recording {
    ids: Vec<NodeId>,
}

impl NodeFactory for Recording {
    fn build(
        &mut self,
        node: NodeId,
        description: &NodeDescription,
    ) -> Result<Box<dyn Node>, NodeError> {
        self.ids.push(node);
        match description.kind.as_str() {
            "walk" => Ok(Box::new(RandomWalk::new(100.0))),
            "jitter" => Ok(Box::<Jitter>::default()),
            other => Err(NodeError {
                message: format!("there is no {other} node"),
            }),
        }
    }
}

fn ids(raw: &[usize]) -> Vec<NodeId> {
    raw.iter().copied().map(NodeId::from_index).collect()
}

/// A walk feeding a jitter, after a removed node, so neither id is 0, with the jitter
/// replaced, everything restarted, and the jitter removed and put back by an undo. Each edit is
/// in a step of its own, so the journal records them.
fn edited(factory: &mut Recording) -> Graph {
    let mut graph = Graph::with_seed(3);
    let gap = graph.add_described(describe("walk"), factory).unwrap();
    assert!(graph.remove(gap), "the first node is removed");
    let walk = graph.add_described(describe("walk"), factory).unwrap();
    let jitter = graph.add_described(describe("jitter"), factory).unwrap();
    graph.connect(walk.output(0), jitter.input(0)).unwrap();
    graph.step(Timestamp(1)).unwrap();
    graph.replace(jitter, describe("jitter"), factory).unwrap();
    graph.step(Timestamp(2)).unwrap();
    graph.restart(walk, factory).unwrap();
    graph.step(Timestamp(3)).unwrap();
    assert!(graph.remove(jitter), "the jitter is removed");
    assert!(
        graph.undo(factory).unwrap().is_step(),
        "the removal is undone"
    );
    graph.step(Timestamp(4)).unwrap();
    graph
}

#[test]
fn edits_tell_the_factory_each_nodes_id() {
    let mut factory = Recording::default();
    let graph = edited(&mut factory);
    assert_eq!(
        factory.ids,
        ids(&[0, 1, 2, 2, 1, 2, 2]),
        "three adds, a replace of the jitter, a restart of both, and an undo of the removal"
    );

    let mut replayed = Recording::default();
    let mut again = Graph::with_seed(graph.journal().seed);
    for step in &graph.journal().steps {
        again.replay(step, &mut replayed).unwrap();
    }
    assert_eq!(replayed.ids, factory.ids, "a replay builds the same ids");
}

#[test]
fn a_load_and_the_undos_after_it_tell_the_factory_each_nodes_id() {
    let saved = edited(&mut Recording::default()).save();
    let mut factory = Recording::default();
    let mut loaded = Graph::load(&saved, &mut factory).unwrap().graph;
    assert_eq!(factory.ids, ids(&[1, 2]), "the load skips the empty id 0");
    assert!(
        loaded.redo(&mut factory).unwrap().is_step(),
        "the jitter is removed again"
    );
    assert!(loaded.undo(&mut factory).unwrap().is_step(), "and put back");
    assert!(
        loaded.undo(&mut factory).unwrap().is_step(),
        "the restart is undone"
    );
    assert_eq!(
        factory.ids,
        ids(&[1, 2, 2, 1, 2]),
        "the jitter put back, then the walk and the jitter restarted"
    );
}
