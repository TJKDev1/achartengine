//! Tests of [`Graph::in_repair`], [`Graph::undo_keeping_unbuilt`] and
//! [`Graph::redo_keeping_unbuilt`].

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::{
    ConnectError, Connection, Graph, Node, NodeDescription, NodeError, NodeFactory, NodeId,
    RepairError, SavedEdit, SavedGraph, SavedNode, Unbuilt, Unconnected, UndoError, Walked,
};
use crate::change::Change;
use crate::chart::{ChartState, Owner, WindowId};
use crate::column::{Column, ColumnType, ColumnValues, Timestamp};
use crate::dataset::Dataset;
use crate::graph::{Context, Input};
use crate::journal::{HostEdit, JournalStep};
use crate::layer::{LayerScope, SettingsLayer};
use crate::schema::{ColumnSpec, Schema};

/// A minimal compute node with one input and one output of `value` (`f64`), optionally carrying
/// an extra derived column `extra` when its input has one.
#[derive(Debug)]
struct Pass {
    extra_port: bool,
    derive_extra: bool,
}

impl Node for Pass {
    fn inputs(&self) -> Vec<Schema> {
        let mut inputs = vec![value_schema(false)];
        if self.extra_port {
            inputs.push(value_schema(false));
        }
        inputs
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![value_schema(false)]
    }

    fn outputs_for(&self, inputs: &[Schema]) -> Vec<Schema> {
        let has_extra = self.derive_extra
            && inputs
                .first()
                .is_some_and(|schema| schema.columns.iter().any(|col| col.name == "extra"));
        vec![value_schema(has_extra)]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![Vec::new()])
    }
}

/// A source producing `t`, `value`, and optionally `extra`.
#[derive(Debug)]
struct Source {
    with_extra: bool,
}

impl Node for Source {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![value_schema(self.with_extra)]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let mut columns = vec![
            Column::new("t", ColumnValues::Timestamp(vec![context.now()])),
            Column::new("value", ColumnValues::F64(vec![1.0])),
        ];
        if self.with_extra {
            columns.push(Column::new("extra", ColumnValues::F64(vec![2.0])));
        }
        let dataset = Dataset::new(columns, Some("t")).map_err(|error| NodeError {
            message: alloc::format!("{error}"),
        })?;
        Ok(vec![vec![Change::Reset(dataset)]])
    }
}

/// A consumer that requires the `extra` column on its input.
#[derive(Debug)]
struct NeedsExtra;

impl Node for NeedsExtra {
    fn inputs(&self) -> Vec<Schema> {
        vec![value_schema(true)]
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(Vec::new())
    }
}

/// A consumer of `value` that may go without it, with no outputs.
#[derive(Debug)]
struct Sink;

impl Node for Sink {
    fn inputs(&self) -> Vec<Schema> {
        vec![value_schema(false)]
    }

    fn input_is_optional(&self, _: usize) -> bool {
        true
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(Vec::new())
    }
}

/// A transform that requires `extra` on its input and forwards `extra` via `outputs_for`.
#[derive(Debug)]
struct NeedsExtraPass;

impl Node for NeedsExtraPass {
    fn inputs(&self) -> Vec<Schema> {
        vec![value_schema(true)]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![value_schema(false)]
    }

    fn outputs_for(&self, inputs: &[Schema]) -> Vec<Schema> {
        let has_extra = inputs
            .first()
            .is_some_and(|schema| schema.columns.iter().any(|col| col.name == "extra"));
        vec![value_schema(has_extra)]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![Vec::new()])
    }
}

fn value_schema(with_extra: bool) -> Schema {
    let mut columns = vec![
        ColumnSpec::new("t", ColumnType::Timestamp),
        ColumnSpec::new("value", ColumnType::F64),
    ];
    if with_extra {
        columns.push(ColumnSpec::new("extra", ColumnType::F64));
    }
    Schema {
        columns,
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

/// Configurable factory that knows which kinds are loaded and can simulate init errors or port
/// changes.
pub(super) struct TestFactory {
    loaded: Vec<String>,
    fail_loaded: Vec<String>,
    extra_port: Vec<String>,
    derive_extra: bool,
}

impl TestFactory {
    pub(super) fn with(loaded: &[&str]) -> Self {
        Self {
            loaded: loaded.iter().map(|id| String::from(*id)).collect(),
            fail_loaded: Vec::new(),
            extra_port: Vec::new(),
            derive_extra: true,
        }
    }

    fn is_loaded(&self, kind: &str) -> bool {
        self.loaded.iter().any(|id| id == kind)
    }
}

impl NodeFactory for TestFactory {
    fn build(
        &mut self,
        _node: NodeId,
        description: &NodeDescription,
    ) -> Result<Box<dyn Node>, NodeError> {
        let kind = description.kind.as_str();
        if !self.is_loaded(kind) {
            return Err(NodeError {
                message: alloc::format!("no plugin `{kind}` is loaded"),
            });
        }
        if self.fail_loaded.iter().any(|id| id == kind) {
            return Err(NodeError {
                message: alloc::format!("`{kind}` failed to start"),
            });
        }
        let extra_port = self.extra_port.iter().any(|id| id == kind);
        let node: Box<dyn Node> = match kind {
            "walk" => Box::new(Source { with_extra: false }),
            "extra_source" => Box::new(Source { with_extra: true }),
            "needs_extra" => Box::new(NeedsExtra),
            "sink" => Box::new(Sink),
            "needs_extra_pass" => Box::new(NeedsExtraPass),
            "pass" | "plugin_a" | "plugin_b" => Box::new(Pass {
                extra_port,
                derive_extra: self.derive_extra,
            }),
            other => {
                return Err(NodeError {
                    message: alloc::format!("unknown kind `{other}`"),
                });
            }
        };
        Ok(node)
    }

    fn settings_version(&self, kind: &str) -> Option<u32> {
        self.is_loaded(kind).then_some(1)
    }
}

fn desc(kind: &str, settings: Vec<u8>) -> NodeDescription {
    NodeDescription {
        kind: String::from(kind),
        settings,
        settings_version: 1,
    }
}

#[test]
fn in_repair_tracks_open_repair() {
    let mut graph = Graph::new();
    assert!(!graph.in_repair(), "no repair initially");
    graph.begin_repair().unwrap();
    assert!(graph.in_repair(), "in repair after begin_repair");
    let mut factory = TestFactory::with(&["walk"]);
    let mut unbuilt = Vec::new();
    let mut unconnected = Vec::new();
    assert_eq!(
        graph
            .undo_keeping_unbuilt(&mut factory, &mut unbuilt, &mut unconnected)
            .unwrap(),
        Walked::Nothing,
        "undo walks nothing while in repair"
    );
    assert_eq!(
        graph
            .redo_keeping_unbuilt(&mut factory, &mut unbuilt, &mut unconnected)
            .unwrap(),
        Walked::Nothing,
        "redo walks nothing while in repair"
    );
    let _repaired = graph.end_repair();
    assert!(!graph.in_repair(), "repair ended");
}

/// A chart with a wired `walk -> first -> second -> tail` chain and a layer on `first`.
struct Chain {
    graph: Graph,
    chart: crate::chart::ChartId,
    walk: NodeId,
    first: NodeId,
    second: NodeId,
    layer: SettingsLayer,
    saved_before: SavedGraph,
}

fn build_chain() -> Chain {
    let mut graph = Graph::with_seed(7);
    let mut loaded = TestFactory::with(&["walk", "plugin_a", "pass"]);
    assert!(graph.add_window(WindowId(1)));
    let chart = graph
        .add_chart(ChartState {
            symbol: String::from("BTC"),
            timeframe: String::from("1m"),
            window: WindowId(1),
        })
        .unwrap();
    let walk = graph
        .add_described(desc("walk", vec![]), &mut loaded)
        .unwrap();
    let first = graph
        .add_described_owned(desc("plugin_a", vec![1]), Owner::Chart(chart), &mut loaded)
        .unwrap();
    let second = graph
        .add_described_owned(desc("plugin_a", vec![2]), Owner::Chart(chart), &mut loaded)
        .unwrap();
    let tail = graph
        .add_described(desc("pass", vec![]), &mut loaded)
        .unwrap();
    graph.connect(walk.output(0), first.input(0)).unwrap();
    graph.connect(first.output(0), second.input(0)).unwrap();
    graph.connect(second.output(0), tail.input(0)).unwrap();
    let layer = SettingsLayer {
        scope: LayerScope::Node(first),
        version: 1,
        values: vec![9, 9],
    };
    graph.set_layer(b"node-1".to_vec(), layer.clone()).unwrap();
    let saved_before = graph.save();
    Chain {
        graph,
        chart,
        walk,
        first,
        second,
        layer,
        saved_before,
    }
}

#[test]
fn undo_and_redo_keep_removed_unloaded_nodes_owners_layers_and_wires() {
    let Chain {
        mut graph,
        chart,
        first,
        second,
        layer,
        saved_before,
        ..
    } = build_chain();
    graph.begin_group_with_label("Unload plugin_a");
    assert!(graph.remove(first));
    assert!(graph.remove(second));
    graph.end_group();

    let mut unloaded = TestFactory::with(&["walk", "pass"]);
    let mut unbuilt = Vec::new();
    let mut unconnected = Vec::new();
    let rev_before = graph.revision();
    let walked = graph
        .undo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut unconnected)
        .unwrap();
    assert_eq!(walked.label(), Some("Unload plugin_a"), "group label kept");
    assert_ne!(graph.revision(), rev_before, "revision bumped");
    assert!(graph.description(first).is_none(), "not live in graph");
    assert!(graph.owned_by(Owner::Chart(chart)).is_empty(), "not owned");
    assert!(graph.layer(b"node-1").is_none(), "layer not live");
    assert_eq!(
        unbuilt.iter().map(|u| u.node.id).collect::<Vec<_>>(),
        vec![first, second]
    );
    assert_eq!(unbuilt[0].owner, Some(Owner::Chart(chart)));
    assert_eq!(unbuilt[0].layers.get(b"node-1".as_slice()), Some(&layer));
    assert_eq!(unconnected.len(), 3, "all three wires kept");

    let mut saved = graph.save();
    saved.keep_unbuilt(&unbuilt, &unconnected);
    assert_eq!(saved.nodes, saved_before.nodes, "nodes match");
    assert_eq!(saved.connections, saved_before.connections, "wires match");
    assert_eq!(saved.owners, saved_before.owners, "owners match");
    assert_eq!(saved.layers, saved_before.layers, "layers match");

    let redone = graph
        .redo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut unconnected)
        .unwrap();
    assert_eq!(redone.label(), Some("Unload plugin_a"));
    assert!(unbuilt.is_empty() && unconnected.is_empty());
}

