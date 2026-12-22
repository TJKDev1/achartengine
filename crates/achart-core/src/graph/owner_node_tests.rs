//! Tests of nodes that own nodes, as a panel owns its sources, and of going on with the step
//! that opened or closed one (ADR 0098, #865).

use super::chart_tests::{LEFT, RIGHT, edits, hourly};
use super::replay_tests::{RandomWalk, bars_schema, describe, factory};
use super::{
    Connection, Context, Graph, Input, LoadError, Node, NodeError, NodeId, SavedEdit, SavedGraph,
    Unbuilt, Unconnected,
};
use crate::change::Change;
use crate::chart::{ChartId, Owner, OwnerError};
use crate::description::NodeDescription;
use crate::journal::HostEdit;
use crate::layer::{LayerScope, SettingsLayer};
use crate::schema::Schema;
use crate::series::{Series, SeriesError};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

/// A panel that reads up to three sources.
#[derive(Debug)]
struct Panel;

impl Node for Panel {
    fn inputs(&self) -> Vec<Schema> {
        vec![bars_schema(); 3]
    }
    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(Vec::new())
    }
}

/// Builds panels, `walk` sources and `jitter`, which reads one source and feeds one.
fn build(description: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    if description.kind == "panel" {
        return Ok(Box::new(Panel));
    }
    factory(RandomWalk::new(100.0))(description)
}

fn add(graph: &mut Graph, kind: &str, owner: Owner) -> NodeId {
    graph
        .add_described_owned(describe(kind), owner, &mut build)
        .unwrap()
}

fn wire(graph: &mut Graph, from: NodeId, to: NodeId, port: usize) {
    graph
        .connect_feedback(from.output(0), to.input(port))
        .unwrap();
}

fn undo(graph: &mut Graph) {
    assert!(graph.undo(&mut build).unwrap().is_step());
}

fn redo(graph: &mut Graph) {
    assert!(graph.redo(&mut build).unwrap().is_step());
}

/// The live nodes, each with its owner.
fn owners(graph: &Graph) -> Vec<(usize, Option<Owner>)> {
    graph
        .descriptions()
        .map(|(node, _)| (node.0, graph.owner(node)))
        .collect()
}

/// Panel 0 in `LEFT` with sources 1 and 2, each wired to it. The panel has a settings layer.
fn panel() -> (Graph, NodeId) {
    let mut graph = Graph::with_seed(5);
    graph.add_window(LEFT);
    graph.add_window(RIGHT);
    let panel = add(&mut graph, "panel", Owner::Window(LEFT));
    for port in 0..2 {
        let source = add(&mut graph, "walk", Owner::Node(panel));
        wire(&mut graph, source, panel, port);
    }
    let layer = SettingsLayer {
        scope: LayerScope::Node(panel),
        version: 1,
        values: vec![1],
    };
    graph.set_layer(b"panel".to_vec(), layer).unwrap();
    (graph, panel)
}

/// Whether `graph` holds what `before` did, apart from the history.
fn assert_as_before(graph: &Graph, before: &SavedGraph, case: &str) {
    let now = SavedGraph {
        history: before.history.clone(),
        ..graph.save()
    };
    assert_eq!(&now, before, "{case}");
}

#[test]
fn removing_a_panel_takes_its_sources_in_one_undo_step() {
    let (mut graph, panel) = panel();
    let before = graph.save();
    assert_eq!(graph.owned_by(Owner::Node(panel)), [NodeId(1), NodeId(2)]);
    assert!(graph.remove(panel));
    assert_eq!(owners(&graph), []);
    undo(&mut graph);
    assert_as_before(&graph, &before, "undone");
    redo(&mut graph);
    assert_eq!(owners(&graph), [], "redone");
    undo(&mut graph);
    assert!(graph.remove_window(LEFT), "a window takes them too");
    assert_eq!(owners(&graph), []);
    undo(&mut graph);
    assert_as_before(&graph, &before, "the window undone");
}

