//! Tests of the settings layers the graph keeps: their edits, the removes that take them,
//! undo and redo, replays and saves (ADR 0062, #296).

use super::chart_tests::{LEFT, RIGHT, assert_refused, edits, hourly, redo, undo};
use super::replay_tests::{RandomWalk, describe, factory, replay_all};
use super::{
    Graph, LoadError, NodeId, ReplayError, SavedEdit, SavedGraph, SavedHistory, SavedNode,
    SavedStep, Unbuilt,
};
use crate::chart::{ChartId, Owner, WindowId};
use crate::column::Timestamp;
use crate::journal::{HostEdit, JournalStep};
use crate::layer::{LayerError, LayerScope, SettingsLayer};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

const BTC: ChartId = ChartId(0);
const ETH: ChartId = ChartId(1);

/// A layer scoped to `scope`, holding `values`.
fn layer(scope: LayerScope, values: &[u8]) -> SettingsLayer {
    SettingsLayer {
        scope,
        version: 2,
        values: values.to_vec(),
    }
}

/// The key `name`.
fn key(name: &str) -> Vec<u8> {
    name.as_bytes().to_vec()
}

/// Each layer's key as text and its scope, in order of key.
fn layers(graph: &Graph) -> Vec<(String, LayerScope)> {
    graph
        .layers()
        .map(|(key, layer)| (String::from_utf8(key.to_vec()).unwrap(), layer.scope))
        .collect()
}

/// Windows `LEFT` and `RIGHT`, BTC as chart 0 in `LEFT` and ETH as chart 1 in `RIGHT`, node 0
/// owned by BTC, node 1 owned by `RIGHT` and node 2 with no owner. Each of the workspace, both
/// charts, both windows and the three nodes has a layer named after it.
fn layered() -> Graph {
    let mut graph = Graph::with_seed(5);
    assert!(graph.add_window(LEFT));
    assert!(graph.add_window(RIGHT));
    assert_eq!(graph.add_chart(hourly("BTC", LEFT)), Ok(BTC));
    assert_eq!(graph.add_chart(hourly("ETH", RIGHT)), Ok(ETH));
    for owner in [Owner::Chart(BTC), Owner::Window(RIGHT)] {
        graph
            .add_owned(Box::new(RandomWalk::new(100.0)), describe("walk"), owner)
            .unwrap();
    }
    graph
        .add_described(describe("walk"), &mut factory(RandomWalk::new(100.0)))
        .unwrap();
    for (name, scope) in scopes() {
        graph.set_layer(key(name), layer(scope, b"v")).unwrap();
    }
    graph
}

