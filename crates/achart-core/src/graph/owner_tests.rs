//! Tests of each node's owner: setting it, removing what a chart or a window owns with it, undo
//! and redo, replays and saves (ADR 0062, #326).

use super::chart_tests::{LEFT, RIGHT, assert_refused, edits, hourly, redo, undo};
use super::replay_tests::{RandomWalk, describe, factory, replay_all};
use super::{
    Connection, Graph, LoadError, NodeId, SavedEdit, SavedGraph, SavedHistory, SavedNode,
    SavedStep, Unbuilt,
};
use crate::chart::{AddOwnedError, ChartId, Owner, OwnerError, WindowId};
use crate::journal::HostEdit;
use alloc::boxed::Box;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

const BTC: ChartId = ChartId(0);
const ETH: ChartId = ChartId(1);

/// A graph with windows `LEFT` and `RIGHT`, BTC as chart 0 in `LEFT` and ETH as chart 1 in
/// `RIGHT`, and no nodes.
fn two_charts() -> Graph {
    let mut graph = Graph::with_seed(5);
    assert!(graph.add_window(LEFT));
    assert!(graph.add_window(RIGHT));
    assert_eq!(graph.add_chart(hourly("BTC", LEFT)), Ok(BTC));
    assert_eq!(graph.add_chart(hourly("ETH", RIGHT)), Ok(ETH));
    graph
}

/// Adds a walk owned by `owner`.
fn add_walk(graph: &mut Graph, owner: Owner) -> NodeId {
    graph
        .add_owned(Box::new(RandomWalk::new(100.0)), describe("walk"), owner)
        .unwrap()
}

/// [`two_charts`] with node 0 owned by BTC, node 1 by ETH, node 2 by `LEFT`, node 3 by
/// `RIGHT` and node 4 by nothing.
fn owned_nodes() -> Graph {
    let mut graph = two_charts();
    add_walk(&mut graph, Owner::Chart(BTC));
    add_walk(&mut graph, Owner::Chart(ETH));
    add_walk(&mut graph, Owner::Window(LEFT));
    add_walk(&mut graph, Owner::Window(RIGHT));
    graph
        .add_described(describe("walk"), &mut factory(RandomWalk::new(100.0)))
        .unwrap();
    graph
}

/// Each node's id and owner, in order of id, for the nodes the graph has.
fn owners(graph: &Graph) -> Vec<(usize, Option<Owner>)> {
    (0..graph.nodes.len())
        .map(NodeId)
        .filter(|&node| graph.exists(node))
        .map(|node| (node.0, graph.owner(node)))
        .collect()
}

#[test]
fn an_owned_add_is_one_step_with_its_owner() {
    let mut graph = two_charts();
    edits(&mut graph);
    let node = add_walk(&mut graph, Owner::Chart(BTC));
    assert_eq!(graph.owner(node), Some(Owner::Chart(BTC)));
    assert_eq!(graph.owned_by(Owner::Chart(BTC)), vec![node]);
    assert_eq!(graph.owned_by(Owner::Chart(ETH)), vec![]);
    assert_eq!(
        edits(&mut graph),
        vec![
            HostEdit::BeginGroup { label: None },
            HostEdit::Add {
                node,
                description: describe("walk"),
            },
            HostEdit::SetOwner {
                node,
                owner: Some(Owner::Chart(BTC)),
            },
            HostEdit::EndGroup,
        ],
        "the owner is journaled right after the add"
    );
    undo(&mut graph);
    assert!(!graph.exists(node), "one undo takes the node back");
    assert_eq!(graph.owned_by(Owner::Chart(BTC)), vec![], "with its owner");
    redo(&mut graph);
    assert_eq!(
        graph.owner(node),
        Some(Owner::Chart(BTC)),
        "a redo puts both back"
    );
}

#[test]
fn an_add_for_a_missing_owner_is_refused() {
    let mut graph = two_charts();
    edits(&mut graph);
    let gone = Owner::Chart(ChartId(7));
    let added = graph.add_owned(Box::new(RandomWalk::new(100.0)), describe("walk"), gone);
    assert_eq!(added, Err(OwnerError::NoSuchOwner(gone)));
    assert_eq!(owners(&graph), vec![], "no node was added");
    assert_eq!(edits(&mut graph), vec![], "and nothing recorded");
    assert_eq!(
        OwnerError::NoSuchOwner(gone).to_string(),
        "the graph has no chart 7 to own a node"
    );
    assert_eq!(
        OwnerError::NoSuchNode(NodeId(3)).to_string(),
        "the graph has no node 3"
    );
}