#[test]
fn a_source_can_go_by_itself_and_every_step_undoes_in_order() {
    let (mut graph, panel) = panel();
    let before = graph.save();
    assert!(graph.remove(NodeId(1)));
    assert_eq!(graph.owned_by(Owner::Node(panel)), [NodeId(2)]);
    assert!(graph.remove(panel));
    undo(&mut graph);
    assert_eq!(graph.owned_by(Owner::Node(panel)), [NodeId(2)]);
    undo(&mut graph);
    assert_as_before(&graph, &before, "both undone");
    // Down to the graph before the panel, and back.
    while graph.can_undo() {
        undo(&mut graph);
    }
    assert_eq!(owners(&graph), []);
    let mut made = 0;
    while graph.can_redo() {
        redo(&mut graph);
        made += 1;
    }
    assert!(made > 3);
    assert_eq!(owners(&graph), [], "the last step closed the panel");
}

#[test]
fn a_source_something_else_reads_passes_to_the_reader() {
    let (mut graph, first) = panel();
    let second = add(&mut graph, "panel", Owner::Window(RIGHT));
    wire(&mut graph, NodeId(1), second, 0);
    let before = graph.save();
    assert!(graph.remove(first));
    assert_eq!(
        owners(&graph),
        [
            (1, Some(Owner::Node(second))),
            (3, Some(Owner::Window(RIGHT)))
        ],
        "the source only the first read is gone"
    );
    assert_eq!(graph.connections(second).len(), 1, "still wired");
    undo(&mut graph);
    assert_as_before(&graph, &before, "undone");
    redo(&mut graph);
    assert!(graph.remove(second));
    assert_eq!(owners(&graph), [], "the last reader takes it along");
}

#[test]
fn a_reader_that_a_node_owns_passes_the_source_to_that_node() {
    let (mut graph, first) = panel();
    let second = add(&mut graph, "panel", Owner::Window(RIGHT));
    let study = add(&mut graph, "jitter", Owner::Node(second));
    graph.connect(NodeId(1).output(0), study.input(0)).unwrap();
    assert!(graph.remove(first));
    assert_eq!(graph.owned_by(Owner::Node(second)), [NodeId(1), study]);
}

#[test]
fn a_source_stays_for_a_fellow_that_stays_and_goes_with_one_that_goes() {
    for shared in [true, false] {
        let mut graph = Graph::with_seed(5);
        graph.add_window(LEFT);
        let first = add(&mut graph, "panel", Owner::Window(LEFT));
        let source = add(&mut graph, "walk", Owner::Node(first));
        let study = add(&mut graph, "jitter", Owner::Node(first));
        graph.connect(source.output(0), study.input(0)).unwrap();
        wire(&mut graph, study, first, 0);
        let second = add(&mut graph, "panel", Owner::Window(LEFT));
        if shared {
            wire(&mut graph, study, second, 0);
        }
        assert!(graph.remove(first));
        let left = if shared { vec![source, study] } else { vec![] };
        assert_eq!(
            graph.owned_by(Owner::Node(second)),
            left,
            "shared: {shared}"
        );
        assert_eq!(owners(&graph).len(), left.len() + 1, "shared: {shared}");
    }
}

fn line(node: NodeId, chart: ChartId) -> Series {
    Series {
        settings_version: None,
        kind: "chart.line".to_owned(),
        settings: Vec::new(),
        inputs: vec![node.output(0)],
        owner: Some(Owner::Chart(chart)),
        placements: Vec::new(),
    }
}

#[test]
fn a_source_a_series_reads_stays_with_no_owner() {
    let (mut graph, panel) = panel();
    let chart = graph.add_chart(hourly("BTC", RIGHT)).unwrap();
    // Source 2 reaches the series through a study of the panel's.
    let study = add(&mut graph, "jitter", Owner::Node(panel));
    graph.connect(NodeId(2).output(0), study.input(0)).unwrap();
    graph.add_series(line(study, chart)).unwrap();
    let before = graph.save();
    assert!(graph.remove(panel));
    assert_eq!(owners(&graph), [(2, None), (3, None)]);
    undo(&mut graph);
    assert_as_before(&graph, &before, "undone");
}

