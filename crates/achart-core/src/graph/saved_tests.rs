//! Tests of saving a graph and loading it back (#128).

use super::chart_tests::{LEFT, hourly};
use super::replay_tests::{RandomWalk, describe, factory, replay_all, run};
use super::{
    ConnectError, Connection, Graph, LoadError, MAX_LOADED_ID, NodeError, NodeId, SavedGraph,
    SavedHistory, SavedNode, Unbuilt, Unconnected,
};
use crate::chart::ChartId;
use crate::column::Timestamp;
use crate::description::NodeDescription;
use crate::drawing::{Drawing, DrawingId};
use crate::journal::HostEdit;
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

/// `walk → jitter → jitter`, with a removed jitter between them so the ids have a gap: the
/// walk is 0, the jitters 2 and 3.
fn chain(seed: u64) -> Graph {
    let mut graph = Graph::with_seed(seed);
    let mut nodes = factory(RandomWalk::new(100.0));
    let walk = graph.add_described(describe("walk"), &mut nodes).unwrap();
    let removed = graph.add_described(describe("jitter"), &mut nodes).unwrap();
    let first = graph.add_described(describe("jitter"), &mut nodes).unwrap();
    let second = graph.add_described(describe("jitter"), &mut nodes).unwrap();
    graph.remove(removed);
    graph.connect(walk.output(0), first.input(0)).unwrap();
    graph.connect(first.output(0), second.input(0)).unwrap();
    graph
}

fn node(id: usize, kind: &str) -> SavedNode {
    SavedNode {
        id: NodeId::from_index(id),
        description: describe(kind),
    }
}

fn wire(from: usize, to: usize) -> Connection {
    Connection::forward(
        NodeId::from_index(from).output(0),
        NodeId::from_index(to).input(0),
    )
}

#[test]
fn a_save_lists_the_seed_nodes_and_connections() {
    let saved = chain(9).save();
    assert_eq!(
        SavedGraph {
            history: SavedHistory::default(),
            ..saved
        },
        SavedGraph {
            seed: 9,
            nodes: vec![node(0, "walk"), node(2, "jitter"), node(3, "jitter")],
            connections: vec![wire(0, 2), wire(2, 3)],
            drawings: Vec::new(),
            windows: alloc::collections::BTreeSet::new(),
            charts: alloc::collections::BTreeMap::new(),
            owners: alloc::collections::BTreeMap::new(),
            layers: alloc::collections::BTreeMap::new(),
            series: Vec::new(),
            history: SavedHistory::default(),
        }
    );
}

#[test]
fn a_loaded_graph_runs_as_the_saved_one_did() {
    let mut saved = chain(9);
    let loaded = Graph::load(&saved.save(), &mut factory(RandomWalk::new(100.0))).unwrap();
    assert!(loaded.unbuilt.is_empty(), "every node builds");
    assert!(loaded.unconnected.is_empty(), "every connection fits");
    let mut graph = loaded.graph;
    assert_eq!(graph.save(), saved.save(), "the same graph saves the same");

    let source = NodeId::from_index(0);
    run(&mut saved, source, 4);
    run(&mut graph, source, 4);
    // Same seed and ids, so the walk and both jitters draw the same numbers.
    assert_eq!(
        graph.outputs_hash(),
        saved.outputs_hash(),
        "the same outputs"
    );
}

#[test]
fn a_missing_node_is_reported_and_the_rest_loads() {
    let saved = SavedGraph {
        seed: 1,
        nodes: vec![node(0, "walk"), node(1, "plugin"), node(2, "jitter")],
        connections: vec![wire(0, 1), wire(0, 2)],
        drawings: Vec::new(),
        windows: alloc::collections::BTreeSet::new(),
        charts: alloc::collections::BTreeMap::new(),
        owners: alloc::collections::BTreeMap::new(),
        layers: alloc::collections::BTreeMap::new(),
        series: Vec::new(),
        history: SavedHistory::default(),
    };
    let loaded = Graph::load(&saved, &mut factory(RandomWalk::new(100.0))).unwrap();
    assert_eq!(
        loaded.unbuilt,
        vec![Unbuilt {
            node: node(1, "plugin"),
            owner: None,
            layers: alloc::collections::BTreeMap::new(),
            error: NodeError {
                message: "there is no plugin node".to_owned(),
            },
        }],
        "the node the factory can't build"
    );
    assert_eq!(
        loaded.unconnected,
        vec![Unconnected {
            connection: wire(0, 1),
            error: ConnectError::NoSuchInput {
                input: NodeId::from_index(1).input(0),
            },
        }],
        "the connection to it"
    );
    let mut graph = loaded.graph;
    assert_eq!(
        graph.save(),
        SavedGraph {
            seed: 1,
            nodes: vec![node(0, "walk"), node(2, "jitter")],
            connections: vec![wire(0, 2)],
            drawings: Vec::new(),
            windows: alloc::collections::BTreeSet::new(),
            charts: alloc::collections::BTreeMap::new(),
            owners: alloc::collections::BTreeMap::new(),
            layers: alloc::collections::BTreeMap::new(),
            series: Vec::new(),
            history: SavedHistory::default(),
        },
        "the jitter keeps id 2 and its connection"
    );
    run(&mut graph, NodeId::from_index(0), 1);
    assert!(
        graph.output(NodeId::from_index(2).output(0)).is_some(),
        "the rest runs"
    );
}