#[test]
fn set_owner_moves_a_node_and_an_undo_moves_it_back() {
    let mut graph = owned_nodes();
    let panel = NodeId(2);
    edits(&mut graph);
    let revision = graph.revision();
    graph.set_owner(panel, Some(Owner::Window(LEFT))).unwrap();
    assert_eq!(
        edits(&mut graph),
        vec![],
        "the owner it has records nothing"
    );
    assert_eq!(graph.revision(), revision, "and changes no revision");

    graph.set_owner(panel, Some(Owner::Window(RIGHT))).unwrap();
    assert!(graph.revision() > revision, "a move changes the revision");
    assert_eq!(
        edits(&mut graph),
        vec![HostEdit::SetOwner {
            node: panel,
            owner: Some(Owner::Window(RIGHT)),
        }]
    );
    assert_eq!(graph.owned_by(Owner::Window(RIGHT)), vec![panel, NodeId(3)]);
    graph.set_owner(panel, None).unwrap();
    assert_eq!(graph.owner(panel), None, "and it can have none");
    undo(&mut graph);
    assert_eq!(graph.owner(panel), Some(Owner::Window(RIGHT)));
    undo(&mut graph);
    assert_eq!(graph.owner(panel), Some(Owner::Window(LEFT)));
    redo(&mut graph);
    assert_eq!(graph.owner(panel), Some(Owner::Window(RIGHT)));
}

#[test]
fn set_owner_needs_the_node_and_the_owner() {
    let mut graph = owned_nodes();
    edits(&mut graph);
    assert_eq!(
        graph.set_owner(NodeId(9), None),
        Err(OwnerError::NoSuchNode(NodeId(9)))
    );
    let gone = Owner::Window(WindowId(7));
    assert_eq!(
        graph.set_owner(NodeId(4), Some(gone)),
        Err(OwnerError::NoSuchOwner(gone))
    );
    assert_eq!(graph.owner(NodeId(4)), None, "nothing changed");
    assert_eq!(edits(&mut graph), vec![], "or was recorded");
}

#[test]
fn removing_an_owned_node_drops_its_owner_in_the_same_step() {
    let mut graph = owned_nodes();
    let node = NodeId(0);
    edits(&mut graph);
    assert!(graph.remove(node));
    assert_eq!(
        edits(&mut graph),
        vec![
            HostEdit::BeginGroup { label: None },
            HostEdit::SetOwner { node, owner: None },
            HostEdit::Remove { node },
            HostEdit::EndGroup,
        ]
    );
    assert_eq!(graph.owned_by(Owner::Chart(BTC)), vec![]);
    undo(&mut graph);
    assert_eq!(
        graph.owner(node),
        Some(Owner::Chart(BTC)),
        "one undo puts the node back with its owner"
    );
    assert!(graph.remove(NodeId(4)), "a node with no owner");
    assert_eq!(
        edits(&mut graph).get(1..),
        Some(&[HostEdit::Remove { node: NodeId(4) }][..]),
        "is removed without a group"
    );
}

#[test]
fn removing_a_chart_removes_the_nodes_it_owns() {
    let mut graph = owned_nodes();
    let second = add_walk(&mut graph, Owner::Chart(BTC));
    edits(&mut graph);
    let before = owners(&graph);
    assert!(graph.remove_chart(BTC).is_some());
    assert_eq!(
        owners(&graph),
        vec![
            (1, Some(Owner::Chart(ETH))),
            (2, Some(Owner::Window(LEFT))),
            (3, Some(Owner::Window(RIGHT))),
            (4, None),
        ],
        "the chart's nodes went, and no other"
    );
    let remove = |node| {
        [
            HostEdit::BeginGroup { label: None },
            HostEdit::SetOwner { node, owner: None },
            HostEdit::Remove { node },
            HostEdit::EndGroup,
        ]
    };
    let mut expected = vec![HostEdit::BeginGroup { label: None }];
    expected.extend(remove(NodeId(0)));
    expected.extend(remove(second));
    expected.extend([HostEdit::RemoveChart { id: BTC }, HostEdit::EndGroup]);
    assert_eq!(
        edits(&mut graph),
        expected,
        "each node's remove, then the chart's, in a group"
    );
    undo(&mut graph);
    assert_eq!(owners(&graph), before, "one undo puts them all back");
    assert!(graph.chart(BTC).is_some(), "the chart too");
    redo(&mut graph);
    assert!(graph.chart(BTC).is_none(), "and a redo removes them again");
    assert_eq!(graph.owned_by(Owner::Chart(BTC)), vec![]);
}