#[test]
fn owners_nest_one_level_and_a_series_has_no_node_for_one() {
    let (mut graph, panel) = panel();
    let source = NodeId(1);
    let by = |node| Some(Owner::Node(node));
    let other = add(&mut graph, "panel", Owner::Window(RIGHT));
    let before = graph.save();
    let nested = |node| Err(OwnerError::Nested(node));
    assert_eq!(graph.set_owner(other, by(source)), nested(source));
    assert_eq!(graph.set_owner(panel, by(other)), nested(panel));
    assert_eq!(graph.set_owner(other, by(other)), nested(other));
    let missing = Owner::Node(NodeId(9));
    assert_eq!(
        graph.set_owner(other, Some(missing)),
        Err(OwnerError::NoSuchOwner(missing))
    );
    let refused = graph.add_owned(Box::new(Panel), describe("panel"), Owner::Node(source));
    assert_eq!(refused, nested(source).map(|()| NodeId(0)));
    let chart = graph.add_chart(hourly("BTC", RIGHT)).unwrap();
    let series = Series {
        owner: by(panel),
        ..line(source, chart)
    };
    assert_eq!(
        graph.add_series(series),
        Err(SeriesError::NoSuchOwner(Owner::Node(panel)))
    );
    undo(&mut graph);
    assert_as_before(&graph, &before, "nothing changed");
    assert_eq!(graph.set_owner(source, by(other)), Ok(()), "one that fits");
    assert_eq!(
        OwnerError::Nested(source).to_string(),
        "node 1 can't own a node while a node owns it"
    );
    assert!(graph.remove(source));
    assert_eq!(
        graph.set_owner(other, by(source)),
        Err(OwnerError::NoSuchOwner(Owner::Node(source))),
        "a removed node owns nothing"
    );
}

#[test]
fn a_load_keeps_the_owners_and_their_undo_and_refuses_nested_ones() {
    let (mut graph, panel) = panel();
    assert!(graph.remove(panel));
    undo(&mut graph);
    let saved = graph.save();
    let mut loaded = Graph::load(&saved, &mut build).unwrap();
    assert_eq!(loaded.history_dropped, None);
    assert_eq!(loaded.graph.save(), saved);
    redo(&mut loaded.graph);
    assert_eq!(owners(&loaded.graph), []);
    undo(&mut loaded.graph);
    assert_as_before(&loaded.graph, &saved, "undone after the load");

    let refused = |edit: &dyn Fn(&mut SavedGraph)| {
        let mut bad = saved.clone();
        edit(&mut bad);
        Graph::load(&bad, &mut build).unwrap_err()
    };
    let nested = refused(&|bad| {
        bad.owners.insert(NodeId(2), Owner::Node(NodeId(1)));
    });
    assert_eq!(nested, LoadError::NestedOwner { node: NodeId(2) });
    assert_eq!(
        nested.to_string(),
        "node 2 is owned by a node that a node owns"
    );
    let itself = refused(&|bad| {
        bad.owners.insert(panel, Owner::Node(panel));
    });
    assert!(matches!(itself, LoadError::NestedOwner { .. }));
    let gone = refused(&|bad| {
        bad.owners.insert(NodeId(2), Owner::Node(NodeId(9)));
    });
    assert!(matches!(gone, LoadError::NoSuchOwner { .. }));
    let series = refused(&|bad| {
        bad.series.push(super::SavedSeries {
            id: crate::series::SeriesId(0),
            series: Series {
                owner: Some(Owner::Node(panel)),
                ..line(NodeId(1), ChartId(0))
            },
        });
    });
    assert!(matches!(series, LoadError::NoSuchSeriesOwner { .. }));
}

