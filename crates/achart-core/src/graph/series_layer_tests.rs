//! Tests of the settings layers scoped to a series: which scopes a series resolves from, the
//! removes that take its layers, undo and redo, replays and saves (ADR 0062, ADR 0065).

use super::chart_tests::{LEFT, RIGHT, assert_refused, edits, hourly, redo, undo};
use super::replay_tests::{RandomWalk, factory, replay_all};
use super::{Graph, LoadError, SavedEdit, SavedGraph, SavedHistory, SavedStep};
use crate::chart::{ChartId, Owner};
use crate::journal::HostEdit;
use crate::layer::{LayerError, LayerScope, SettingsLayer};
use crate::series::{Series, SeriesId};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

const BTC: ChartId = ChartId(0);

/// A layer scoped to series `id`, holding `values`.
fn series_layer(id: SeriesId, values: &[u8]) -> SettingsLayer {
    SettingsLayer {
        scope: LayerScope::Series(id),
        version: 1,
        values: values.to_vec(),
    }
}

/// A series of no inputs owned by `owner`.
fn owned(owner: Option<Owner>) -> Series {
    Series {
        settings_version: None,
        kind: "chart.line".to_owned(),
        settings: Vec::new(),
        inputs: Vec::new(),
        owner,
        placements: Vec::new(),
    }
}

/// A graph with windows `LEFT` and `RIGHT` and BTC as chart 0 in `LEFT`, and series 0 owned by
/// BTC with layers `a` and `b`, series 1 owned by `RIGHT` and series 2 with no owner.
fn layered() -> Graph {
    let mut graph = Graph::with_seed(4);
    assert!(graph.add_window(LEFT));
    assert!(graph.add_window(RIGHT));
    assert_eq!(graph.add_chart(hourly("BTC", LEFT)), Ok(BTC));
    for owner in [Some(Owner::Chart(BTC)), Some(Owner::Window(RIGHT)), None] {
        graph.add_series(owned(owner)).unwrap();
    }
    for name in [b"a", b"b"] {
        let layer = series_layer(SeriesId(0), name);
        graph.set_layer(name.to_vec(), layer).unwrap();
    }
    graph
}

/// Each layer's key and scope, in order of key.
fn layers(graph: &Graph) -> Vec<(Vec<u8>, LayerScope)> {
    graph
        .layers()
        .map(|(key, layer)| (key.to_vec(), layer.scope))
        .collect()
}

#[test]
fn a_series_resolves_from_its_own_layer_then_its_owners() {
    let graph = layered();
    let cases = [
        (
            "a chart's series",
            SeriesId(0),
            vec![
                LayerScope::Series(SeriesId(0)),
                LayerScope::Chart(BTC),
                LayerScope::Window(LEFT),
                LayerScope::Workspace,
            ],
        ),
        (
            "a window's series",
            SeriesId(1),
            vec![
                LayerScope::Series(SeriesId(1)),
                LayerScope::Window(RIGHT),
                LayerScope::Workspace,
            ],
        ),
        (
            "a series with no owner",
            SeriesId(2),
            vec![LayerScope::Series(SeriesId(2)), LayerScope::Workspace],
        ),
    ];
    for (case, id, scopes) in cases {
        assert_eq!(graph.series_layer_scopes(id), Some(scopes), "{case}");
    }
    assert_eq!(
        graph.series_layer_scopes(SeriesId(5)),
        None,
        "no such series"
    );
}

#[test]
fn a_series_layer_needs_its_series() {
    let mut graph = layered();
    let missing = SeriesId(5);
    assert_eq!(
        graph.set_layer(b"x".to_vec(), series_layer(missing, b"")),
        Err(LayerError::NoSuchScope(LayerScope::Series(missing)))
    );
    assert_eq!(graph.layer(b"x"), None);
    assert_eq!(LayerScope::Series(missing).to_string(), "series 5");
}