#[test]
fn keep_unbuilt_puts_a_missing_node_back_into_the_next_save() {
    let saved = SavedGraph {
        seed: 1,
        nodes: vec![node(0, "walk"), node(1, "plugin"), node(2, "jitter")],
        connections: vec![wire(0, 1), wire(1, 2)],
        drawings: Vec::new(),
        windows: alloc::collections::BTreeSet::new(),
        charts: alloc::collections::BTreeMap::new(),
        owners: alloc::collections::BTreeMap::new(),
        layers: alloc::collections::BTreeMap::new(),
        series: Vec::new(),
        history: SavedHistory::default(),
    };
    let loaded = Graph::load(&saved, &mut factory(RandomWalk::new(100.0))).unwrap();
    let mut again = loaded.graph.save();
    again.keep_unbuilt(&loaded.unbuilt, &loaded.unconnected);
    assert_eq!(again, saved, "the plugin node and both its connections");
}

#[test]
fn keep_unbuilt_leaves_an_input_wired_since_the_load() {
    let saved = SavedGraph {
        seed: 1,
        nodes: vec![node(0, "walk"), node(1, "plugin"), node(2, "jitter")],
        connections: vec![wire(1, 2)],
        drawings: Vec::new(),
        windows: alloc::collections::BTreeSet::new(),
        charts: alloc::collections::BTreeMap::new(),
        owners: alloc::collections::BTreeMap::new(),
        layers: alloc::collections::BTreeMap::new(),
        series: Vec::new(),
        history: SavedHistory::default(),
    };
    let loaded = Graph::load(&saved, &mut factory(RandomWalk::new(100.0))).unwrap();
    let mut graph = loaded.graph;
    graph
        .connect(
            NodeId::from_index(0).output(0),
            NodeId::from_index(2).input(0),
        )
        .unwrap();
    let mut again = graph.save();
    again.keep_unbuilt(&loaded.unbuilt, &loaded.unconnected);
    assert_eq!(
        again.connections,
        vec![wire(0, 2)],
        "the jitter's input keeps its new source"
    );
    assert_eq!(again.nodes.len(), 3, "the plugin node is still saved");
}

#[test]
fn keep_unbuilt_ignores_failed_connections_between_built_nodes() {
    let saved = SavedGraph {
        seed: 1,
        nodes: vec![node(0, "walk"), node(1, "plugin"), node(2, "walk")],
        // A walk has no inputs, so this connection fails though both nodes build.
        connections: vec![wire(0, 2)],
        drawings: Vec::new(),
        windows: alloc::collections::BTreeSet::new(),
        charts: alloc::collections::BTreeMap::new(),
        owners: alloc::collections::BTreeMap::new(),
        layers: alloc::collections::BTreeMap::new(),
        series: Vec::new(),
        history: SavedHistory::default(),
    };
    let loaded = Graph::load(&saved, &mut factory(RandomWalk::new(100.0))).unwrap();
    assert_eq!(loaded.unconnected.len(), 1, "the connection fails");
    let mut again = loaded.graph.save();
    again.keep_unbuilt(&loaded.unbuilt, &loaded.unconnected);
    assert!(again.connections.is_empty(), "it isn't saved again");
}