fn removed() -> NodeError {
    NodeError {
        message: "removed".to_owned(),
    }
}

/// Saves `graph` with what the host keeps for it.
fn save_with(graph: &Graph, unbuilt: &[Unbuilt], unconnected: &[Unconnected]) -> SavedGraph {
    let mut saved = graph.save();
    saved.keep_unbuilt(unbuilt, unconnected);
    saved
}

#[test]
fn sources_keep_a_panel_whose_plugin_goes_and_comes_back() {
    let (mut graph, panel) = panel();
    let before = graph.save();
    let (mut unbuilt, mut wires) = (Vec::new(), Vec::new());
    assert!(graph.unbuild(panel, removed(), &mut unbuilt, &mut wires));
    assert_eq!(graph.owner(NodeId(1)), Some(Owner::Node(panel)));
    let saved = save_with(&graph, &unbuilt, &wires);
    assert_eq!(saved, before, "a save keeps both");

    // Opened without the plugin, too.
    let mut without = |description: &NodeDescription| {
        if description.kind == "panel" {
            return Err(removed());
        }
        build(description)
    };
    let loaded = Graph::load(&saved, &mut without).unwrap();
    let again = save_with(&loaded.graph, &loaded.unbuilt, &loaded.unconnected);
    assert_eq!(again.owners, before.owners);

    let rebuilt = graph.rebuild_unbuilt("panel", &mut build, &mut unbuilt, &mut wires);
    assert_eq!(rebuilt, [panel]);
    assert_as_before(&graph, &before, "the plugin is back");
    assert!(graph.remove(panel));
    assert_eq!(owners(&graph), []);
}

#[test]
fn an_unbuilt_source_goes_with_its_panel_and_an_unbuilt_panel_with_its_window() {
    let (mut graph, panel) = panel();
    // The panel has the higher id than the source it gets, and both are unbuilt.
    let late = add(&mut graph, "panel", Owner::Window(LEFT));
    graph.set_owner(NodeId(2), Some(Owner::Node(late))).unwrap();
    let before = graph.save();
    let (mut unbuilt, mut wires) = (Vec::new(), Vec::new());
    for node in [NodeId(1), NodeId(2), late] {
        assert!(graph.unbuild(node, removed(), &mut unbuilt, &mut wires));
    }
    let saved = save_with(&graph, &unbuilt, &wires);
    assert_eq!(saved.owners, before.owners, "owners in any order of id");
    assert_eq!(saved.nodes, before.nodes);

    assert!(graph.remove(panel));
    let saved = save_with(&graph, &unbuilt, &wires);
    let ids: Vec<usize> = saved.nodes.iter().map(|node| node.id.0).collect();
    assert_eq!(ids, [2, late.0], "the panel's unbuilt source went with it");
    assert!(Graph::load(&saved, &mut build).is_ok());

    // A built source whose unbuilt panel went with the window stays in the save, unowned.
    let source = add(&mut graph, "walk", Owner::Window(RIGHT));
    graph.put_owner(source, Some(Owner::Node(late)));
    assert!(graph.remove_window(LEFT));
    let saved = save_with(&graph, &unbuilt, &wires);
    let ids: Vec<usize> = saved.nodes.iter().map(|node| node.id.0).collect();
    assert_eq!(ids, [source.0]);
    assert!(saved.owners.is_empty());
    assert!(Graph::load(&saved, &mut build).is_ok());
}