#[test]
fn undo_rebuilds_live_once_plugin_is_loaded_again() {
    let Chain {
        mut graph,
        chart,
        walk,
        first,
        second,
        layer,
        ..
    } = build_chain();
    graph.begin_group_with_label("Unload plugin_a");
    assert!(graph.remove(first));
    assert!(graph.remove(second));
    graph.end_group();

    let mut unloaded = TestFactory::with(&["walk", "pass"]);
    let mut unbuilt = Vec::new();
    let mut unconnected = Vec::new();
    assert_eq!(
        graph
            .undo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut unconnected)
            .unwrap()
            .label(),
        Some("Unload plugin_a")
    );
    assert_eq!(
        graph
            .redo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut unconnected)
            .unwrap()
            .label(),
        Some("Unload plugin_a")
    );

    let mut loaded = TestFactory::with(&["walk", "plugin_a", "pass"]);
    let walked = graph
        .undo_keeping_unbuilt(&mut loaded, &mut unbuilt, &mut unconnected)
        .unwrap();
    assert_eq!(walked.label(), Some("Unload plugin_a"));
    assert!(unbuilt.is_empty() && unconnected.is_empty());
    assert_eq!(graph.description(first), Some(&desc("plugin_a", vec![1])));
    assert_eq!(graph.description(second), Some(&desc("plugin_a", vec![2])));
    assert_eq!(graph.owner(first), Some(Owner::Chart(chart)));
    assert_eq!(graph.layer(b"node-1"), Some(&layer));
    assert_eq!(
        graph.connections(first),
        vec![
            Connection::forward(walk.output(0), first.input(0)),
            Connection::forward(first.output(0), second.input(0)),
        ]
    );
}

#[test]
fn loaded_kind_build_failure_and_other_ports_still_fail_atomically() {
    let mut graph = Graph::new();
    let mut loaded = TestFactory::with(&["plugin_a"]);
    let node = graph
        .add_described(desc("plugin_a", vec![1]), &mut loaded)
        .unwrap();
    assert!(graph.remove(node));

    let mut failing = TestFactory::with(&["plugin_a"]);
    failing.fail_loaded.push(String::from("plugin_a"));
    let mut unbuilt = Vec::new();
    let mut unconnected = Vec::new();
    let error = graph
        .undo_keeping_unbuilt(&mut failing, &mut unbuilt, &mut unconnected)
        .unwrap_err();
    assert!(
        matches!(error, UndoError::Build { .. }),
        "loaded plugin build failure stays UndoError::Build: {error}"
    );
    assert!(unbuilt.is_empty(), "nothing left unbuilt");
    assert!(graph.can_undo(), "step stays on undo stack");

    let mut wrong_ports = TestFactory::with(&["plugin_a"]);
    wrong_ports.extra_port.push(String::from("plugin_a"));
    let error = graph
        .undo_keeping_unbuilt(&mut wrong_ports, &mut unbuilt, &mut unconnected)
        .unwrap_err();
    assert!(
        matches!(error, UndoError::OtherPorts { .. }),
        "port mismatch stays OtherPorts: {error}"
    );
    assert!(unbuilt.is_empty());
}

/// Builds a graph whose `plugin_a` node goes through add, connect, owner, two layer writes,
/// replace, restart and remove, returning the graph and its two layer values.
fn edited_then_removed() -> (Graph, SettingsLayer, SettingsLayer) {
    let mut graph = Graph::new();
    let mut loaded = TestFactory::with(&["walk", "plugin_a"]);
    assert!(graph.add_window(WindowId(1)));
    let walk = graph
        .add_described(desc("walk", vec![]), &mut loaded)
        .unwrap();
    let node = graph
        .add_described(desc("plugin_a", vec![1]), &mut loaded)
        .unwrap();
    graph.connect(walk.output(0), node.input(0)).unwrap();
    graph
        .set_owner(node, Some(Owner::Window(WindowId(1))))
        .unwrap();
    let l1 = SettingsLayer {
        scope: LayerScope::Node(node),
        version: 1,
        values: vec![1],
    };
    let l2 = SettingsLayer {
        scope: LayerScope::Node(node),
        version: 1,
        values: vec![2],
    };
    graph.set_layer(b"k".to_vec(), l1.clone()).unwrap();
    graph.set_layer(b"k".to_vec(), l2.clone()).unwrap();
    graph
        .replace(node, desc("plugin_a", vec![2]), &mut loaded)
        .unwrap();
    graph.restart(node, &mut loaded).unwrap();
    assert!(graph.remove(node));
    (graph, l1, l2)
}

#[test]
fn earlier_edits_on_an_unbuilt_node_undo_and_redo_cleanly() {
    let (mut graph, l1, l2) = edited_then_removed();
    let mut unloaded = TestFactory::with(&["walk"]);
    let mut unbuilt = Vec::new();
    let mut unconnected = Vec::new();
    let mut undo_one =
        |graph: &mut Graph, unbuilt: &mut Vec<Unbuilt>, unconnected: &mut Vec<Unconnected>| {
            assert!(
                graph
                    .undo_keeping_unbuilt(&mut unloaded, unbuilt, unconnected)
                    .unwrap()
                    .is_step()
            );
        };

    undo_one(&mut graph, &mut unbuilt, &mut unconnected);
    assert_eq!(unbuilt[0].node.description, desc("plugin_a", vec![2]));
    assert_eq!(unbuilt[0].layers.get(b"k".as_slice()), Some(&l2));
    assert_eq!(unbuilt[0].owner, Some(Owner::Window(WindowId(1))));
    assert_eq!(unconnected.len(), 1);

    // Undo restart, replace, second layer, first layer, owner, connect, add.
    undo_one(&mut graph, &mut unbuilt, &mut unconnected);
    undo_one(&mut graph, &mut unbuilt, &mut unconnected);
    assert_eq!(unbuilt[0].node.description, desc("plugin_a", vec![1]));
    undo_one(&mut graph, &mut unbuilt, &mut unconnected);
    assert_eq!(unbuilt[0].layers.get(b"k".as_slice()), Some(&l1));
    undo_one(&mut graph, &mut unbuilt, &mut unconnected);
    assert!(unbuilt[0].layers.is_empty());
    undo_one(&mut graph, &mut unbuilt, &mut unconnected);
    assert_eq!(unbuilt[0].owner, None);
    undo_one(&mut graph, &mut unbuilt, &mut unconnected);
    assert!(unconnected.is_empty());
    undo_one(&mut graph, &mut unbuilt, &mut unconnected);
    assert!(unbuilt.is_empty());

    for _ in 0..7 {
        assert!(
            graph
                .redo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut unconnected)
                .unwrap()
                .is_step()
        );
    }
    assert_eq!(unbuilt[0].node.description, desc("plugin_a", vec![2]));
    assert_eq!(unbuilt[0].layers.get(b"k".as_slice()), Some(&l2));
    assert_eq!(unbuilt[0].owner, Some(Owner::Window(WindowId(1))));
    assert_eq!(unconnected.len(), 1);

    assert!(
        graph
            .redo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut unconnected)
            .unwrap()
            .is_step()
    );
    assert!(unbuilt.is_empty() && unconnected.is_empty());
}