#[test]
fn removing_a_window_removes_its_charts_and_what_they_and_it_own() {
    let mut graph = owned_nodes();
    edits(&mut graph);
    let before = owners(&graph);
    assert!(graph.remove_window(RIGHT));
    assert_eq!(
        owners(&graph),
        vec![
            (0, Some(Owner::Chart(BTC))),
            (2, Some(Owner::Window(LEFT))),
            (4, None),
        ]
    );
    assert!(graph.chart(ETH).is_none(), "the chart in it went");
    let journaled = edits(&mut graph);
    let made: Vec<&HostEdit> = journaled
        .iter()
        .filter(|edit| !matches!(edit, HostEdit::BeginGroup { .. } | HostEdit::EndGroup))
        .collect();
    assert_eq!(
        made,
        vec![
            &HostEdit::SetOwner {
                node: NodeId(1),
                owner: None,
            },
            &HostEdit::Remove { node: NodeId(1) },
            &HostEdit::RemoveChart { id: ETH },
            &HostEdit::SetOwner {
                node: NodeId(3),
                owner: None,
            },
            &HostEdit::Remove { node: NodeId(3) },
            &HostEdit::RemoveWindow { id: RIGHT },
        ],
        "the chart's nodes and the chart, then the window's nodes and the window"
    );
    undo(&mut graph);
    assert_eq!(owners(&graph), before, "one undo puts everything back");
    assert_eq!(graph.windows().count(), 2);
}

#[test]
fn a_window_that_owns_only_nodes_is_removed_in_a_group() {
    let mut graph = two_charts();
    assert!(graph.add_window(WindowId(3)));
    let panel = add_walk(&mut graph, Owner::Window(WindowId(3)));
    edits(&mut graph);
    assert!(graph.remove_window(WindowId(3)));
    assert!(!graph.exists(panel), "its panel went");
    assert_eq!(
        edits(&mut graph).first(),
        Some(&HostEdit::BeginGroup { label: None }),
        "in a group"
    );
    undo(&mut graph);
    assert_eq!(graph.owner(panel), Some(Owner::Window(WindowId(3))));
}

#[test]
fn moving_a_chart_keeps_what_it_owns() {
    let mut graph = owned_nodes();
    graph.move_chart(BTC, RIGHT).unwrap();
    assert_eq!(graph.owner(NodeId(0)), Some(Owner::Chart(BTC)));
    assert!(graph.remove_window(RIGHT));
    assert!(
        !graph.exists(NodeId(0)),
        "it goes with its chart's new window"
    );
    assert!(graph.exists(NodeId(2)), "the old window's panel stays");
}

#[test]
fn a_replay_repeats_owner_edits() {
    let mut graph = owned_nodes();
    graph
        .set_owner(NodeId(2), Some(Owner::Window(RIGHT)))
        .unwrap();
    graph.remove_window(LEFT);
    graph.remove(NodeId(1));
    undo(&mut graph);
    graph.step(crate::column::Timestamp(10)).unwrap();
    let (replayed, results) = replay_all(&graph, RandomWalk::new(100.0));
    assert_eq!(results, vec![Ok(())], "the replay applies every edit");
    assert_eq!(owners(&replayed), owners(&graph), "the same owners");
    assert_eq!(
        replayed.save().history,
        graph.save().history,
        "and the same history"
    );
}

