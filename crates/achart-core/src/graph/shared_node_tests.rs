//! Tests of a chart, window or panel that goes while another chart still draws one of its nodes
//! (#958).

use alloc::vec;
use alloc::vec::Vec;

use super::chart_tests::{LEFT, RIGHT, edits, hourly};
use super::replay_tests::{RandomWalk, describe, factory};
use super::series_tests::on;
use super::{Connection, Graph, Node, NodeDescription, NodeError, NodeId, SavedGraph};
use crate::chart::{ChartId, Owner};
use crate::journal::HostEdit;
use crate::layer::{LayerScope, SettingsLayer};
use crate::series::Series;
use alloc::boxed::Box;

fn build(description: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    factory(RandomWalk::new(100.0))(description)
}

fn add(graph: &mut Graph, kind: &str, owner: Owner) -> NodeId {
    graph
        .add_described_owned(describe(kind), owner, &mut build)
        .unwrap()
}

/// Adds a series that reads `node`, owned by the first of `charts` and placed on all of them.
fn draw(graph: &mut Graph, node: NodeId, charts: &[ChartId]) {
    let series = Series {
        kind: "chart.line".into(),
        settings: Vec::new(),
        settings_version: None,
        inputs: vec![node.output(0)],
        owner: charts.first().copied().map(Owner::Chart),
        placements: charts.iter().map(|&chart| on(chart, 0)).collect(),
    };
    graph.add_series(series).unwrap();
}

/// A graph of a chart in each window of `windows`.
fn charts<const N: usize>(windows: [crate::WindowId; N]) -> (Graph, [ChartId; N]) {
    let mut graph = Graph::with_seed(5);
    graph.add_window(LEFT);
    graph.add_window(RIGHT);
    let charts = windows.map(|window| graph.add_chart(hourly("BTC", window)).unwrap());
    (graph, charts)
}

fn assert_as_before(graph: &Graph, before: &SavedGraph) {
    let now = SavedGraph {
        history: before.history.clone(),
        ..graph.save()
    };
    assert_eq!(&now, before);
}

#[test]
fn a_closed_charts_source_and_indicator_pass_to_the_chart_that_draws_them() {
    let (mut graph, [first, second]) = charts([LEFT, LEFT]);
    let source = add(&mut graph, "walk", Owner::Chart(first));
    let study = add(&mut graph, "jitter", Owner::Chart(first));
    let alone = add(&mut graph, "jitter", Owner::Chart(first));
    for node in [study, alone] {
        graph.connect(source.output(0), node.input(0)).unwrap();
    }
    draw(&mut graph, source, &[first]);
    draw(&mut graph, alone, &[first]);
    // The second chart draws the source through the indicator alone.
    draw(&mut graph, study, &[second]);
    let layer = |node| SettingsLayer {
        scope: LayerScope::Node(node),
        version: 1,
        values: vec![1],
    };
    for node in [study, alone] {
        let key = vec![u8::try_from(node.0).unwrap()];
        graph.set_layer(key, layer(node)).unwrap();
    }
    assert_eq!(graph.charts_drawing(source), [first, second]);
    assert_eq!(graph.charts_drawing(study), [second]);
    let mut fed = graph.fed_by(source);
    fed.sort_unstable();
    assert_eq!(fed, [study, alone]);
    assert_eq!(graph.fed_by(study), []);
    let before = graph.save();

    assert!(graph.remove_chart(first).is_some());
    let owned = graph.owned_by(Owner::Chart(second));
    assert_eq!(owned, [source, study]);
    assert!(!graph.exists(alone), "nothing else draws it");
    let wire = Connection::forward(source.output(0), study.input(0));
    assert_eq!(graph.connections(study), [wire]);
    let layers: Vec<LayerScope> = graph.layers().map(|(_, layer)| layer.scope).collect();
    assert_eq!(layers, [LayerScope::Node(study)], "it keeps its layer");

    // Saved in between, one undo still brings everything back.
    let mut graph = Graph::load(&graph.save(), &mut build).unwrap().graph;
    let after = graph.save();
    assert!(graph.undo(&mut build).unwrap().is_step());
    assert_as_before(&graph, &before);
    assert!(graph.redo(&mut build).unwrap().is_step());
    assert_as_before(&graph, &after);
    assert!(graph.remove_chart(second).is_some());
    assert_eq!(graph.descriptions().count(), 0, "the last chart takes them");
}