#[test]
fn derived_downstream_wire_stays_unconnected_while_upstream_is_unbuilt() {
    let mut graph = Graph::new();
    let mut loaded = TestFactory::with(&["extra_source", "plugin_a", "pass", "needs_extra"]);
    let src = graph
        .add_described(desc("extra_source", vec![]), &mut loaded)
        .unwrap();
    let mid = graph
        .add_described(desc("plugin_a", vec![]), &mut loaded)
        .unwrap();
    let pass = graph
        .add_described(desc("pass", vec![]), &mut loaded)
        .unwrap();
    let sink = graph
        .add_described(desc("needs_extra", vec![]), &mut loaded)
        .unwrap();
    graph.connect(src.output(0), mid.input(0)).unwrap();
    graph.connect(mid.output(0), pass.input(0)).unwrap();
    graph.connect(pass.output(0), sink.input(0)).unwrap();

    // Removing `mid` drops `pass -> sink` because `pass` loses `extra`.
    assert!(graph.remove(mid));
    assert!(graph.connections(sink).is_empty(), "derived wire dropped");

    let mut unloaded = TestFactory::with(&["extra_source", "pass", "needs_extra"]);
    let mut unbuilt = Vec::new();
    let mut unconnected = Vec::new();
    assert!(
        graph
            .undo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut unconnected)
            .unwrap()
            .is_step()
    );
    assert_eq!(unbuilt.len(), 1, "mid is unbuilt");
    assert_eq!(
        unconnected.len(),
        3,
        "src->mid, mid->pass, and derived pass->sink kept unconnected"
    );
    assert!(
        unconnected.iter().any(|wire| wire.connection
            == Connection::forward(pass.output(0), sink.input(0))
            && matches!(wire.error, ConnectError::Mismatch { .. })),
        "derived mismatch recorded: {unconnected:?}"
    );

    assert!(
        graph
            .redo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut unconnected)
            .unwrap()
            .is_step()
    );
    assert!(unbuilt.is_empty());
    assert!(unconnected.is_empty());

    // Reloading plugin_a restores the full live chain including pass -> sink.
    assert!(
        graph
            .undo_keeping_unbuilt(&mut loaded, &mut unbuilt, &mut unconnected)
            .unwrap()
            .is_step()
    );
    assert!(unbuilt.is_empty());
    assert!(unconnected.is_empty());
    assert_eq!(
        graph.connections(sink),
        vec![Connection::forward(pass.output(0), sink.input(0))]
    );
}

#[test]
fn feedback_wire_and_mixed_chart_removal_round_trip_through_unbuilt() {
    let mut graph = Graph::new();
    let mut loaded = TestFactory::with(&["plugin_a", "pass"]);
    assert!(graph.add_window(WindowId(1)));
    let chart = graph
        .add_chart(ChartState {
            symbol: String::from("ETH"),
            timeframe: String::from("5m"),
            window: WindowId(1),
        })
        .unwrap();
    let a = graph
        .add_described_owned(desc("plugin_a", vec![]), Owner::Chart(chart), &mut loaded)
        .unwrap();
    let b = graph
        .add_described_owned(desc("pass", vec![]), Owner::Chart(chart), &mut loaded)
        .unwrap();
    graph.connect(a.output(0), b.input(0)).unwrap();
    graph.connect_feedback(b.output(0), a.input(0)).unwrap();

    assert!(graph.remove_chart(chart).is_some());

    let mut unloaded = TestFactory::with(&["pass"]);
    let mut unbuilt = Vec::new();
    let mut unconnected = Vec::new();
    assert!(
        graph
            .undo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut unconnected)
            .unwrap()
            .is_step()
    );
    assert!(graph.chart(chart).is_some(), "chart came back live");
    assert!(graph.description(b).is_some(), "loaded node came back live");
    assert_eq!(unbuilt.len(), 1, "unloaded node kept in unbuilt");
    assert_eq!(unbuilt[0].node.id, a);
    assert_eq!(unbuilt[0].owner, Some(Owner::Chart(chart)));
    assert_eq!(
        unconnected.len(),
        2,
        "forward and feedback wires both preserved"
    );
    assert!(
        unconnected
            .iter()
            .any(|wire| wire.connection == Connection::feedback(b.output(0), a.input(0)))
    );

    assert!(
        graph
            .redo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut unconnected)
            .unwrap()
            .is_step()
    );
    assert!(graph.chart(chart).is_none());
    assert!(unbuilt.is_empty());
    assert!(unconnected.is_empty());
}

#[test]
fn empty_history_returns_nothing_and_loaded_save_reopens() {
    let mut graph = Graph::new();
    let mut factory = TestFactory::with(&["walk"]);
    let mut unbuilt = Vec::new();
    let mut unconnected = Vec::new();
    assert_eq!(
        graph
            .undo_keeping_unbuilt(&mut factory, &mut unbuilt, &mut unconnected)
            .unwrap(),
        Walked::Nothing
    );
    assert_eq!(
        graph
            .redo_keeping_unbuilt(&mut factory, &mut unbuilt, &mut unconnected)
            .unwrap(),
        Walked::Nothing
    );

    // Add a live walk and a saved-style unbuilt node round-trip via Graph::load.
    let walk = graph
        .add_described(desc("walk", vec![]), &mut factory)
        .unwrap();
    let saved = SavedGraph {
        seed: 0,
        nodes: vec![
            SavedNode {
                id: walk,
                description: desc("walk", vec![]),
            },
            SavedNode {
                id: NodeId::from_index(1),
                description: desc("plugin_a", vec![7]),
            },
        ],
        connections: vec![Connection::forward(
            walk.output(0),
            NodeId::from_index(1).input(0),
        )],
        ..SavedGraph::default()
    };
    let loaded = Graph::load(&saved, &mut factory).unwrap();
    assert_eq!(loaded.unbuilt.len(), 1);
    assert_eq!(loaded.unconnected.len(), 1);
    assert_eq!(loaded.unbuilt[0].layers, BTreeMap::new());
    let mut again = loaded.graph.save();
    again.keep_unbuilt(&loaded.unbuilt, &loaded.unconnected);
    assert_eq!(again, saved);
    let mut both = TestFactory::with(&["walk", "plugin_a"]);
    let reopened = Graph::load(&again, &mut both).unwrap();
    assert!(reopened.unbuilt.is_empty());
    assert!(reopened.unconnected.is_empty());
    let mut g = reopened.graph;
    g.wake(walk);
    g.step(Timestamp(1)).unwrap();
}

#[test]
fn live_restart_still_rebuilds_and_fails_on_loaded_build_error() {
    let mut graph = Graph::new();
    let mut loaded = TestFactory::with(&["walk"]);
    let walk = graph
        .add_described(desc("walk", vec![]), &mut loaded)
        .unwrap();
    graph.wake(walk);
    graph.step(Timestamp(1)).unwrap();
    graph.restart(walk, &mut loaded).unwrap();
    graph.wake(walk);
    graph.step(Timestamp(2)).unwrap();
    assert_eq!(graph.output(walk.output(0)).unwrap().row_count(), 1);

    let mut failing = TestFactory::with(&["walk"]);
    failing.fail_loaded.push(String::from("walk"));
    let mut unbuilt = Vec::new();
    let mut unconnected = Vec::new();
    assert!(matches!(
        graph.undo_keeping_unbuilt(&mut failing, &mut unbuilt, &mut unconnected),
        Err(UndoError::Build { .. })
    ));

    let rev = graph.revision();
    assert!(
        graph
            .undo_keeping_unbuilt(&mut loaded, &mut unbuilt, &mut unconnected)
            .unwrap()
            .is_step()
    );
    assert_ne!(graph.revision(), rev);
    assert!(
        graph.output(walk.output(0)).is_none(),
        "live restart rebuilt node and cleared its output"
    );
}

#[test]
fn live_mismatch_without_unbuilt_node_and_duplicate_derived_wire_diverge() {
    let mut graph = Graph::new();
    let mut loaded = TestFactory::with(&["extra_source", "pass", "needs_extra"]);
    let src = graph
        .add_described(desc("extra_source", vec![]), &mut loaded)
        .unwrap();
    let pass = graph
        .add_described(desc("pass", vec![]), &mut loaded)
        .unwrap();
    let sink = graph
        .add_described(desc("needs_extra", vec![]), &mut loaded)
        .unwrap();
    graph.connect(src.output(0), pass.input(0)).unwrap();
    graph.connect(pass.output(0), sink.input(0)).unwrap();
    assert!(graph.remove(pass));

    // When `pass` builds live without `extra`, there is no unbuilt node, so Mismatch diverges.
    let mut no_extra = TestFactory::with(&["extra_source", "pass", "needs_extra"]);
    no_extra.derive_extra = false;
    let mut unbuilt = Vec::new();
    let mut unconnected = Vec::new();
    assert!(matches!(
        graph.undo_keeping_unbuilt(&mut no_extra, &mut unbuilt, &mut unconnected),
        Err(UndoError::Diverged { .. })
    ));

    // With an unbuilt upstream node, a duplicate unconnected wire to `sink` still diverges.
    let mut g2 = Graph::new();
    let mut all = TestFactory::with(&["extra_source", "plugin_a", "pass", "needs_extra"]);
    let s2 = g2
        .add_described(desc("extra_source", vec![]), &mut all)
        .unwrap();
    let m2 = g2
        .add_described(desc("plugin_a", vec![]), &mut all)
        .unwrap();
    let p2 = g2.add_described(desc("pass", vec![]), &mut all).unwrap();
    let k2 = g2
        .add_described(desc("needs_extra", vec![]), &mut all)
        .unwrap();
    g2.connect(s2.output(0), m2.input(0)).unwrap();
    g2.connect(m2.output(0), p2.input(0)).unwrap();
    g2.connect(p2.output(0), k2.input(0)).unwrap();
    assert!(g2.remove(m2));
    let mut unloaded = TestFactory::with(&["extra_source", "pass", "needs_extra"]);
    let mut wires = vec![Unconnected {
        connection: Connection::forward(p2.output(0), k2.input(0)),
        error: ConnectError::NoSuchOutput {
            output: p2.output(0),
        },
    }];
    assert!(matches!(
        g2.undo_keeping_unbuilt(&mut unloaded, &mut Vec::new(), &mut wires),
        Err(UndoError::Diverged { .. })
    ));
}