#[test]
fn a_replay_refuses_owner_edits_that_do_not_fit() {
    let add_left = HostEdit::AddWindow { id: LEFT };
    let add_btc = HostEdit::AddChart {
        id: BTC,
        chart: hourly("BTC", LEFT),
    };
    let add_walk = HostEdit::Add {
        node: NodeId(0),
        description: describe("walk"),
    };
    let own = |owner| HostEdit::SetOwner {
        node: NodeId(0),
        owner: Some(owner),
    };
    assert_refused(
        "an owner of a missing node",
        vec![add_left.clone(), own(Owner::Window(LEFT))],
    );
    assert_refused(
        "a missing owner",
        vec![add_walk.clone(), own(Owner::Window(LEFT))],
    );
    let owned = vec![add_left.clone(), add_btc, add_walk, own(Owner::Chart(BTC))];
    let then = |edit: HostEdit| {
        let mut edits = owned.clone();
        edits.push(edit);
        edits
    };
    assert_refused(
        "a remove of a node with an owner",
        then(HostEdit::Remove { node: NodeId(0) }),
    );
    assert_refused(
        "a remove of a chart that owns a node",
        then(HostEdit::RemoveChart { id: BTC }),
    );
    let mut panel = vec![
        add_left,
        HostEdit::Add {
            node: NodeId(0),
            description: describe("walk"),
        },
    ];
    panel.push(own(Owner::Window(LEFT)));
    panel.push(HostEdit::RemoveWindow { id: LEFT });
    assert_refused("a remove of a window that owns a node", panel);
}

#[test]
fn owner_edits_read_as_sentences() {
    let node = NodeId(3);
    let cases = [
        (
            HostEdit::SetOwner {
                node,
                owner: Some(Owner::Chart(BTC)),
            },
            "give node 3 to chart 0",
        ),
        (
            HostEdit::SetOwner {
                node,
                owner: Some(Owner::Window(LEFT)),
            },
            "give node 3 to window 4",
        ),
        (
            HostEdit::SetOwner { node, owner: None },
            "leave node 3 with no owner",
        ),
    ];
    for (edit, sentence) in cases {
        assert_eq!(edit.to_string(), sentence);
    }
}

#[test]
fn a_save_keeps_the_owners() {
    let graph = owned_nodes();
    let saved = graph.save();
    assert_eq!(
        saved.owners.clone().into_iter().collect::<Vec<_>>(),
        vec![
            (NodeId(0), Owner::Chart(BTC)),
            (NodeId(1), Owner::Chart(ETH)),
            (NodeId(2), Owner::Window(LEFT)),
            (NodeId(3), Owner::Window(RIGHT)),
        ]
    );
    let mut nodes = factory(RandomWalk::new(100.0));
    let mut loaded = Graph::load(&saved, &mut nodes).unwrap();
    assert!(loaded.history_dropped.is_none(), "the history fits");
    assert_eq!(owners(&loaded.graph), owners(&graph), "the same owners");
    assert_eq!(loaded.graph.save(), saved, "and the same save");
    assert!(loaded.graph.remove_chart(BTC).is_some());
    assert!(
        !loaded.graph.exists(NodeId(0)),
        "a loaded chart takes its nodes"
    );
}

#[test]
fn a_load_refuses_owners_that_do_not_fit() {
    let mut nodes = factory(RandomWalk::new(100.0));
    let mut saved = owned_nodes().save();
    saved.owners.insert(NodeId(9), Owner::Window(LEFT));
    let error = Graph::load(&saved, &mut nodes).unwrap_err();
    assert_eq!(error, LoadError::OwnerOfNoNode { node: NodeId(9) });
    assert_eq!(
        error.to_string(),
        "an owner is saved for node 9, which wasn't saved"
    );

    let mut saved = owned_nodes().save();
    let gone = Owner::Chart(ChartId(7));
    saved.owners.insert(NodeId(4), gone);
    let error = Graph::load(&saved, &mut nodes).unwrap_err();
    assert_eq!(
        error,
        LoadError::NoSuchOwner {
            node: NodeId(4),
            owner: gone,
        }
    );
    assert_eq!(
        error.to_string(),
        "node 4 is owned by chart 7, which wasn't saved"
    );
    let mut saved = owned_nodes().save();
    saved.owners.insert(NodeId(4), Owner::Window(WindowId(7)));
    assert!(
        matches!(
            Graph::load(&saved, &mut nodes),
            Err(LoadError::NoSuchOwner { .. })
        ),
        "a missing window too"
    );
}