#[test]
fn the_first_chart_in_the_windows_order_gets_the_node() {
    let (mut graph, [right, left, late, owner]) = charts([RIGHT, LEFT, LEFT, RIGHT]);
    let source = add(&mut graph, "walk", Owner::Chart(owner));
    draw(&mut graph, source, &[late, right, left]);
    draw(&mut graph, source, &[owner, left]);
    assert_eq!(graph.charts_drawing(source), [left, late, right, owner]);
    assert!(graph.remove_chart(owner).is_some());
    assert_eq!(graph.owner(source), Some(Owner::Chart(left)));
}

#[test]
fn a_node_that_feeds_another_charts_node_but_is_drawn_nowhere_goes_with_its_chart() {
    let (mut graph, [first, second]) = charts([LEFT, LEFT]);
    let source = add(&mut graph, "walk", Owner::Chart(first));
    let reader = add(&mut graph, "jitter", Owner::Chart(second));
    graph.connect(source.output(0), reader.input(0)).unwrap();
    draw(&mut graph, reader, &[]);
    assert_eq!(graph.charts_drawing(source), []);
    assert!(graph.remove_chart(first).is_some());
    assert_eq!(graph.owner(source), None);
    assert!(!graph.exists(source));
    assert!(graph.exists(reader));
}

#[test]
fn a_closed_windows_source_passes_only_to_a_chart_that_stays() {
    let (mut graph, [first, second, other]) = charts([LEFT, LEFT, RIGHT]);
    let [shared, theirs] = [(); 2].map(|()| add(&mut graph, "walk", Owner::Chart(first)));
    draw(&mut graph, theirs, &[first]);
    draw(&mut graph, theirs, &[second]);
    draw(&mut graph, shared, &[other, second]);
    let before = graph.save();
    edits(&mut graph);
    assert!(graph.remove_window(LEFT));
    assert_eq!(graph.owner(shared), Some(Owner::Chart(other)));
    assert!(!graph.exists(theirs), "both charts that drew it closed");
    let owners: Vec<HostEdit> = edits(&mut graph)
        .into_iter()
        .filter(|edit| matches!(edit, HostEdit::SetOwner { node, .. } if *node == shared))
        .collect();
    let passed = HostEdit::SetOwner {
        node: shared,
        owner: Some(Owner::Chart(other)),
    };
    assert_eq!(owners, [passed], "straight to the chart that stays");
    assert!(graph.undo(&mut build).unwrap().is_step());
    assert_as_before(&graph, &before);
}

#[test]
fn a_panels_source_that_a_chart_draws_passes_to_the_chart() {
    let (mut graph, [chart]) = charts([RIGHT]);
    let panel = add(&mut graph, "walk", Owner::Window(LEFT));
    let source = add(&mut graph, "walk", Owner::Node(panel));
    draw(&mut graph, source, &[chart]);
    assert!(graph.remove(panel));
    assert_eq!(graph.owner(source), Some(Owner::Chart(chart)));
}

#[test]
fn a_source_doesnt_pass_to_a_chart_that_drew_it_through_the_removed_node() {
    let (mut graph, [first, second]) = charts([LEFT, RIGHT]);
    let owner = add(&mut graph, "jitter", Owner::Chart(first));
    let source = add(&mut graph, "walk", Owner::Node(owner));
    graph.connect(source.output(0), owner.input(0)).unwrap();
    draw(&mut graph, owner, &[first]);
    draw(&mut graph, source, &[second]);
    assert_eq!(graph.charts_drawing(source), [first, second]);
    assert!(graph.remove(owner));
    assert_eq!(graph.owner(source), Some(Owner::Chart(second)));
}

#[test]
fn a_windows_own_node_passes_to_a_chart_in_another_window() {
    let (mut graph, [other]) = charts([RIGHT]);
    let [drawn, alone] = [(); 2].map(|()| add(&mut graph, "walk", Owner::Window(LEFT)));
    draw(&mut graph, drawn, &[other]);
    assert!(graph.remove_window(LEFT));
    assert_eq!(graph.owner(drawn), Some(Owner::Chart(other)));
    assert!(!graph.exists(alone));
}