#[test]
fn diverged_restore_and_remove_guards_reject_corrupted_unbuilt_state() {
    let mut unloaded = TestFactory::with(&["walk"]);
    let mut loaded = TestFactory::with(&["plugin_a"]);

    let mut g = Graph::new();
    let node = g
        .add_described(desc("plugin_a", vec![]), &mut loaded)
        .unwrap();
    assert!(g.remove(node));
    let mut dup = vec![Unbuilt {
        node: SavedNode {
            id: node,
            description: desc("plugin_a", vec![]),
        },
        owner: None,
        layers: BTreeMap::new(),
        error: NodeError {
            message: String::from("dup"),
        },
    }];
    assert!(matches!(
        g.undo_keeping_unbuilt(&mut unloaded, &mut dup, &mut Vec::new()),
        Err(UndoError::Diverged { .. })
    ));

    for with_owner in [true, false] {
        let mut g = Graph::new();
        assert!(g.add_window(WindowId(1)));
        let node = g
            .add_described(desc("plugin_a", vec![]), &mut loaded)
            .unwrap();
        assert!(g.remove(node));
        let mut unbuilt = Vec::new();
        let mut wires = Vec::new();
        assert!(
            g.undo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut wires)
                .unwrap()
                .is_step()
        );
        if with_owner {
            unbuilt[0].owner = Some(Owner::Window(WindowId(1)));
        } else {
            unbuilt[0].layers.insert(
                b"k".to_vec(),
                SettingsLayer {
                    scope: LayerScope::Node(node),
                    version: 1,
                    values: vec![1],
                },
            );
        }
        assert!(matches!(
            g.redo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut wires),
            Err(UndoError::Diverged { .. })
        ));
    }
}

#[test]
fn remove_unbuilt_drains_stray_incoming_and_outgoing_wires() {
    let mut unloaded = TestFactory::with(&["walk", "pass"]);
    let mut both = TestFactory::with(&["walk", "plugin_a", "pass"]);
    let mut g = Graph::new();
    let w = g.add_described(desc("walk", vec![]), &mut both).unwrap();
    let n = g
        .add_described(desc("plugin_a", vec![]), &mut both)
        .unwrap();
    let t = g.add_described(desc("pass", vec![]), &mut both).unwrap();
    assert!(g.remove(n));
    let mut unbuilt = Vec::new();
    let mut wires = Vec::new();
    assert!(
        g.undo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut wires)
            .unwrap()
            .is_step()
    );
    // Push outgoing before incoming to verify incoming is recorded before outgoing.
    wires.push(Unconnected {
        connection: Connection::forward(n.output(0), t.input(0)),
        error: ConnectError::NoSuchOutput {
            output: n.output(0),
        },
    });
    wires.push(Unconnected {
        connection: Connection::forward(w.output(0), n.input(0)),
        error: ConnectError::NoSuchInput { input: n.input(0) },
    });
    assert!(
        g.redo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut wires)
            .unwrap()
            .is_step()
    );
    assert!(wires.is_empty(), "incoming and outgoing wires drained");
    let saved = g.save();
    let step_edits = &saved.history.undo.last().unwrap().edits;
    assert_eq!(
        step_edits[1],
        SavedEdit::Connect(Connection::forward(w.output(0), n.input(0))),
        "incoming wire comes before outgoing wire"
    );
    assert_eq!(
        step_edits[2],
        SavedEdit::Connect(Connection::forward(n.output(0), t.input(0))),
        "outgoing wire follows incoming wire"
    );
}

#[test]
fn diverged_connect_guards_on_missing_endpoints_and_taken_inputs() {
    let mut both = TestFactory::with(&["walk", "plugin_a", "pass"]);
    let mut unloaded = TestFactory::with(&["walk", "pass"]);

    for drop_from in [true, false] {
        let mut g = Graph::new();
        let w = g.add_described(desc("walk", vec![]), &mut both).unwrap();
        let n = g
            .add_described(desc("plugin_a", vec![]), &mut both)
            .unwrap();
        let t = g.add_described(desc("pass", vec![]), &mut both).unwrap();
        if drop_from {
            g.connect(n.output(0), t.input(0)).unwrap();
            assert!(g.disconnect(t.input(0)).is_some());
        } else {
            g.connect(w.output(0), n.input(0)).unwrap();
            assert!(g.disconnect(n.input(0)).is_some());
        }
        assert!(g.remove(n));
        let mut unbuilt = Vec::new();
        let mut wires = Vec::new();
        assert!(
            g.undo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut wires)
                .unwrap()
                .is_step()
        );
        unbuilt.clear();
        assert!(matches!(
            g.undo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut wires),
            Err(UndoError::Diverged { .. })
        ));
    }

    let mut g = Graph::new();
    let w = g.add_described(desc("walk", vec![]), &mut both).unwrap();
    let n = g
        .add_described(desc("plugin_a", vec![]), &mut both)
        .unwrap();
    let t = g.add_described(desc("pass", vec![]), &mut both).unwrap();
    g.connect(n.output(0), t.input(0)).unwrap();
    assert!(g.remove(n));
    let history = g.save().history;
    g.connect(w.output(0), t.input(0)).unwrap();
    g.set_history(history);
    assert!(matches!(
        g.undo_keeping_unbuilt(&mut unloaded, &mut Vec::new(), &mut Vec::new()),
        Err(UndoError::Diverged { .. })
    ));
}

#[test]
fn grouped_restart_then_remove_undoes_cleanly_loaded_and_unloaded() {
    for keep_loaded in [true, false] {
        let mut graph = Graph::new();
        let mut loaded = TestFactory::with(&["plugin_a"]);
        let n = graph
            .add_described(desc("plugin_a", vec![1]), &mut loaded)
            .unwrap();
        graph.begin_group_with_label("Restart and remove");
        graph.restart(n, &mut loaded).unwrap();
        assert!(graph.remove(n));
        graph.end_group();

        let mut factory = if keep_loaded {
            TestFactory::with(&["plugin_a"])
        } else {
            TestFactory::with(&[])
        };
        let mut unbuilt = Vec::new();
        let mut wires = Vec::new();
        let walked = graph
            .undo_keeping_unbuilt(&mut factory, &mut unbuilt, &mut wires)
            .unwrap();
        assert_eq!(walked.label(), Some("Restart and remove"));
        assert_eq!(graph.description(n).is_some(), keep_loaded);
        assert_eq!(unbuilt.len(), usize::from(!keep_loaded));
        assert!(graph.can_redo(), "history preserved");

        let redone = graph
            .redo_keeping_unbuilt(&mut factory, &mut unbuilt, &mut wires)
            .unwrap();
        assert_eq!(redone.label(), Some("Restart and remove"));
        assert!(graph.description(n).is_none() && unbuilt.is_empty());
    }
}

fn undo_step(
    graph: &mut Graph,
    factory: &mut dyn NodeFactory,
    unbuilt: &mut Vec<Unbuilt>,
    wires: &mut Vec<Unconnected>,
) {
    assert!(
        graph
            .undo_keeping_unbuilt(factory, unbuilt, wires)
            .unwrap()
            .is_step()
    );
}

fn redo_step(
    graph: &mut Graph,
    factory: &mut dyn NodeFactory,
    unbuilt: &mut Vec<Unbuilt>,
    wires: &mut Vec<Unconnected>,
) {
    assert!(
        graph
            .redo_keeping_unbuilt(factory, unbuilt, wires)
            .unwrap()
            .is_step()
    );
}

#[test]
fn replace_on_unbuilt_node_promotes_when_reloaded_and_demotes_when_unloaded() {
    let mut graph = Graph::new();
    let mut loaded = TestFactory::with(&["walk", "plugin_a", "pass"]);
    assert!(graph.add_window(WindowId(1)));
    let walk = graph
        .add_described(desc("walk", vec![]), &mut loaded)
        .unwrap();
    let n = graph
        .add_described_owned(
            desc("plugin_a", vec![1]),
            Owner::Window(WindowId(1)),
            &mut loaded,
        )
        .unwrap();
    let tail = graph
        .add_described(desc("pass", vec![]), &mut loaded)
        .unwrap();
    graph.connect(walk.output(0), n.input(0)).unwrap();
    graph.connect(n.output(0), tail.input(0)).unwrap();
    let layer = SettingsLayer {
        scope: LayerScope::Node(n),
        version: 1,
        values: vec![9],
    };
    graph.set_layer(b"own".to_vec(), layer.clone()).unwrap();
    graph
        .replace(n, desc("plugin_a", vec![2]), &mut loaded)
        .unwrap();
    assert!(graph.remove(n));

    let mut unloaded = TestFactory::with(&["walk", "pass"]);
    let mut unbuilt = Vec::new();
    let mut wires = Vec::new();
    undo_step(&mut graph, &mut unloaded, &mut unbuilt, &mut wires);
    assert_eq!((unbuilt.len(), wires.len()), (1, 2));

    undo_step(&mut graph, &mut loaded, &mut unbuilt, &mut wires);
    assert!(unbuilt.is_empty() && wires.is_empty());
    assert_eq!(graph.description(n), Some(&desc("plugin_a", vec![1])));
    assert_eq!(graph.owner(n), Some(Owner::Window(WindowId(1))));
    assert_eq!(graph.layer(b"own"), Some(&layer));
    assert_eq!(graph.connections(n).len(), 2);

    redo_step(&mut graph, &mut unloaded, &mut unbuilt, &mut wires);
    assert!(graph.description(n).is_none());
    assert_eq!(unbuilt.len(), 1);
    assert_eq!(unbuilt[0].node.description, desc("plugin_a", vec![2]));
    assert_eq!(unbuilt[0].owner, Some(Owner::Window(WindowId(1))));
    assert_eq!(unbuilt[0].layers.get(b"own".as_slice()), Some(&layer));
    assert_eq!(wires.len(), 2);
}