#[test]
fn an_unbuilt_node_keeps_its_owner() {
    let mut saved = owned_nodes().save();
    saved.nodes.push(SavedNode {
        id: NodeId(5),
        description: describe("plugin"),
    });
    saved.owners.insert(NodeId(5), Owner::Window(LEFT));
    let mut nodes = factory(RandomWalk::new(100.0));
    let loaded = Graph::load(&saved, &mut nodes).unwrap();
    let [Unbuilt { owner, .. }] = loaded.unbuilt.as_slice() else {
        panic!("one node wasn't built");
    };
    assert_eq!(*owner, Some(Owner::Window(LEFT)), "it keeps its owner");
    assert_eq!(
        loaded.graph.owner(NodeId(5)),
        None,
        "the graph has no node 5"
    );
    let mut again = loaded.graph.save();
    again.keep_unbuilt(&loaded.unbuilt, &loaded.unconnected);
    assert_eq!(again.owners, saved.owners, "the next save keeps it");
}

/// [`owned_nodes`] saved with an unbuilt node 5 in `LEFT`, fed by node 0, then loaded and
/// passed to `edit`. Returns the next save with what the load couldn't build kept.
fn unbuilt_in_left(edit: impl FnOnce(&mut Graph)) -> SavedGraph {
    let mut saved = owned_nodes().save();
    saved.nodes.push(SavedNode {
        id: NodeId(5),
        description: describe("plugin"),
    });
    saved.owners.insert(NodeId(5), Owner::Window(LEFT));
    saved
        .connections
        .push(Connection::forward(NodeId(0).output(0), NodeId(5).input(0)));
    let mut nodes = factory(RandomWalk::new(100.0));
    let mut loaded = Graph::load(&saved, &mut nodes).unwrap();
    edit(&mut loaded.graph);
    let mut again = loaded.graph.save();
    again.keep_unbuilt(&loaded.unbuilt, &loaded.unconnected);
    again
}

#[test]
fn an_unbuilt_node_goes_with_its_removed_owner() {
    let again = unbuilt_in_left(|graph| {
        assert!(graph.remove_window(LEFT));
    });
    assert!(
        again.nodes.iter().all(|node| node.id != NodeId(5)),
        "the node went with its window"
    );
    assert_eq!(again.owners.get(&NodeId(5)), None, "and its owner");
    assert_eq!(again.connections, vec![], "and its connection");
    let mut nodes = factory(RandomWalk::new(100.0));
    assert!(Graph::load(&again, &mut nodes).is_ok(), "the save loads");

    let kept = unbuilt_in_left(|graph| {
        assert!(graph.remove_window(LEFT));
        undo(graph);
    });
    assert!(
        kept.nodes.iter().any(|node| node.id == NodeId(5)),
        "a window an undo put back keeps it"
    );
    assert_eq!(kept.owners.get(&NodeId(5)), Some(&Owner::Window(LEFT)));
    assert_eq!(
        kept.connections,
        vec![Connection::forward(NodeId(0).output(0), NodeId(5).input(0))],
        "with its connection"
    );
    let loaded = Graph::load(&kept, &mut nodes).unwrap();
    assert_eq!(loaded.unbuilt.len(), 1, "it loads as unbuilt again");
}

#[test]
fn a_saved_cascade_undoes_and_redoes_after_a_load() {
    let before = owned_nodes();
    let mut graph = owned_nodes();
    assert!(graph.remove_window(RIGHT));
    let after = owners(&graph);
    let mut nodes = factory(RandomWalk::new(100.0));
    let mut loaded = Graph::load(&graph.save(), &mut nodes).unwrap();
    assert!(
        loaded.history_dropped.is_none(),
        "the cascade's history fits"
    );
    assert!(loaded.graph.undo(&mut nodes).unwrap().is_step());
    assert_eq!(
        owners(&loaded.graph),
        owners(&before),
        "the undo puts it back"
    );
    assert_eq!(loaded.graph.windows().count(), 2, "the window too");
    assert!(loaded.graph.chart(ETH).is_some(), "and its chart");

    undo(&mut graph);
    let mut loaded = Graph::load(&graph.save(), &mut nodes).unwrap();
    assert!(
        loaded.history_dropped.is_none(),
        "the undone cascade's history fits"
    );
    assert!(loaded.graph.redo(&mut nodes).unwrap().is_step());
    assert_eq!(owners(&loaded.graph), after, "the redo removes it again");
    assert!(!loaded.graph.has_window(RIGHT));
}