/// The layers of [`layered`], by name.
fn scopes() -> [(&'static str, LayerScope); 8] {
    [
        ("btc", LayerScope::Chart(BTC)),
        ("eth", LayerScope::Chart(ETH)),
        ("left", LayerScope::Window(LEFT)),
        ("node0", LayerScope::Node(NodeId(0))),
        ("node1", LayerScope::Node(NodeId(1))),
        ("node2", LayerScope::Node(NodeId(2))),
        ("right", LayerScope::Window(RIGHT)),
        ("workspace", LayerScope::Workspace),
    ]
}

/// The layers of [`layered`] whose names are in `names`.
fn only(names: &[&str]) -> Vec<(String, LayerScope)> {
    scopes()
        .into_iter()
        .filter(|(name, _)| names.contains(name))
        .map(|(name, scope)| (name.into(), scope))
        .collect()
}

#[test]
fn setting_a_layer_is_an_edit_an_undo_takes_back() {
    let mut graph = Graph::new();
    let first = layer(LayerScope::Workspace, b"a");
    let second = layer(LayerScope::Workspace, b"b");
    graph.set_layer(key("sma"), first.clone()).unwrap();
    assert_eq!(graph.layer(b"sma"), Some(&first));
    assert_eq!(
        edits(&mut graph),
        vec![HostEdit::SetLayer {
            key: key("sma"),
            layer: first.clone(),
        }]
    );
    let revision = graph.revision();
    graph.set_layer(key("sma"), first.clone()).unwrap();
    assert_eq!(
        edits(&mut graph),
        vec![],
        "the layer it has records nothing"
    );
    assert_eq!(graph.revision(), revision, "and changes no revision");

    graph.set_layer(key("sma"), second.clone()).unwrap();
    assert!(graph.revision() > revision);
    undo(&mut graph);
    assert_eq!(
        graph.layer(b"sma"),
        Some(&first),
        "an undo sets the old values"
    );
    undo(&mut graph);
    assert_eq!(graph.layer(b"sma"), None, "and takes back the add");
    redo(&mut graph);
    redo(&mut graph);
    assert_eq!(
        graph.layer(b"sma"),
        Some(&second),
        "the redos set them again"
    );

    edits(&mut graph);
    assert_eq!(graph.remove_layer(b"sma"), Some(second.clone()));
    assert_eq!(graph.remove_layer(b"sma"), None, "it's gone");
    assert_eq!(
        edits(&mut graph),
        vec![HostEdit::RemoveLayer { key: key("sma") }]
    );
    undo(&mut graph);
    assert_eq!(graph.layer(b"sma"), Some(&second), "an undo puts it back");
}

#[test]
fn a_layer_needs_its_scope() {
    let mut graph = layered();
    graph.remove(NodeId(2));
    edits(&mut graph);
    for scope in [
        LayerScope::Chart(ChartId(7)),
        LayerScope::Window(WindowId(7)),
        LayerScope::Node(NodeId(9)),
        LayerScope::Node(NodeId(2)),
    ] {
        assert_eq!(
            graph.set_layer(key("x"), layer(scope, b"")),
            Err(LayerError::NoSuchScope(scope)),
            "{scope}"
        );
    }
    assert_eq!(graph.layer(b"x"), None, "nothing was set");
    assert_eq!(edits(&mut graph), vec![], "or recorded");
    assert_eq!(
        LayerError::NoSuchScope(LayerScope::Chart(ChartId(7))).to_string(),
        "the graph has no chart 7 for a layer"
    );
    assert_eq!(LayerScope::Workspace.to_string(), "the workspace");
    assert_eq!(LayerScope::Node(NodeId(3)).to_string(), "node 3");
    assert_eq!(LayerScope::Window(LEFT).to_string(), "window 4");
}

#[test]
fn layers_scoped_lists_the_keys_of_one_scope() {
    let graph = layered();
    assert_eq!(
        graph.layers_scoped(LayerScope::Chart(BTC)),
        vec![key("btc")]
    );
    assert_eq!(
        graph.layers_scoped(LayerScope::Chart(ChartId(7))),
        Vec::<Vec<u8>>::new()
    );
}

#[test]
fn removing_a_node_takes_its_layers_in_the_same_step() {
    let mut graph = layered();
    edits(&mut graph);
    let before = layers(&graph);
    assert!(graph.remove(NodeId(2)));
    assert_eq!(
        edits(&mut graph),
        vec![
            HostEdit::BeginGroup { label: None },
            HostEdit::RemoveLayer { key: key("node2") },
            HostEdit::Remove { node: NodeId(2) },
            HostEdit::EndGroup,
        ],
        "a node with no owner loses only its layers"
    );
    assert!(graph.remove(NodeId(0)));
    assert_eq!(
        edits(&mut graph),
        vec![
            HostEdit::BeginGroup { label: None },
            HostEdit::RemoveLayer { key: key("node0") },
            HostEdit::SetOwner {
                node: NodeId(0),
                owner: None,
            },
            HostEdit::Remove { node: NodeId(0) },
            HostEdit::EndGroup,
        ],
        "an owned one its layers, then its owner"
    );
    undo(&mut graph);
    undo(&mut graph);
    assert_eq!(
        layers(&graph),
        before,
        "each undo puts a node's layers back"
    );
    assert_eq!(graph.owner(NodeId(0)), Some(Owner::Chart(BTC)));
}

#[test]
fn removing_a_chart_takes_its_layers_and_its_nodes() {
    let mut graph = layered();
    edits(&mut graph);
    let before = layers(&graph);
    assert!(graph.remove_chart(BTC).is_some());
    assert_eq!(
        layers(&graph),
        only(&["eth", "left", "node1", "node2", "right", "workspace"])
    );
    let made: Vec<HostEdit> = edits(&mut graph)
        .into_iter()
        .filter(|edit| !matches!(edit, HostEdit::BeginGroup { .. } | HostEdit::EndGroup))
        .collect();
    assert_eq!(
        made,
        vec![
            HostEdit::RemoveLayer { key: key("node0") },
            HostEdit::SetOwner {
                node: NodeId(0),
                owner: None,
            },
            HostEdit::Remove { node: NodeId(0) },
            HostEdit::RemoveLayer { key: key("btc") },
            HostEdit::RemoveChart { id: BTC },
        ],
        "the nodes with their layers, then the chart's layers, then the chart"
    );
    undo(&mut graph);
    assert_eq!(layers(&graph), before, "one undo puts them all back");
    redo(&mut graph);
    assert_eq!(graph.layer(b"btc"), None, "and a redo takes them again");
}

#[test]
fn a_chart_with_only_layers_is_removed_in_a_group() {
    let mut graph = layered();
    graph.remove(NodeId(0));
    edits(&mut graph);
    assert!(graph.remove_chart(BTC).is_some());
    assert_eq!(
        edits(&mut graph),
        vec![
            HostEdit::BeginGroup { label: None },
            HostEdit::RemoveLayer { key: key("btc") },
            HostEdit::RemoveChart { id: BTC },
            HostEdit::EndGroup,
        ]
    );
}

#[test]
fn removing_a_window_takes_every_layer_in_it() {
    let mut graph = layered();
    edits(&mut graph);
    let before = layers(&graph);
    assert!(graph.remove_window(RIGHT));
    assert_eq!(
        layers(&graph),
        only(&["btc", "left", "node0", "node2", "workspace"]),
        "the window's, its chart's and its nodes' layers went"
    );
    let made: Vec<HostEdit> = edits(&mut graph)
        .into_iter()
        .filter(|edit| !matches!(edit, HostEdit::BeginGroup { .. } | HostEdit::EndGroup))
        .collect();
    assert_eq!(
        made,
        vec![
            HostEdit::RemoveLayer { key: key("eth") },
            HostEdit::RemoveChart { id: ETH },
            HostEdit::RemoveLayer { key: key("node1") },
            HostEdit::SetOwner {
                node: NodeId(1),
                owner: None,
            },
            HostEdit::Remove { node: NodeId(1) },
            HostEdit::RemoveLayer { key: key("right") },
            HostEdit::RemoveWindow { id: RIGHT },
        ]
    );
    undo(&mut graph);
    assert_eq!(layers(&graph), before, "one undo puts every layer back");

    let mut graph = Graph::new();
    assert!(graph.add_window(LEFT));
    graph
        .set_layer(key("left"), layer(LayerScope::Window(LEFT), b""))
        .unwrap();
    edits(&mut graph);
    assert!(graph.remove_window(LEFT));
    assert_eq!(
        edits(&mut graph),
        vec![
            HostEdit::BeginGroup { label: None },
            HostEdit::RemoveLayer { key: key("left") },
            HostEdit::RemoveWindow { id: LEFT },
            HostEdit::EndGroup,
        ],
        "a window with only a layer is removed in a group"
    );
}

#[test]
fn a_replay_repeats_layer_edits() {
    let mut graph = layered();
    graph
        .set_layer(key("workspace"), layer(LayerScope::Workspace, b"w"))
        .unwrap();
    graph.remove_layer(b"node2");
    graph.remove_window(RIGHT);
    graph.remove_chart(BTC);
    undo(&mut graph);
    graph.step(Timestamp(10)).unwrap();
    let (replayed, results) = replay_all(&graph, RandomWalk::new(100.0));
    assert_eq!(results, vec![Ok(())], "the replay applies every edit");
    assert_eq!(
        replayed.layers().collect::<Vec<_>>(),
        graph.layers().collect::<Vec<_>>(),
        "the same layers"
    );
    assert_eq!(
        replayed.save().history,
        graph.save().history,
        "and the same history"
    );
}

#[test]
fn a_replay_refuses_layer_edits_that_do_not_fit() {
    let add_left = HostEdit::AddWindow { id: LEFT };
    let set = |scope| HostEdit::SetLayer {
        key: key("x"),
        layer: layer(scope, b""),
    };
    assert_refused(
        "a layer of a missing window",
        vec![set(LayerScope::Window(LEFT))],
    );
    assert_refused(
        "a remove of a missing layer",
        vec![HostEdit::RemoveLayer { key: key("x") }],
    );
    assert_refused(
        "a remove of a window with a layer",
        vec![
            add_left.clone(),
            set(LayerScope::Window(LEFT)),
            HostEdit::RemoveWindow { id: LEFT },
        ],
    );
    assert_refused(
        "a remove of a chart with a layer",
        vec![
            add_left,
            HostEdit::AddChart {
                id: BTC,
                chart: hourly("BTC", LEFT),
            },
            set(LayerScope::Chart(BTC)),
            HostEdit::RemoveChart { id: BTC },
        ],
    );
    assert_refused(
        "a remove of a node with a layer",
        vec![
            HostEdit::Add {
                node: NodeId(0),
                description: describe("walk"),
            },
            set(LayerScope::Node(NodeId(0))),
            HostEdit::Remove { node: NodeId(0) },
        ],
    );
}

#[test]
fn layer_edits_read_as_sentences() {
    assert_eq!(
        HostEdit::SetLayer {
            key: vec![0x0a, 0xff],
            layer: layer(LayerScope::Chart(BTC), b""),
        }
        .to_string(),
        "set the settings layer 0aff on chart 0, for settings version 2"
    );
    assert_eq!(
        HostEdit::RemoveLayer { key: key("ab") }.to_string(),
        "remove the settings layer 6162"
    );
}

#[test]
fn a_save_keeps_the_layers() {
    let graph = layered();
    let saved = graph.save();
    assert_eq!(saved.layers.len(), 8);
    assert_eq!(saved.layers.get(b"btc".as_slice()), graph.layer(b"btc"));
    let mut nodes = factory(RandomWalk::new(100.0));
    let mut loaded = Graph::load(&saved, &mut nodes).unwrap();
    assert!(loaded.history_dropped.is_none(), "the history fits");
    assert_eq!(layers(&loaded.graph), layers(&graph), "the same layers");
    assert_eq!(loaded.graph.save(), saved, "and the same save");
    assert!(loaded.graph.remove_window(RIGHT));
    assert_eq!(
        loaded.graph.layer(b"right"),
        None,
        "a loaded window takes its layers"
    );
}

#[test]
fn a_load_refuses_a_layer_whose_scope_is_missing() {
    let mut nodes = factory(RandomWalk::new(100.0));
    for scope in [
        LayerScope::Chart(ChartId(7)),
        LayerScope::Window(WindowId(7)),
        LayerScope::Node(NodeId(9)),
    ] {
        let mut saved = layered().save();
        saved.layers.insert(key("x"), layer(scope, b""));
        assert_eq!(
            Graph::load(&saved, &mut nodes).unwrap_err(),
            LoadError::NoSuchScope { scope },
            "{scope}"
        );
    }
    assert_eq!(
        LoadError::NoSuchScope {
            scope: LayerScope::Window(WindowId(7)),
        }
        .to_string(),
        "a settings layer is scoped to window 7, which wasn't saved"
    );
}

/// [`layered`] saved with an unbuilt node 5 owned by `LEFT` with a layer, then loaded and
/// passed to `edit`. Returns the next save with what the load couldn't build kept.
fn unbuilt_in_left(edit: impl FnOnce(&mut Graph)) -> (SavedGraph, Vec<Unbuilt>) {
    let mut saved = layered().save();
    saved.nodes.push(SavedNode {
        id: NodeId(5),
        description: describe("plugin"),
    });
    saved.owners.insert(NodeId(5), Owner::Window(LEFT));
    saved
        .layers
        .insert(key("node5"), layer(LayerScope::Node(NodeId(5)), b"p"));
    let mut nodes = factory(RandomWalk::new(100.0));
    let mut loaded = Graph::load(&saved, &mut nodes).unwrap();
    assert_eq!(
        loaded.graph.layer(b"node5"),
        None,
        "the graph has no node 5"
    );
    edit(&mut loaded.graph);
    let mut again = loaded.graph.save();
    again.keep_unbuilt(&loaded.unbuilt, &loaded.unconnected);
    (again, loaded.unbuilt)
}

#[test]
fn an_unbuilt_node_keeps_its_layers() {
    let (kept, unbuilt) = unbuilt_in_left(|_| {});
    let [Unbuilt { layers, .. }] = unbuilt.as_slice() else {
        panic!("one node wasn't built");
    };
    assert_eq!(
        layers.keys().cloned().collect::<Vec<_>>(),
        vec![key("node5")],
        "the unbuilt node keeps its layer"
    );
    assert!(
        kept.layers.contains_key(b"node5".as_slice()),
        "and the save"
    );
    let mut nodes = factory(RandomWalk::new(100.0));
    assert!(Graph::load(&kept, &mut nodes).is_ok(), "which loads");

    let (gone, _) = unbuilt_in_left(|graph| {
        assert!(graph.remove_window(LEFT));
    });
    assert!(
        !gone.layers.contains_key(b"node5".as_slice()),
        "a node that went with its window takes its layer"
    );
    assert!(Graph::load(&gone, &mut nodes).is_ok(), "and the save loads");

    let live = layer(LayerScope::Workspace, b"live");
    let (newer, _) = unbuilt_in_left(|graph| {
        graph.set_layer(key("node5"), live.clone()).unwrap();
    });
    assert_eq!(
        newer.layers.get(b"node5".as_slice()),
        Some(&live),
        "a layer set since the load under the same key wins"
    );
}

#[test]
fn a_layer_needs_a_key() {
    let mut graph = Graph::new();
    assert_eq!(
        graph.set_layer(Vec::new(), layer(LayerScope::Workspace, b"")),
        Err(LayerError::EmptyKey)
    );
    assert_eq!(graph.layers().count(), 0, "nothing was set");
    assert_eq!(
        LayerError::EmptyKey.to_string(),
        "a settings layer needs a key"
    );
    assert_refused(
        "a layer under an empty key",
        vec![HostEdit::SetLayer {
            key: Vec::new(),
            layer: layer(LayerScope::Workspace, b""),
        }],
    );

    let mut saved = layered().save();
    saved
        .layers
        .insert(Vec::new(), layer(LayerScope::Workspace, b""));
    let mut nodes = factory(RandomWalk::new(100.0));
    let error = Graph::load(&saved, &mut nodes).unwrap_err();
    assert_eq!(error, LoadError::EmptyLayerKey);
    assert_eq!(
        error.to_string(),
        "a settings layer is saved under an empty key"
    );
    assert!(
        !keeps(vec![SavedEdit::SetLayer {
            key: Vec::new(),
            layer: layer(LayerScope::Workspace, b""),
        }]),
        "a history that sets one is dropped"
    );
}

#[test]
fn a_scope_with_two_layers_removes_them_in_key_order() {
    let mut graph = layered();
    graph
        .set_layer(key("btc2"), layer(LayerScope::Chart(BTC), b"2"))
        .unwrap();
    graph.remove(NodeId(0));
    edits(&mut graph);
    assert!(graph.remove_chart(BTC).is_some());
    assert_eq!(
        edits(&mut graph),
        vec![
            HostEdit::BeginGroup { label: None },
            HostEdit::RemoveLayer { key: key("btc") },
            HostEdit::RemoveLayer { key: key("btc2") },
            HostEdit::RemoveChart { id: BTC },
            HostEdit::EndGroup,
        ],
        "in order of key"
    );
    undo(&mut graph);
    let journaled = edits(&mut graph);
    let [HostEdit::Undo { edits: undone }] = journaled.as_slice() else {
        panic!("one undo");
    };
    let keys: Vec<HostEdit> = undone
        .iter()
        .filter(|edit| matches!(edit, HostEdit::SetLayer { .. }))
        .cloned()
        .collect();
    assert_eq!(
        keys,
        vec![
            HostEdit::SetLayer {
                key: key("btc2"),
                layer: layer(LayerScope::Chart(BTC), b"2"),
            },
            HostEdit::SetLayer {
                key: key("btc"),
                layer: layer(LayerScope::Chart(BTC), b"v"),
            },
        ],
        "an undo puts them back in reverse"
    );
    assert_eq!(
        undone.first(),
        Some(&HostEdit::AddChart {
            id: BTC,
            chart: hourly("BTC", LEFT),
        }),
        "after the chart"
    );
}

#[test]
fn an_undo_whose_layer_has_no_scope_diverges() {
    let put_back = HostEdit::SetLayer {
        key: key("left"),
        layer: layer(LayerScope::Window(LEFT), b""),
    };
    let step = JournalStep {
        edits: vec![HostEdit::Undo {
            edits: vec![put_back.clone()],
        }],
        now: Timestamp(10),
        entries: Vec::new(),
    };
    let mut graph = Graph::new();
    let result = graph.replay(&step, &mut factory(RandomWalk::new(100.0)));
    assert_eq!(
        result,
        Err(ReplayError::Diverged { edit: put_back }),
        "the window the layer needs isn't there"
    );
    assert_eq!(graph.layers().count(), 0, "and nothing was set");
}

/// A saved graph with window `LEFT`, a walk as node 0, and `undo` as its one step.
fn left_and_walk(undo: Vec<SavedEdit>) -> SavedGraph {
    SavedGraph {
        nodes: vec![SavedNode {
            id: NodeId(0),
            description: describe("walk"),
        }],
        windows: [LEFT].into(),
        layers: [(key("left"), layer(LayerScope::Window(LEFT), b""))].into(),
        history: SavedHistory {
            undo: vec![SavedStep {
                edits: undo,
                label: None,
            }],
            redo: Vec::new(),
        },
        ..SavedGraph::default()
    }
}

/// Whether a load of [`left_and_walk`] with `undo` keeps the history.
fn keeps(undo: Vec<SavedEdit>) -> bool {
    let mut nodes = factory(RandomWalk::new(100.0));
    let loaded = Graph::load(&left_and_walk(undo), &mut nodes).unwrap();
    loaded.history_dropped.is_none()
}

#[test]
fn a_load_keeps_a_history_only_if_its_layer_edits_fit() {
    let set = |scope| SavedEdit::SetLayer {
        key: key("x"),
        layer: layer(scope, b""),
    };
    let remove = |name: &str| SavedEdit::RemoveLayer { key: key(name) };
    assert!(keeps(vec![set(LayerScope::Workspace)]), "the workspace");
    assert!(
        keeps(vec![set(LayerScope::Window(LEFT))]),
        "a window it has"
    );
    assert!(
        keeps(vec![set(LayerScope::Node(NodeId(0)))]),
        "a node it has"
    );
    assert!(keeps(vec![remove("left")]), "a remove of a layer it has");
    assert!(
        keeps(vec![set(LayerScope::Workspace), remove("x")]),
        "a remove of a layer the edit before set"
    );
    assert!(
        !keeps(vec![set(LayerScope::Window(RIGHT))]),
        "a window it doesn't have"
    );
    assert!(
        !keeps(vec![set(LayerScope::Chart(BTC))]),
        "a chart it doesn't have"
    );
    assert!(
        !keeps(vec![set(LayerScope::Node(NodeId(1)))]),
        "a node it doesn't have"
    );
    assert!(
        !keeps(vec![remove("x")]),
        "a remove of a layer it doesn't have"
    );
    assert!(
        !keeps(vec![
            set(LayerScope::Workspace),
            remove("left"),
            remove("left")
        ]),
        "a remove of a layer the edit before removed"
    );
}

#[test]
fn a_saved_cascade_undoes_and_redoes_after_a_load() {
    let before = layered();
    let mut graph = layered();
    assert!(graph.remove_window(RIGHT));
    let after = layers(&graph);
    let mut nodes = factory(RandomWalk::new(100.0));
    let mut loaded = Graph::load(&graph.save(), &mut nodes).unwrap();
    assert!(
        loaded.history_dropped.is_none(),
        "the cascade's history fits"
    );
    assert!(loaded.graph.undo(&mut nodes).unwrap().is_step());
    assert_eq!(
        layers(&loaded.graph),
        layers(&before),
        "the undo puts it back"
    );

    undo(&mut graph);
    let mut loaded = Graph::load(&graph.save(), &mut nodes).unwrap();
    assert!(
        loaded.history_dropped.is_none(),
        "the undone cascade's history fits"
    );
    assert!(loaded.graph.redo(&mut nodes).unwrap().is_step());
    assert_eq!(layers(&loaded.graph), after, "the redo takes it again");
}