#[test]
fn kind_changing_replace_promotes_to_loaded_kind_and_demotes_on_redo() {
    let mut graph = Graph::new();
    let mut both = TestFactory::with(&["walk", "plugin_a", "plugin_b"]);
    let walk = graph
        .add_described(desc("walk", vec![]), &mut both)
        .unwrap();
    let n = graph
        .add_described(desc("plugin_b", vec![1]), &mut both)
        .unwrap();
    graph.connect(walk.output(0), n.input(0)).unwrap();
    graph
        .replace(n, desc("plugin_a", vec![2]), &mut both)
        .unwrap();
    assert!(graph.remove(n));

    let mut only_b = TestFactory::with(&["walk", "plugin_b"]);
    let mut unbuilt = Vec::new();
    let mut wires = Vec::new();
    undo_step(&mut graph, &mut only_b, &mut unbuilt, &mut wires);
    assert_eq!(unbuilt[0].node.description, desc("plugin_a", vec![2]));

    undo_step(&mut graph, &mut only_b, &mut unbuilt, &mut wires);
    assert!(unbuilt.is_empty() && wires.is_empty());
    assert_eq!(graph.description(n), Some(&desc("plugin_b", vec![1])));
    assert_eq!(
        graph.connections(n),
        vec![Connection::forward(walk.output(0), n.input(0))]
    );

    redo_step(&mut graph, &mut only_b, &mut unbuilt, &mut wires);
    assert!(graph.description(n).is_none());
    assert_eq!(unbuilt[0].node.description, desc("plugin_a", vec![2]));
    assert_eq!(wires.len(), 1);
}

#[test]
fn grouped_restore_loaded_then_replace_unloaded_demotes_cleanly() {
    let mut both = TestFactory::with(&["walk", "plugin_a", "plugin_b"]);
    let mut only_b = TestFactory::with(&["walk", "plugin_b"]);
    let mut g = Graph::new();
    let w = g.add_described(desc("walk", vec![]), &mut both).unwrap();
    let n = g
        .add_described(desc("plugin_a", vec![1]), &mut both)
        .unwrap();
    g.connect(w.output(0), n.input(0)).unwrap();
    g.begin_group_with_label("Swap and remove");
    g.replace(n, desc("plugin_b", vec![2]), &mut both).unwrap();
    assert!(g.remove(n));
    g.end_group();

    let mut unbuilt = Vec::new();
    let mut wires = Vec::new();
    assert_eq!(
        g.undo_keeping_unbuilt(&mut only_b, &mut unbuilt, &mut wires)
            .unwrap()
            .label(),
        Some("Swap and remove")
    );
    assert!(g.description(n).is_none());
    assert_eq!(unbuilt.len(), 1);
    assert_eq!(unbuilt[0].node.description, desc("plugin_a", vec![1]));
    assert_eq!(wires.len(), 1);
    redo_step(&mut g, &mut only_b, &mut unbuilt, &mut wires);
    assert!(unbuilt.is_empty() && wires.is_empty());
}

#[test]
fn restart_of_live_upstream_skips_unbuilt_downstream_without_desyncing_group() {
    let mut graph = Graph::new();
    let mut all = TestFactory::with(&["walk", "plugin_a", "pass"]);
    let walk = graph.add_described(desc("walk", vec![]), &mut all).unwrap();
    let mid = graph
        .add_described(desc("plugin_a", vec![]), &mut all)
        .unwrap();
    let tail = graph.add_described(desc("pass", vec![]), &mut all).unwrap();
    let other = graph
        .add_described(desc("pass", vec![7]), &mut all)
        .unwrap();
    graph.connect(walk.output(0), mid.input(0)).unwrap();
    graph.connect(mid.output(0), tail.input(0)).unwrap();

    // Forward group: remove(other), then restart(walk) (recording rebuilds [walk, mid, tail]).
    // Undo order: [Restart(walk, rebuilds: [walk, mid, tail]), Restore(other)].
    graph.begin_group_with_label("Remove and restart");
    assert!(graph.remove(other));
    graph.restart(walk, &mut all).unwrap();
    graph.end_group();
    assert!(graph.remove(mid));

    let mut unloaded = TestFactory::with(&["walk", "pass"]);
    let mut unbuilt = Vec::new();
    let mut wires = Vec::new();
    assert!(
        graph
            .undo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut wires)
            .unwrap()
            .is_step()
    );
    assert_eq!(unbuilt.len(), 1, "mid is unbuilt");

    // Case 1: undo group while plugin_a is unloaded (must not fail Build on mid).
    assert_eq!(
        graph
            .undo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut wires)
            .unwrap()
            .label(),
        Some("Remove and restart")
    );
    assert_eq!(
        graph.description(other),
        Some(&desc("pass", vec![7])),
        "other restored cleanly after Restart"
    );

    // Redo, then Case 2: reload plugin_a while mid stays in unbuilt; Restart must not leak
    // extra PlannedBuilds into Restore(other).
    assert!(
        graph
            .redo_keeping_unbuilt(&mut all, &mut unbuilt, &mut wires)
            .unwrap()
            .is_step()
    );
    assert!(graph.description(other).is_none());
    assert_eq!(unbuilt.len(), 1, "mid still unbuilt");
    assert_eq!(
        graph
            .undo_keeping_unbuilt(&mut all, &mut unbuilt, &mut wires)
            .unwrap()
            .label(),
        Some("Remove and restart")
    );
    assert_eq!(
        graph.description(other),
        Some(&desc("pass", vec![7])),
        "planned queue stayed aligned for Restore(other)"
    );
}

#[test]
fn unbuilt_only_undo_closes_repair_window_on_loaded_graph() {
    let mut graph = Graph::new();
    let mut loaded = TestFactory::with(&["plugin_a"]);
    let n = graph
        .add_described(desc("plugin_a", vec![1]), &mut loaded)
        .unwrap();
    assert!(graph.remove(n));
    let saved = graph.save();

    let mut reloaded = Graph::load(&saved, &mut loaded).unwrap();
    let mut unloaded = TestFactory::with(&[]);
    let mut unbuilt = Vec::new();
    let mut wires = Vec::new();
    assert!(
        reloaded
            .graph
            .undo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut wires)
            .unwrap()
            .is_step()
    );
    assert_eq!(unbuilt.len(), 1);
    assert_eq!(
        reloaded.graph.begin_repair(),
        Err(RepairError::Edited),
        "unbuilt-only undo closes the repair window"
    );
}

#[test]
fn replay_ignores_unbuilt_only_undo_redo_and_push_redo_skips_empty_steps() {
    let Chain {
        mut graph,
        chart,
        walk,
        first,
        second,
        layer,
        ..
    } = build_chain();
    graph.begin_group_with_label("Unload plugin_a");
    assert!(graph.remove(first) && graph.remove(second));
    graph.end_group();
    graph.wake(walk);
    graph.step(Timestamp(1)).unwrap();

    let mut unloaded = TestFactory::with(&["walk", "pass"]);
    let mut loaded = TestFactory::with(&["walk", "plugin_a", "pass"]);
    let mut unbuilt = Vec::new();
    let mut wires = Vec::new();
    undo_step(&mut graph, &mut unloaded, &mut unbuilt, &mut wires);
    graph.step(Timestamp(2)).unwrap();
    redo_step(&mut graph, &mut unloaded, &mut unbuilt, &mut wires);
    graph.step(Timestamp(3)).unwrap();
    undo_step(&mut graph, &mut loaded, &mut unbuilt, &mut wires);
    graph.step(Timestamp(4)).unwrap();

    let journal = graph.take_journal();
    let mut replayed = Graph::with_seed(journal.seed);
    for step in &journal.steps {
        replayed.replay(step, &mut loaded).unwrap();
    }
    assert_eq!(
        replayed.description(first),
        Some(&desc("plugin_a", vec![1]))
    );
    assert_eq!(
        replayed.description(second),
        Some(&desc("plugin_a", vec![2]))
    );
    assert_eq!(replayed.owner(first), Some(Owner::Chart(chart)));
    assert_eq!(replayed.layer(b"node-1"), Some(&layer));
    assert_eq!(replayed.redo_label(), Some("Unload plugin_a"));
    assert_eq!(
        replayed.redo(&mut loaded).unwrap().label(),
        Some("Unload plugin_a")
    );
    assert!(!replayed.can_redo(), "no phantom empty redo step");

    let mut empty = Graph::new();
    let step = JournalStep {
        now: Timestamp(1),
        edits: vec![HostEdit::Undo { edits: Vec::new() }],
        entries: Vec::new(),
    };
    empty.replay(&step, &mut loaded).unwrap();
    assert!(!empty.can_redo(), "push_redo ignores empty steps");
}