#[test]
fn later_edits_join_the_step_that_opened_or_closed_a_panel() {
    let (mut graph, panel) = panel();
    let before = graph.save();
    assert!(graph.remove(panel));
    let label = "watchlist".to_owned();
    let app = |byte| crate::AppEdit {
        apply: vec![byte],
        take_back: vec![byte],
    };
    assert!(graph.reopen_step(panel));
    graph.app_edit(app(1));
    graph.end_group();
    let undone = graph.undo(&mut build).unwrap();
    assert_eq!(
        undone,
        crate::Walked::Step {
            app_edits: vec![vec![1]],
            label: None
        }
    );
    assert_as_before(&graph, &before, "one undo took back both");
    assert!(!graph.reopen_step(panel), "the step was undone");
    redo(&mut graph);
    undo(&mut graph);

    graph.begin_group_with_label(label.clone());
    let opened = add(&mut graph, "panel", Owner::Window(RIGHT));
    assert!(!graph.reopen_step(opened), "its group is still open");
    graph.end_group();
    let steps = graph.save().history.undo.len();
    assert!(graph.reopen_step(opened));
    assert!(!graph.reopen_step(opened), "it is open");
    let source = add(&mut graph, "walk", Owner::Node(opened));
    graph.end_group();
    let history = graph.save().history;
    assert_eq!(history.undo.len(), steps);
    assert_eq!(history.undo.last().unwrap().label, Some(label.clone()));
    assert!(!graph.reopen_step(NodeId(1)), "another node's step");

    // An abandon takes back only what was added.
    assert!(graph.reopen_step(opened));
    graph.app_edit(app(2));
    graph.set_owner(source, None).unwrap();
    let _taken = graph.abandon_group(&mut build).unwrap();
    assert_eq!(graph.owner(source), Some(Owner::Node(opened)));
    assert_eq!(graph.save().history.undo.len(), steps);
    undo(&mut graph);
    assert_as_before(&graph, &before, "the panel and its source");
}

#[test]
fn a_replay_ends_with_the_same_owners_and_history() {
    let (mut graph, first) = panel();
    let second = add(&mut graph, "panel", Owner::Window(RIGHT));
    wire(&mut graph, NodeId(1), second, 0);
    assert!(graph.remove(first));
    assert!(graph.reopen_step(first));
    add(&mut graph, "walk", Owner::Node(second));
    graph.end_group();
    undo(&mut graph);
    redo(&mut graph);
    let made = edits(&mut graph);
    let reopened = HostEdit::ReopenStep { node: first };
    assert!(made.contains(&reopened), "{made:?}");
    assert_eq!(
        reopened.to_string(),
        "go on with the step that added or removed node 0"
    );
    let mut replayed = Graph::with_seed(5);
    for step in &graph.journal().steps {
        replayed.replay(step, &mut build).unwrap();
    }
    assert_eq!(replayed.save(), graph.save());
}

#[test]
fn a_repair_that_gives_a_panel_a_source_drops_the_step_that_added_the_panel() {
    let mut graph = Graph::with_seed(5);
    graph.add_window(LEFT);
    let panel = add(&mut graph, "panel", Owner::Window(LEFT));
    graph.add_window(RIGHT);
    let saved = graph.save();
    let mut graph = Graph::load(&saved, &mut build).unwrap().graph;
    graph.begin_repair().unwrap();
    assert!(!graph.reopen_step(panel), "a repair is open");
    add(&mut graph, "walk", Owner::Node(panel));
    graph.end_repair();
    let kept = graph.save().history.undo;
    assert_eq!(kept.len(), 1, "undoing the add would leave the source");
    assert!(matches!(kept[0].edits[..], [SavedEdit::RemoveWindow { id }] if id == RIGHT));
}

#[test]
fn a_connection_kept_for_the_reader_survives_a_save() {
    let (mut graph, first) = panel();
    let second = add(&mut graph, "panel", Owner::Window(RIGHT));
    wire(&mut graph, NodeId(1), second, 0);
    assert!(graph.remove(first));
    let loaded = Graph::load(&graph.save(), &mut build).unwrap();
    assert_eq!(
        loaded.graph.connections(second),
        [Connection::feedback(NodeId(1).output(0), second.input(0))]
    );
    assert_eq!(loaded.graph.owned_by(Owner::Node(second)), [NodeId(1)]);
}