#[test]
fn keep_unbuilt_drops_a_connection_to_a_node_removed_since() {
    let saved = SavedGraph {
        seed: 1,
        nodes: vec![node(0, "walk"), node(1, "plugin"), node(2, "walk")],
        connections: vec![wire(0, 1)],
        drawings: Vec::new(),
        windows: alloc::collections::BTreeSet::new(),
        charts: alloc::collections::BTreeMap::new(),
        owners: alloc::collections::BTreeMap::new(),
        layers: alloc::collections::BTreeMap::new(),
        series: Vec::new(),
        history: SavedHistory::default(),
    };
    let loaded = Graph::load(&saved, &mut factory(RandomWalk::new(100.0))).unwrap();
    let mut graph = loaded.graph;
    graph.remove(NodeId::from_index(0));
    let mut again = graph.save();
    again.keep_unbuilt(&loaded.unbuilt, &loaded.unconnected);
    assert_eq!(
        again.nodes,
        vec![node(1, "plugin"), node(2, "walk")],
        "the plugin node and the other walk"
    );
    assert!(again.connections.is_empty(), "the first walk is gone");
}

#[test]
fn keep_unbuilt_doesnt_add_a_node_twice() {
    let saved = SavedGraph {
        seed: 1,
        nodes: vec![node(0, "plugin")],
        connections: Vec::new(),
        drawings: Vec::new(),
        windows: alloc::collections::BTreeSet::new(),
        charts: alloc::collections::BTreeMap::new(),
        owners: alloc::collections::BTreeMap::new(),
        layers: alloc::collections::BTreeMap::new(),
        series: Vec::new(),
        history: SavedHistory::default(),
    };
    let loaded = Graph::load(&saved, &mut factory(RandomWalk::new(100.0))).unwrap();
    let mut again = loaded.graph.save();
    again.keep_unbuilt(&loaded.unbuilt, &loaded.unconnected);
    again.keep_unbuilt(&loaded.unbuilt, &loaded.unconnected);
    assert_eq!(again, saved);
}

#[test]
fn a_new_node_after_a_load_gets_a_fresh_id() {
    let saved = SavedGraph {
        seed: 1,
        nodes: vec![node(0, "walk"), node(3, "plugin")],
        connections: Vec::new(),
        drawings: Vec::new(),
        windows: alloc::collections::BTreeSet::new(),
        charts: alloc::collections::BTreeMap::new(),
        owners: alloc::collections::BTreeMap::new(),
        layers: alloc::collections::BTreeMap::new(),
        series: Vec::new(),
        history: SavedHistory::default(),
    };
    let mut nodes = factory(RandomWalk::new(100.0));
    let mut graph = Graph::load(&saved, &mut nodes).unwrap().graph;
    let added = graph.add_described(describe("walk"), &mut nodes).unwrap();
    assert_eq!(added, NodeId::from_index(4), "past the unbuilt node's id");
}

#[test]
fn ids_must_ascend() {
    for (case, ids) in [("repeated", [1, 1]), ("descending", [2, 1])] {
        let saved = SavedGraph {
            seed: 0,
            nodes: ids.iter().map(|&id| node(id, "walk")).collect(),
            connections: Vec::new(),
            drawings: Vec::new(),
            windows: alloc::collections::BTreeSet::new(),
            charts: alloc::collections::BTreeMap::new(),
            owners: alloc::collections::BTreeMap::new(),
            layers: alloc::collections::BTreeMap::new(),
            series: Vec::new(),
            history: SavedHistory::default(),
        };
        let refused = Graph::load(&saved, &mut factory(RandomWalk::new(100.0))).err();
        assert_eq!(
            refused,
            Some(LoadError::IdsOutOfOrder {
                node: NodeId::from_index(1)
            }),
            "{case}"
        );
    }
}

#[test]
fn ids_have_a_limit() {
    let ids = |id| [node(0, "walk"), node(id, "walk")];
    let at_limit = SavedGraph {
        seed: 0,
        nodes: ids(MAX_LOADED_ID).to_vec(),
        connections: Vec::new(),
        drawings: Vec::new(),
        windows: alloc::collections::BTreeSet::new(),
        charts: alloc::collections::BTreeMap::new(),
        owners: alloc::collections::BTreeMap::new(),
        layers: alloc::collections::BTreeMap::new(),
        series: Vec::new(),
        history: SavedHistory::default(),
    };
    let loaded = Graph::load(&at_limit, &mut factory(RandomWalk::new(100.0)));
    assert!(
        loaded.is_ok_and(|loaded| loaded.unbuilt.is_empty()),
        "the limit itself"
    );
    let saved = SavedGraph {
        seed: 0,
        nodes: ids(MAX_LOADED_ID + 1).to_vec(),
        connections: Vec::new(),
        drawings: Vec::new(),
        windows: alloc::collections::BTreeSet::new(),
        charts: alloc::collections::BTreeMap::new(),
        owners: alloc::collections::BTreeMap::new(),
        layers: alloc::collections::BTreeMap::new(),
        series: Vec::new(),
        history: SavedHistory::default(),
    };
    assert_eq!(
        Graph::load(&saved, &mut factory(RandomWalk::new(100.0))).err(),
        Some(LoadError::IdTooHigh {
            node: NodeId::from_index(MAX_LOADED_ID + 1)
        }),
        "one above"
    );
    let error = LoadError::IdTooHigh {
        node: NodeId::from_index(5),
    };
    assert_eq!(
        alloc::format!("{error}"),
        "node 5 is above the highest id a load takes, 65536"
    );
}