#[test]
fn set_layer_keeps_keys_globally_unique_across_live_and_unbuilt_nodes() {
    let mut graph = Graph::new();
    let mut loaded = TestFactory::with(&["plugin_a"]);
    let a = graph
        .add_described(desc("plugin_a", vec![1]), &mut loaded)
        .unwrap();
    let b = graph
        .add_described(desc("plugin_a", vec![2]), &mut loaded)
        .unwrap();
    let mk = |scope, val| SettingsLayer {
        scope,
        version: 1,
        values: vec![val],
    };
    let (ws, la, lb) = (
        mk(LayerScope::Workspace, 1),
        mk(LayerScope::Node(a), 2),
        mk(LayerScope::Node(b), 3),
    );
    graph.set_layer(b"k".to_vec(), ws.clone()).unwrap();
    graph.set_layer(b"k".to_vec(), la.clone()).unwrap();
    graph.set_layer(b"k".to_vec(), lb.clone()).unwrap();
    graph.begin_group();
    assert!(graph.remove(a) && graph.remove(b));
    graph.end_group();

    let mut unloaded = TestFactory::with(&[]);
    let mut unbuilt = Vec::new();
    let mut wires = Vec::new();
    undo_step(&mut graph, &mut unloaded, &mut unbuilt, &mut wires);
    assert!(graph.layer(b"k").is_none() && unbuilt[0].layers.is_empty());
    assert_eq!(unbuilt[1].layers.get(b"k".as_slice()), Some(&lb));

    undo_step(&mut graph, &mut unloaded, &mut unbuilt, &mut wires);
    assert_eq!(unbuilt[0].layers.get(b"k".as_slice()), Some(&la));
    assert!(unbuilt[1].layers.is_empty() && graph.layer(b"k").is_none());

    undo_step(&mut graph, &mut unloaded, &mut unbuilt, &mut wires);
    assert_eq!(graph.layer(b"k"), Some(&ws));
    assert!(unbuilt[0].layers.is_empty() && unbuilt[1].layers.is_empty());

    redo_step(&mut graph, &mut unloaded, &mut unbuilt, &mut wires);
    assert!(graph.layer(b"k").is_none() && unbuilt[0].layers.get(b"k".as_slice()) == Some(&la));
    redo_step(&mut graph, &mut unloaded, &mut unbuilt, &mut wires);
    assert!(unbuilt[0].layers.is_empty() && unbuilt[1].layers.get(b"k".as_slice()) == Some(&lb));
}

#[test]
fn multi_step_derived_wire_undo_survives_keep_unbuilt_reopen_and_redo() {
    let mut graph = Graph::new();
    let mut loaded = TestFactory::with(&["extra_source", "plugin_a", "pass", "needs_extra"]);
    let src = graph
        .add_described(desc("extra_source", vec![]), &mut loaded)
        .unwrap();
    let mid = graph
        .add_described(desc("plugin_a", vec![]), &mut loaded)
        .unwrap();
    let pass = graph
        .add_described(desc("pass", vec![]), &mut loaded)
        .unwrap();
    let sink = graph
        .add_described(desc("needs_extra", vec![]), &mut loaded)
        .unwrap();
    graph.connect(src.output(0), mid.input(0)).unwrap();
    graph.connect(mid.output(0), pass.input(0)).unwrap();
    graph.connect(pass.output(0), sink.input(0)).unwrap();
    assert!(graph.disconnect(sink.input(0)).is_some());
    assert!(graph.remove(mid));

    let mut unloaded = TestFactory::with(&["extra_source", "pass", "needs_extra"]);
    let mut unbuilt = Vec::new();
    let mut wires = Vec::new();
    // Step 1: undo remove(mid) -> mid enters `unbuilt`.
    assert!(
        graph
            .undo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut wires)
            .unwrap()
            .is_step()
    );
    // Step 2: undo disconnect(sink) in a separate step -> pass -> sink kept via !nodes.is_empty().
    assert!(
        graph
            .undo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut wires)
            .unwrap()
            .is_step()
    );
    assert_eq!(wires.len(), 3, "all three wires kept across separate steps");

    // keep_unbuilt preserves the derived downstream wire pass -> sink across save/reopen.
    let mut saved = graph.save();
    saved.keep_unbuilt(&unbuilt, &wires);
    assert_eq!(saved.connections.len(), 3, "derived wire saved");

    let reopened_unloaded = Graph::load(&saved, &mut unloaded).unwrap();
    assert_eq!(reopened_unloaded.unconnected.len(), 3);
    let reopened_loaded = Graph::load(&saved, &mut loaded).unwrap();
    assert!(reopened_loaded.unbuilt.is_empty() && reopened_loaded.unconnected.is_empty());
    assert_eq!(
        reopened_loaded.graph.connections(sink),
        vec![Connection::forward(pass.output(0), sink.input(0))]
    );

    // Redoing both steps on the original graph cleanly drains all wires and unbuilt nodes.
    assert!(
        graph
            .redo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut wires)
            .unwrap()
            .is_step()
    );
    assert!(
        graph
            .redo_keeping_unbuilt(&mut unloaded, &mut unbuilt, &mut wires)
            .unwrap()
            .is_step()
    );
    assert!(unbuilt.is_empty() && wires.is_empty());
}

#[test]
fn unsorted_unbuilt_and_unconnected_inputs_still_reject_duplicates() {
    let mut all = TestFactory::with(&["walk", "plugin_a", "pass"]);
    let mut unloaded = TestFactory::with(&["walk", "pass"]);
    let err = || NodeError {
        message: String::from("missing"),
    };

    // Unsorted unbuilt [NodeId(5), NodeId(2)] must still reject restoring duplicate NodeId(2).
    let mut g = Graph::new();
    let _w0 = g.add_described(desc("walk", vec![]), &mut all).unwrap();
    let _w1 = g.add_described(desc("walk", vec![]), &mut all).unwrap();
    let n2 = g.add_described(desc("plugin_a", vec![]), &mut all).unwrap();
    assert!(g.remove(n2));
    let mut unsorted_nodes = vec![
        Unbuilt {
            node: SavedNode {
                id: NodeId::from_index(5),
                description: desc("plugin_a", vec![]),
            },
            owner: None,
            layers: BTreeMap::new(),
            error: err(),
        },
        Unbuilt {
            node: SavedNode {
                id: n2,
                description: desc("plugin_a", vec![]),
            },
            owner: None,
            layers: BTreeMap::new(),
            error: err(),
        },
    ];
    assert!(matches!(
        g.undo_keeping_unbuilt(&mut unloaded, &mut unsorted_nodes, &mut Vec::new()),
        Err(UndoError::Diverged { .. })
    ));

    // Unsorted unconnected [to NodeId(5), to n2] must still reject duplicate wire to n2.
    let mut g2 = Graph::new();
    let w = g2.add_described(desc("walk", vec![]), &mut all).unwrap();
    let n = g2
        .add_described(desc("plugin_a", vec![]), &mut all)
        .unwrap();
    g2.connect(w.output(0), n.input(0)).unwrap();
    assert!(g2.remove(n));
    let mut unsorted_wires = vec![
        Unconnected {
            connection: Connection::forward(w.output(0), NodeId::from_index(5).input(0)),
            error: ConnectError::NoSuchInput {
                input: NodeId::from_index(5).input(0),
            },
        },
        Unconnected {
            connection: Connection::forward(w.output(0), n.input(0)),
            error: ConnectError::NoSuchInput { input: n.input(0) },
        },
    ];
    assert!(matches!(
        g2.undo_keeping_unbuilt(&mut unloaded, &mut Vec::new(), &mut unsorted_wires),
        Err(UndoError::Diverged { .. })
    ));
}

#[test]
fn grouped_restart_replace_unloaded_then_remove_undoes_cleanly() {
    let mut both = TestFactory::with(&["walk", "plugin_a", "plugin_b"]);
    let mut only_b = TestFactory::with(&["walk", "plugin_b"]);
    let mut graph = Graph::new();
    let walk = graph
        .add_described(desc("walk", vec![]), &mut both)
        .unwrap();
    let n = graph
        .add_described(desc("plugin_b", vec![1]), &mut both)
        .unwrap();
    graph.connect(walk.output(0), n.input(0)).unwrap();

    // Undo runs: [Restore(1, plugin_a), Connect(0 -> 1), Replace(1, plugin_b), Restart(0, [0, 1])].
    graph.begin_group_with_label("Restart swap remove");
    graph.restart(walk, &mut both).unwrap();
    graph
        .replace(n, desc("plugin_a", vec![2]), &mut both)
        .unwrap();
    assert!(graph.remove(n));
    graph.end_group();

    let mut unbuilt = Vec::new();
    let mut wires = Vec::new();
    assert_eq!(
        graph
            .undo_keeping_unbuilt(&mut only_b, &mut unbuilt, &mut wires)
            .unwrap()
            .label(),
        Some("Restart swap remove")
    );
    assert!(unbuilt.is_empty() && wires.is_empty());
    assert_eq!(graph.description(n), Some(&desc("plugin_b", vec![1])));
    assert_eq!(
        graph.connections(n),
        vec![Connection::forward(walk.output(0), n.input(0))]
    );
    assert!(graph.can_redo(), "history preserved");

    redo_step(&mut graph, &mut only_b, &mut unbuilt, &mut wires);
    assert!(graph.description(n).is_none() && unbuilt.is_empty() && wires.is_empty());
}

#[test]
fn grouped_restart_demote_then_promote_undoes_cleanly() {
    let mut both = TestFactory::with(&["walk", "plugin_a", "plugin_b"]);
    let mut only_b = TestFactory::with(&["walk", "plugin_b"]);
    let mut graph = Graph::new();
    let walk = graph
        .add_described(desc("walk", vec![]), &mut both)
        .unwrap();
    let n = graph
        .add_described(desc("plugin_b", vec![1]), &mut both)
        .unwrap();
    graph.connect(walk.output(0), n.input(0)).unwrap();

    // Undo runs: [Replace(1, plugin_a) (demote), Replace(1, plugin_b) (promote), Restart(0)].
    graph.begin_group_with_label("Restart round trip");
    graph.restart(walk, &mut both).unwrap();
    graph
        .replace(n, desc("plugin_a", vec![2]), &mut both)
        .unwrap();
    graph
        .replace(n, desc("plugin_b", vec![3]), &mut both)
        .unwrap();
    graph.end_group();

    let mut unbuilt = Vec::new();
    let mut wires = Vec::new();
    assert_eq!(
        graph
            .undo_keeping_unbuilt(&mut only_b, &mut unbuilt, &mut wires)
            .unwrap()
            .label(),
        Some("Restart round trip")
    );
    assert!(unbuilt.is_empty() && wires.is_empty());
    assert_eq!(graph.description(n), Some(&desc("plugin_b", vec![1])));
    assert_eq!(
        graph.connections(n),
        vec![Connection::forward(walk.output(0), n.input(0))]
    );

    redo_step(&mut graph, &mut only_b, &mut unbuilt, &mut wires);
    assert!(unbuilt.is_empty() && wires.is_empty());
    assert_eq!(graph.description(n), Some(&desc("plugin_b", vec![3])));
    assert_eq!(
        graph.connections(n),
        vec![Connection::forward(walk.output(0), n.input(0))]
    );
}