#[test]
fn an_owner_of_a_removed_node_is_refused() {
    let mut graph = owned_nodes();
    assert!(graph.remove(NodeId(4)));
    assert_eq!(
        graph.set_owner(NodeId(4), Some(Owner::Window(LEFT))),
        Err(OwnerError::NoSuchNode(NodeId(4)))
    );
}

#[test]
fn a_described_owned_add_is_one_step() {
    let mut graph = two_charts();
    let mut nodes = factory(RandomWalk::new(100.0));
    edits(&mut graph);
    let node = graph
        .add_described_owned(describe("walk"), Owner::Window(LEFT), &mut nodes)
        .unwrap();
    assert_eq!(graph.owner(node), Some(Owner::Window(LEFT)));
    assert_eq!(
        edits(&mut graph),
        vec![
            HostEdit::BeginGroup { label: None },
            HostEdit::Add {
                node,
                description: describe("walk"),
            },
            HostEdit::SetOwner {
                node,
                owner: Some(Owner::Window(LEFT)),
            },
            HostEdit::EndGroup,
        ]
    );
    undo(&mut graph);
    assert!(!graph.exists(node), "one undo takes it back");

    let gone = Owner::Window(WindowId(7));
    assert_eq!(
        graph.add_described_owned(describe("walk"), gone, &mut nodes),
        Err(AddOwnedError::Owner(OwnerError::NoSuchOwner(gone)))
    );
    let error = graph
        .add_described_owned(describe("plugin"), Owner::Window(LEFT), &mut nodes)
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "can't build the node: there is no plugin node"
    );
    assert_eq!(
        AddOwnedError::Owner(OwnerError::NoSuchOwner(gone)).to_string(),
        "the graph has no window 7 to own a node"
    );
    assert_eq!(owners(&graph), vec![], "no node was added");
    assert_eq!(
        edits(&mut graph).get(1..),
        Some(&[][..]),
        "and nothing but the undo recorded"
    );
}

/// A saved graph with BTC as chart 0 in `LEFT`, a walk as node 0, and `undo` as its steps.
fn btc_and_walk(undo: Vec<Vec<SavedEdit>>) -> SavedGraph {
    SavedGraph {
        nodes: vec![SavedNode {
            id: NodeId(0),
            description: describe("walk"),
        }],
        windows: [LEFT].into(),
        charts: [(BTC, hourly("BTC", LEFT))].into(),
        history: SavedHistory {
            undo: undo
                .into_iter()
                .map(|edits| SavedStep { edits, label: None })
                .collect(),
            redo: Vec::new(),
        },
        ..SavedGraph::default()
    }
}

/// Whether a load of [`btc_and_walk`] with `edit` as its one step keeps the history.
fn keeps(edit: SavedEdit) -> bool {
    let mut nodes = factory(RandomWalk::new(100.0));
    let loaded = Graph::load(&btc_and_walk(vec![vec![edit]]), &mut nodes).unwrap();
    loaded.history_dropped.is_none()
}

#[test]
fn a_load_keeps_a_history_only_if_its_owner_edits_fit() {
    let set = |node, owner| SavedEdit::SetOwner { node, owner };
    assert!(keeps(set(NodeId(0), Some(Owner::Chart(BTC)))), "a chart");
    assert!(keeps(set(NodeId(0), Some(Owner::Window(LEFT)))), "a window");
    assert!(keeps(set(NodeId(0), None)), "none");
    assert!(
        !keeps(set(NodeId(1), None)),
        "a node the graph doesn't have is dropped"
    );
    assert!(
        !keeps(set(NodeId(0), Some(Owner::Chart(ETH)))),
        "a chart it doesn't have"
    );
    assert!(
        !keeps(set(NodeId(0), Some(Owner::Window(RIGHT)))),
        "a window it doesn't have"
    );
}