#[test]
fn removing_a_series_takes_its_layers_in_the_same_step() {
    let mut graph = layered();
    edits(&mut graph);
    assert!(graph.remove_series(SeriesId(0)).is_some());
    assert_eq!(
        edits(&mut graph),
        vec![
            HostEdit::BeginGroup { label: None },
            HostEdit::RemoveLayer { key: b"a".to_vec() },
            HostEdit::RemoveLayer { key: b"b".to_vec() },
            HostEdit::RemoveSeries { id: SeriesId(0) },
            HostEdit::EndGroup,
        ]
    );
    assert_eq!(layers(&graph), vec![]);
    undo(&mut graph);
    assert_eq!(
        layers(&graph),
        layers(&layered()),
        "one undo puts the layers back"
    );
    assert_eq!(
        graph
            .series_in_order()
            .map(|(id, _)| id.0)
            .collect::<Vec<_>>(),
        vec![0, 1, 2],
        "and the series in its place"
    );
    redo(&mut graph);
    assert_eq!(layers(&graph), vec![], "redo");
    assert_eq!(graph.series(SeriesId(0)), None, "redo");
}

#[test]
fn removing_a_chart_takes_the_layers_of_the_series_it_owns() {
    let mut graph = layered();
    let before = layers(&graph);
    assert!(graph.remove_chart(BTC).is_some());
    assert_eq!(layers(&graph), vec![]);
    assert_eq!(graph.series(SeriesId(0)), None);
    undo(&mut graph);
    assert_eq!(layers(&graph), before, "one undo puts the layers back");
    assert_eq!(
        graph.series(SeriesId(0)),
        Some(&owned(Some(Owner::Chart(BTC))))
    );
}

#[test]
fn a_replay_repeats_the_cascade_and_refuses_a_remove_that_leaves_layers() {
    let mut graph = layered();
    graph.remove_window(LEFT);
    undo(&mut graph);
    edits(&mut graph);
    let (replayed, results) = replay_all(&graph, RandomWalk::new(1.0));
    assert_eq!(results, vec![Ok(())]);
    assert_eq!(replayed.save(), graph.save());
    assert_refused(
        "a remove of a series a layer is scoped to",
        vec![
            HostEdit::AddSeries {
                id: SeriesId(0),
                at: 0,
                series: Box::new(owned(None)),
            },
            HostEdit::SetLayer {
                key: b"a".to_vec(),
                layer: series_layer(SeriesId(0), b""),
            },
            HostEdit::RemoveSeries { id: SeriesId(0) },
        ],
    );
}

#[test]
fn a_save_keeps_the_series_layers() {
    let graph = layered();
    let saved = graph.save();
    let mut loaded = Graph::load(&saved, &mut factory(RandomWalk::new(1.0))).unwrap();
    assert!(loaded.history_dropped.is_none());
    assert_eq!(layers(&loaded.graph), layers(&graph));
    assert_eq!(loaded.graph.save(), saved, "the same save");
    loaded.graph.remove_series(SeriesId(0));
    assert_eq!(
        layers(&loaded.graph),
        vec![],
        "a loaded series takes its layers"
    );
}

#[test]
fn a_load_refuses_a_layer_of_a_series_not_saved() {
    let mut saved = layered().save();
    let scope = LayerScope::Series(SeriesId(9));
    saved
        .layers
        .insert(b"x".to_vec(), series_layer(SeriesId(9), b""));
    assert_eq!(
        Graph::load(&saved, &mut factory(RandomWalk::new(1.0))).unwrap_err(),
        LoadError::NoSuchScope { scope }
    );
}

#[test]
fn a_load_keeps_a_history_only_if_its_series_layers_fit() {
    let keeps = |step: Vec<SavedEdit>| {
        let saved = SavedGraph {
            history: SavedHistory {
                undo: vec![SavedStep {
                    edits: step,
                    label: None,
                }],
                redo: Vec::new(),
            },
            ..layered().save()
        };
        Graph::load(&saved, &mut factory(RandomWalk::new(1.0)))
            .unwrap()
            .history_dropped
            .is_none()
    };
    let set = |id: u64| SavedEdit::SetLayer {
        key: b"x".to_vec(),
        layer: series_layer(SeriesId(id), b""),
    };
    assert!(keeps(vec![set(2)]), "a series it has");
    assert!(!keeps(vec![set(7)]), "a series it doesn't have");
    assert!(
        !keeps(vec![SavedEdit::RemoveSeries { id: SeriesId(2) }, set(2)]),
        "a series the edit before removed"
    );
}