#[test]
fn promotion_reconnects_multi_hop_derived_chain_in_non_topological_id_order() {
    let mut all = TestFactory::with(&[
        "extra_source",
        "plugin_a",
        "plugin_b",
        "pass",
        "needs_extra_pass",
        "needs_extra",
    ]);
    let mut graph = Graph::new();
    let src = graph
        .add_described(desc("extra_source", vec![]), &mut all)
        .unwrap();
    let mid = graph
        .add_described(desc("plugin_b", vec![1]), &mut all)
        .unwrap();
    let pass_a = graph.add_described(desc("pass", vec![]), &mut all).unwrap();
    // Allocate `sink` (NodeId(3)) before `hop` (NodeId(4)) so wire 4 -> 3 sorts before 2 -> 4.
    let sink = graph
        .add_described(desc("needs_extra", vec![]), &mut all)
        .unwrap();
    let hop = graph
        .add_described(desc("needs_extra_pass", vec![]), &mut all)
        .unwrap();
    assert!(sink < hop, "sink id precedes hop id");
    graph.connect(src.output(0), mid.input(0)).unwrap();
    graph.connect(mid.output(0), pass_a.input(0)).unwrap();
    graph.connect(pass_a.output(0), hop.input(0)).unwrap();
    graph.connect(hop.output(0), sink.input(0)).unwrap();
    graph
        .replace(mid, desc("plugin_a", vec![2]), &mut all)
        .unwrap();
    assert!(graph.remove(mid));

    let mut unloaded = TestFactory::with(&[
        "extra_source",
        "plugin_b",
        "pass",
        "needs_extra_pass",
        "needs_extra",
    ]);
    let mut unbuilt = Vec::new();
    let mut wires = Vec::new();
    undo_step(&mut graph, &mut unloaded, &mut unbuilt, &mut wires);
    assert_eq!((unbuilt.len(), wires.len()), (1, 4));

    // Undoing Replace promotes `mid` back to `plugin_b`; fixed-point retry must connect both
    // `pass_a -> hop` (2 -> 4) and `hop -> sink` (4 -> 3) despite `sink < hop`.
    undo_step(&mut graph, &mut unloaded, &mut unbuilt, &mut wires);
    assert!(unbuilt.is_empty(), "mid promoted live");
    assert!(wires.is_empty(), "all multi-hop derived wires reconnected");
    assert_eq!(
        graph.connections(hop),
        vec![
            Connection::forward(pass_a.output(0), hop.input(0)),
            Connection::forward(hop.output(0), sink.input(0)),
        ]
    );
    assert_eq!(
        graph.connections(sink),
        vec![Connection::forward(hop.output(0), sink.input(0))]
    );

    // Redoing Replace demotes `mid` back to unbuilt `plugin_a` and must rederive `pass_a` so
    // both derived downstream wires are dropped from the live graph and stashed in `wires`.
    redo_step(&mut graph, &mut unloaded, &mut unbuilt, &mut wires);
    assert_eq!((unbuilt.len(), wires.len()), (1, 4));
    assert!(graph.connections(hop).is_empty());
    assert!(graph.connections(sink).is_empty());
}

#[test]
fn keep_unbuilt_skips_rewired_unconnected_edge_in_downstream_check() {
    let mut loaded =
        TestFactory::with(&["extra_source", "walk", "plugin_a", "pass", "needs_extra"]);
    let mut graph = Graph::new();
    let src = graph
        .add_described(desc("extra_source", vec![]), &mut loaded)
        .unwrap();
    let mid = graph
        .add_described(desc("plugin_a", vec![]), &mut loaded)
        .unwrap();
    let pass = graph
        .add_described(desc("pass", vec![]), &mut loaded)
        .unwrap();
    let sink = graph
        .add_described(desc("needs_extra", vec![]), &mut loaded)
        .unwrap();
    let alt = graph
        .add_described(desc("walk", vec![]), &mut loaded)
        .unwrap();
    graph.connect(src.output(0), mid.input(0)).unwrap();
    graph.connect(mid.output(0), pass.input(0)).unwrap();
    graph.connect(pass.output(0), sink.input(0)).unwrap();
    assert!(graph.remove(mid));

    let mut unloaded = TestFactory::with(&["extra_source", "walk", "pass", "needs_extra"]);
    let mut unbuilt = Vec::new();
    let mut wires = Vec::new();
    undo_step(&mut graph, &mut unloaded, &mut unbuilt, &mut wires);
    assert_eq!(wires.len(), 3);

    // Rewire `pass.input(0)` to `alt` (live walk without `extra`). Now `pass` is no longer fed
    // by unbuilt `mid`, so neither `mid -> pass` nor `pass -> sink` should be kept on save.
    graph.connect(alt.output(0), pass.input(0)).unwrap();
    let mut saved = graph.save();
    saved.keep_unbuilt(&unbuilt, &wires);
    assert_eq!(
        saved.connections,
        vec![
            Connection::forward(src.output(0), mid.input(0)),
            Connection::forward(alt.output(0), pass.input(0)),
        ]
    );
}

#[test]
fn grouped_restart_then_replace_live_to_unloaded_skips_demoted_downstream() {
    let mut both = TestFactory::with(&["walk", "plugin_a", "plugin_b"]);
    let mut only_b = TestFactory::with(&["walk", "plugin_b"]);
    let mut graph = Graph::new();
    let walk = graph
        .add_described(desc("walk", vec![]), &mut both)
        .unwrap();
    let n = graph
        .add_described(desc("plugin_a", vec![1]), &mut both)
        .unwrap();
    graph.connect(walk.output(0), n.input(0)).unwrap();

    // Undo runs: [Replace(n, plugin_a) (demotes live n to unbuilt), Restart(walk, [walk, n])].
    graph.begin_group_with_label("Restart then swap");
    graph.restart(walk, &mut both).unwrap();
    graph
        .replace(n, desc("plugin_b", vec![2]), &mut both)
        .unwrap();
    graph.end_group();

    let mut unbuilt = Vec::new();
    let mut wires = Vec::new();
    assert_eq!(
        graph
            .undo_keeping_unbuilt(&mut only_b, &mut unbuilt, &mut wires)
            .unwrap()
            .label(),
        Some("Restart then swap")
    );
    assert_eq!(unbuilt.len(), 1);
    assert_eq!(unbuilt[0].node.id, n);
    assert_eq!(wires.len(), 1);
    assert!(graph.can_redo());

    redo_step(&mut graph, &mut only_b, &mut unbuilt, &mut wires);
    assert!(unbuilt.is_empty() && wires.is_empty());
    assert_eq!(graph.description(n), Some(&desc("plugin_b", vec![2])));
    assert_eq!(
        graph.connections(n),
        vec![Connection::forward(walk.output(0), n.input(0))]
    );
}

#[test]
fn keep_unbuilt_drops_unrelated_and_removed_path_mismatch_wires() {
    let mut loaded = TestFactory::with(&["walk", "plugin_a", "pass", "needs_extra"]);
    let mut graph = Graph::new();
    let mut add = |kind| {
        graph
            .add_described(desc(kind, vec![]), &mut loaded)
            .unwrap()
    };
    let (mid, dead, after_dead, sink_dead) = (
        add("plugin_a"),
        add("pass"),
        add("pass"),
        add("needs_extra"),
    );
    let (other_src, other_pass, other_sink) = (add("walk"), add("pass"), add("needs_extra"));
    graph
        .connect(other_src.output(0), other_pass.input(0))
        .unwrap();
    assert!(graph.remove(dead) && graph.remove(mid));

    let mut unloaded = TestFactory::with(&["walk", "pass", "needs_extra"]);
    let (mut unbuilt, mut wires) = (Vec::new(), Vec::new());
    undo_step(&mut graph, &mut unloaded, &mut unbuilt, &mut wires);
    assert_eq!(unbuilt.len(), 1);

    let mismatch = graph
        .connect(other_pass.output(0), other_sink.input(0))
        .unwrap_err();
    assert!(matches!(mismatch, ConnectError::Mismatch { .. }));
    let wire = |from: NodeId, to: NodeId, error| Unconnected {
        connection: Connection::forward(from.output(0), to.input(0)),
        error,
    };
    let no_out = |from: NodeId| ConnectError::NoSuchOutput {
        output: from.output(0),
    };
    let extra_wires = vec![
        // Unrelated live mismatch (not downstream of `mid`).
        wire(other_pass, other_sink, mismatch.clone()),
        // Path through removed node `dead` (`mid -> dead -> after_dead -> sink_dead`).
        wire(mid, dead, no_out(mid)),
        wire(dead, after_dead, no_out(dead)),
        wire(after_dead, sink_dead, mismatch),
    ];
    let mut saved = graph.save();
    saved.keep_unbuilt(&unbuilt, &extra_wires);
    assert_eq!(
        saved.connections,
        vec![Connection::forward(
            other_src.output(0),
            other_pass.input(0)
        )]
    );
}