#[test]
fn a_load_itself_cant_be_undone() {
    let mut nodes = factory(RandomWalk::new(100.0));
    let saved = SavedGraph {
        history: SavedHistory::default(),
        ..chain(0).save()
    };
    let mut graph = Graph::load(&saved, &mut nodes).unwrap().graph;
    assert!(!graph.can_undo(), "nothing to undo");
    assert_eq!(
        graph.undo(&mut nodes).map(|walked| walked.is_step()),
        Ok(false)
    );
}

#[test]
fn a_loaded_graph_replays_from_its_journal() {
    let saved = SavedGraph {
        seed: 3,
        nodes: vec![node(0, "walk"), node(2, "plugin"), node(3, "jitter")],
        connections: vec![wire(0, 3)],
        drawings: Vec::new(),
        windows: alloc::collections::BTreeSet::new(),
        charts: alloc::collections::BTreeMap::new(),
        owners: alloc::collections::BTreeMap::new(),
        layers: alloc::collections::BTreeMap::new(),
        series: Vec::new(),
        history: SavedHistory::default(),
    };
    let mut graph = Graph::load(&saved, &mut factory(RandomWalk::new(100.0)))
        .unwrap()
        .graph;
    run(&mut graph, NodeId::from_index(0), 3);
    let first = graph.journal().steps.first().unwrap();
    assert_eq!(
        first.edits.get(1..3),
        Some(
            &[
                HostEdit::Reserve {
                    node: NodeId::from_index(1)
                },
                HostEdit::Reserve {
                    node: NodeId::from_index(2)
                },
            ][..]
        ),
        "the gap and the unbuilt node are journaled"
    );

    let mut replayed = Graph::with_seed(3);
    let mut nodes = factory(RandomWalk::new(100.0));
    for step in &graph.journal().steps {
        replayed.replay(step, &mut nodes).unwrap();
    }
    assert_eq!(replayed.save(), graph.save(), "the same graph");
    assert_eq!(
        replayed.outputs_hash(),
        graph.outputs_hash(),
        "the same outputs"
    );
}

#[test]
fn a_reserve_replays_only_at_the_next_id() {
    let mut graph = Graph::new();
    let mut nodes = factory(RandomWalk::new(100.0));
    graph.add_described(describe("walk"), &mut nodes).unwrap();
    let step = crate::journal::JournalStep {
        edits: vec![HostEdit::Reserve {
            node: NodeId::from_index(0),
        }],
        now: Timestamp(1),
        entries: Vec::new(),
    };
    assert!(
        graph.replay(&step, &mut nodes).is_err(),
        "id 0 is already taken"
    );
}

#[test]
fn a_reserve_reads_as_leaving_the_id_empty() {
    let edit = HostEdit::Reserve {
        node: NodeId::from_index(4),
    };
    assert_eq!(alloc::format!("{edit}"), "leave node 4 empty");
}

#[test]
fn a_load_error_names_the_node() {
    let error = LoadError::IdsOutOfOrder {
        node: NodeId::from_index(2),
    };
    assert_eq!(
        alloc::format!("{error}"),
        "node 2 comes after a node with the same or a higher id; ids must ascend"
    );
}

#[test]
fn node_ids_convert_to_and_from_their_index() {
    assert_eq!(NodeId::from_index(7).index(), 7);
    assert_eq!(alloc::format!("{}", NodeId::from_index(7)), "node 7");
}