#[test]
fn promotion_keeps_still_failing_mismatch_wire_in_unconnected() {
    let mut all = TestFactory::with(&["walk", "plugin_a", "plugin_b", "needs_extra"]);
    let mut graph = Graph::new();
    let walk = graph.add_described(desc("walk", vec![]), &mut all).unwrap();
    let n = graph
        .add_described(desc("plugin_b", vec![1]), &mut all)
        .unwrap();
    let sink = graph
        .add_described(desc("needs_extra", vec![]), &mut all)
        .unwrap();
    graph
        .replace(n, desc("plugin_a", vec![2]), &mut all)
        .unwrap();
    assert!(graph.remove(n));

    let mismatch = graph.connect(walk.output(0), sink.input(0)).unwrap_err();
    assert!(matches!(mismatch, ConnectError::Mismatch { .. }));
    let mut unloaded = TestFactory::with(&["walk", "plugin_b", "needs_extra"]);
    let mut unbuilt = Vec::new();
    let mut wires = vec![Unconnected {
        connection: Connection::forward(walk.output(0), sink.input(0)),
        error: mismatch,
    }];
    undo_step(&mut graph, &mut unloaded, &mut unbuilt, &mut wires);
    // Promoting `n` retries `walk -> sink`, which still mismatches and must stay in `wires`.
    undo_step(&mut graph, &mut unloaded, &mut unbuilt, &mut wires);
    assert!(unbuilt.is_empty());
    assert_eq!(wires.len(), 1);
    assert_eq!(
        wires[0].connection,
        Connection::forward(walk.output(0), sink.input(0))
    );
    assert!(matches!(wires[0].error, ConnectError::Mismatch { .. }));
}

fn removed_error() -> NodeError {
    NodeError {
        message: String::from("plugin removed"),
    }
}

/// `build_chain` with `first` and `second` unbuilt, with what they were unbuilt into.
struct UnbuiltChain {
    chain: Chain,
    unbuilt: Vec<Unbuilt>,
    unconnected: Vec<Unconnected>,
}

fn unbuild_chain() -> UnbuiltChain {
    let mut chain = build_chain();
    let mut unbuilt = Vec::new();
    let mut unconnected = Vec::new();
    for node in [chain.first, chain.second] {
        assert!(
            chain
                .graph
                .unbuild(node, removed_error(), &mut unbuilt, &mut unconnected),
            "{node:?} unbuilds"
        );
    }
    UnbuiltChain {
        chain,
        unbuilt,
        unconnected,
    }
}

#[test]
fn unbuild_keeps_nodes_out_of_history_and_in_the_save() {
    let history_before = build_chain().graph.save().history;
    let UnbuiltChain {
        chain:
            Chain {
                mut graph,
                chart,
                first,
                saved_before,
                ..
            },
        mut unbuilt,
        mut unconnected,
    } = unbuild_chain();
    assert!(graph.description(first).is_none(), "first not live");
    assert!(
        graph.owned_by(Owner::Chart(chart)).is_empty(),
        "no live owner"
    );
    assert!(graph.layer(b"node-1").is_none(), "layer moved out");
    assert_eq!(unbuilt[0].owner, Some(Owner::Chart(chart)), "owner kept");
    assert_eq!(unbuilt[0].error, removed_error(), "error kept");
    assert_eq!(unconnected.len(), 3, "all three wires kept");
    assert_eq!(graph.save().history, history_before, "history untouched");
    assert!(
        !graph.unbuild(first, removed_error(), &mut unbuilt, &mut unconnected),
        "an unbuilt node doesn't unbuild again"
    );
    let mut saved = graph.save();
    saved.keep_unbuilt(&unbuilt, &unconnected);
    assert_eq!(saved.nodes, saved_before.nodes, "save keeps the nodes");
    assert_eq!(saved.connections, saved_before.connections, "and wires");
    assert_eq!(saved.owners, saved_before.owners, "and owners");
    assert_eq!(saved.layers, saved_before.layers, "and layers");
}

#[test]
fn rebuild_unbuilt_puts_nodes_back_once_their_kind_loads() {
    let history_before = build_chain().graph.save().history;
    let UnbuiltChain {
        chain:
            Chain {
                mut graph,
                chart,
                walk,
                first,
                second,
                layer,
                ..
            },
        mut unbuilt,
        mut unconnected,
    } = unbuild_chain();
    let mut still_missing = TestFactory::with(&["walk", "pass"]);
    let rebuilt = graph.rebuild_unbuilt(
        "plugin_a",
        &mut still_missing,
        &mut unbuilt,
        &mut unconnected,
    );
    assert!(
        rebuilt.is_empty(),
        "nothing rebuilds while the plugin is missing"
    );
    assert_ne!(
        unbuilt[0].error,
        removed_error(),
        "the entry takes the new error"
    );

    let mut loaded = TestFactory::with(&["walk", "plugin_a", "pass"]);
    let rebuilt = graph.rebuild_unbuilt("plugin_a", &mut loaded, &mut unbuilt, &mut unconnected);
    assert_eq!(rebuilt, vec![first, second], "both rebuilt in id order");
    assert!(
        unbuilt.is_empty() && unconnected.is_empty(),
        "nothing left out"
    );
    assert_eq!(graph.description(first), Some(&desc("plugin_a", vec![1])));
    assert_eq!(graph.owner(first), Some(Owner::Chart(chart)), "owner back");
    assert_eq!(graph.layer(b"node-1"), Some(&layer), "layer back");
    assert_eq!(
        graph.connections(first),
        vec![
            Connection::forward(walk.output(0), first.input(0)),
            Connection::forward(first.output(0), second.input(0)),
        ],
        "wires back"
    );
    assert_eq!(graph.save().history, history_before, "history untouched");
}

#[test]
fn rebuild_unbuilt_only_touches_its_kind() {
    let Chain {
        mut graph,
        walk,
        first,
        ..
    } = build_chain();
    let mut unbuilt = Vec::new();
    let mut unconnected = Vec::new();
    assert!(graph.unbuild(walk, removed_error(), &mut unbuilt, &mut unconnected));
    assert!(graph.unbuild(first, removed_error(), &mut unbuilt, &mut unconnected));
    let mut loaded = TestFactory::with(&["walk", "plugin_a", "pass"]);
    let rebuilt = graph.rebuild_unbuilt("walk", &mut loaded, &mut unbuilt, &mut unconnected);
    assert_eq!(rebuilt, vec![walk], "only the walk rebuilds");
    assert_eq!(
        unbuilt
            .iter()
            .map(|entry| entry.node.id)
            .collect::<Vec<_>>(),
        vec![first],
        "first stays unbuilt"
    );
    assert!(
        unconnected
            .iter()
            .any(|wire| wire.connection == Connection::forward(walk.output(0), first.input(0))),
        "the wire into first waits for it"
    );
}

#[test]
fn undo_after_unbuild_edits_the_unbuilt_entry() {
    let Chain {
        mut graph, first, ..
    } = build_chain();
    let mut unbuilt = Vec::new();
    let mut unconnected = Vec::new();
    assert!(graph.unbuild(first, removed_error(), &mut unbuilt, &mut unconnected));
    // The latest step set first's layer, so undoing it removes the layer from the entry.
    let mut factory = TestFactory::with(&["walk", "pass"]);
    let _walked = graph
        .undo_keeping_unbuilt(&mut factory, &mut unbuilt, &mut unconnected)
        .unwrap();
    assert!(
        unbuilt[0].layers.is_empty(),
        "the undo took the layer off the unbuilt node"
    );
}

#[test]
fn a_failed_rebuild_updates_only_its_own_entry() {
    let Chain {
        mut graph,
        walk,
        first,
        ..
    } = build_chain();
    let mut unbuilt = Vec::new();
    let mut unconnected = Vec::new();
    assert!(graph.unbuild(walk, removed_error(), &mut unbuilt, &mut unconnected));
    assert!(graph.unbuild(first, removed_error(), &mut unbuilt, &mut unconnected));
    let mut without_plugin_a = TestFactory::with(&["walk", "pass"]);
    let rebuilt = graph.rebuild_unbuilt(
        "plugin_a",
        &mut without_plugin_a,
        &mut unbuilt,
        &mut unconnected,
    );
    assert!(rebuilt.is_empty());
    let error_of = |node| {
        unbuilt
            .iter()
            .find(|entry| entry.node.id == node)
            .map(|entry| entry.error.clone())
    };
    assert_eq!(
        error_of(walk),
        Some(removed_error()),
        "walk's entry is untouched"
    );
    assert_ne!(
        error_of(first),
        Some(removed_error()),
        "first's takes the new error"
    );
}

#[test]
fn a_live_node_the_caller_already_lists_doesnt_unbuild() {
    let Chain {
        mut graph, first, ..
    } = build_chain();
    let mut unbuilt = vec![Unbuilt {
        node: SavedNode {
            id: first,
            description: desc("plugin_a", vec![1]),
        },
        owner: None,
        layers: BTreeMap::new(),
        error: removed_error(),
    }];
    let mut unconnected = Vec::new();
    assert!(!graph.unbuild(first, removed_error(), &mut unbuilt, &mut unconnected));
    assert!(graph.description(first).is_some(), "first stays live");
    assert_eq!(unbuilt.len(), 1, "no second entry");
}