#[test]
fn the_next_node_id_is_the_one_the_next_node_gets() {
    let mut graph = Graph::new();
    assert_eq!(graph.next_node_id(), NodeId::from_index(0));
    for removed in [true, false] {
        let next = graph.next_node_id();
        let node = graph.add_node(Box::new(RandomWalk::new(1.0)), describe("walk"));
        assert_eq!(node, next);
        assert!(!removed || graph.remove(node));
        assert_eq!(graph.next_node_id().index(), node.index() + 1);
    }
    let next = graph.next_node_id();
    let mut nodes = factory(RandomWalk::new(1.0));
    graph.add_described(describe("walk"), &mut nodes).unwrap();
    assert!(graph.undo(&mut nodes).unwrap().is_step(), "the add");
    assert_eq!(graph.next_node_id().index(), next.index() + 1);
}

#[test]
fn a_description_survives_a_save() {
    let mut graph = Graph::new();
    let description = NodeDescription {
        kind: "walk".to_owned(),
        settings: vec![0x80],
        settings_version: 1,
    };
    graph
        .add_described(description.clone(), &mut factory(RandomWalk::new(1.0)))
        .unwrap();
    assert_eq!(
        graph.save().nodes.first().map(|node| &node.description),
        Some(&description)
    );
}

/// A drawing made with `tool`, whose state is `state`, on pane 0 of chart 0.
fn drawing(tool: &str, state: &[u8]) -> Drawing {
    Drawing {
        tool: tool.to_owned(),
        ..super::drawing_tests::line(state)
    }
}

/// The chain with chart 0 in window `LEFT`, and three drawings added on it, the first one's
/// state changed and the second removed, so ids 0 and 2 are left. Id 2 is from a tool no app
/// has.
fn chain_with_drawings() -> Graph {
    let mut graph = chain(4);
    assert!(graph.add_window(LEFT));
    assert_eq!(graph.add_chart(hourly("BTC", LEFT)), Ok(ChartId(0)));
    let first = graph.add_drawing(drawing("line", &[1])).unwrap();
    let removed = graph.add_drawing(drawing("line", &[2])).unwrap();
    graph
        .add_drawing(drawing("missing-plugin-tool", &[3]))
        .unwrap();
    graph.set_drawing_state(first, vec![9]);
    graph.remove_drawing(removed);
    graph
}

/// Each drawing's id and the drawing, in draw order.
fn drawings(graph: &Graph) -> Vec<(DrawingId, Drawing)> {
    graph
        .drawings()
        .map(|(id, kept)| (id, kept.clone()))
        .collect()
}

#[test]
fn a_save_lists_the_drawings_in_draw_order() {
    assert_eq!(
        chain_with_drawings().save().drawings,
        vec![drawing("line", &[9]), drawing("missing-plugin-tool", &[3])],
        "the drawings left, with their latest states"
    );
}

#[test]
fn a_load_numbers_the_drawings_again_in_their_order() {
    let saved = chain_with_drawings().save();
    let loaded = Graph::load(&saved, &mut factory(RandomWalk::new(100.0))).unwrap();
    assert_eq!(
        drawings(&loaded.graph),
        vec![
            (DrawingId(0), drawing("line", &[9])),
            (DrawingId(1), drawing("missing-plugin-tool", &[3])),
        ],
        "ids from 0, in the saved order"
    );
    assert_eq!(
        loaded.graph.save(),
        saved,
        "a drawing whose tool no app has is saved again too"
    );
}

#[test]
fn a_loaded_drawing_is_not_an_edit_to_undo() {
    let saved = SavedGraph {
        history: SavedHistory::default(),
        ..chain_with_drawings().save()
    };
    let mut nodes = factory(RandomWalk::new(100.0));
    let mut graph = Graph::load(&saved, &mut nodes).unwrap().graph;
    assert!(!graph.can_undo(), "nothing to undo");
    graph.add_drawing(drawing("line", &[5])).unwrap();
    assert_eq!(
        graph.undo(&mut nodes).map(|walked| walked.is_step()),
        Ok(true),
        "the new drawing is undone"
    );
    assert_eq!(
        graph.undo(&mut nodes).map(|walked| walked.is_step()),
        Ok(false),
        "and nothing before it"
    );
    assert_eq!(
        graph.save().drawings,
        saved.drawings,
        "the loaded drawings stay"
    );
}

#[test]
fn a_loaded_graph_replays_with_its_drawings() {
    let mut loaded = Graph::load(
        &chain_with_drawings().save(),
        &mut factory(RandomWalk::new(100.0)),
    )
    .unwrap()
    .graph;
    loaded.step(Timestamp(1)).unwrap();
    let (replayed, results) = replay_all(&loaded, RandomWalk::new(100.0));
    assert_eq!(results, vec![Ok(())], "the replay applies every edit");
    assert_eq!(drawings(&replayed), drawings(&loaded), "the same drawings");
}
