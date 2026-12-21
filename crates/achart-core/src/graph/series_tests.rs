//! Tests of the series the graph keeps: their edits, undo and redo, the removal of a chart or a
//! window, replays and saves (ADR 0065, #285). The changes queued for them are tested in
//! `series_queue_tests`.

use super::chart_tests::{LEFT, RIGHT, assert_refused, edits, hourly, redo, undo};
use super::replay_tests::{RandomWalk, describe, factory, replay_all};
use super::{
    Graph, LoadError, Missing, NodeId, SavedEdit, SavedGraph, SavedHistory, SavedSeries, SavedStep,
    Unplaced,
};
use crate::Timestamp;
use crate::chart::{ChartId, Owner, WindowId};
use crate::journal::HostEdit;
use crate::series::{AxisId, MAX_SERIES_ID, PaneId, Placement, Series, SeriesError, SeriesId};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

pub(super) const BTC: ChartId = ChartId(0);
pub(super) const ETH: ChartId = ChartId(1);

/// A graph with windows `LEFT` and `RIGHT`, BTC as chart 0 in `LEFT`, ETH as chart 1 in
/// `RIGHT`, and a walk as node 0.
pub(super) fn two_charts() -> Graph {
    let mut graph = Graph::with_seed(3);
    assert!(graph.add_window(LEFT));
    assert!(graph.add_window(RIGHT));
    assert_eq!(graph.add_chart(hourly("BTC", LEFT)), Ok(BTC));
    assert_eq!(graph.add_chart(hourly("ETH", RIGHT)), Ok(ETH));
    graph
        .add_described(describe("walk"), &mut factory(RandomWalk::new(100.0)))
        .unwrap();
    graph
}

/// Pane `pane` of `chart`, on axis 0.
pub(super) fn on(chart: ChartId, pane: u64) -> Placement {
    Placement {
        chart,
        pane: PaneId(pane),
        axis: AxisId(0),
    }
}

/// A line of `settings` reading node 0, owned by `owner` and placed at `placements`.
pub(super) fn line(settings: u8, owner: Option<Owner>, placements: &[Placement]) -> Series {
    Series {
        settings_version: None,
        kind: "chart.line".to_owned(),
        settings: vec![settings],
        inputs: vec![NodeId(0).output(0)],
        owner,
        placements: placements.to_vec(),
    }
}

/// Each series' id and settings byte, in the graph's order.
fn order(graph: &Graph) -> Vec<(u64, u8)> {
    graph
        .series_in_order()
        .map(|(id, series)| (id.0, series.settings.first().copied().unwrap_or(0)))
        .collect()
}

/// [`two_charts`] with series 0 owned by BTC and shown on it, series 1 owned by ETH and shown
/// on BTC and ETH, series 2 owned by `LEFT` and shown on BTC, and series 3 with no owner shown
/// on ETH.
pub(super) fn four_series() -> Graph {
    let mut graph = two_charts();
    let adds = [
        line(0, Some(Owner::Chart(BTC)), &[on(BTC, 0)]),
        line(1, Some(Owner::Chart(ETH)), &[on(BTC, 1), on(ETH, 0)]),
        line(2, Some(Owner::Window(LEFT)), &[on(BTC, 0)]),
        line(3, None, &[on(ETH, 1)]),
    ];
    for (expected, series) in adds.into_iter().enumerate() {
        let id = graph.add_series(series).unwrap();
        assert_eq!(id, SeriesId(expected as u64), "ids count up from 0");
    }
    graph
}

#[test]
fn an_add_is_journaled_at_the_end_of_the_order() {
    let mut graph = two_charts();
    edits(&mut graph);
    let first = graph.add_series(line(7, None, &[on(BTC, 0)])).unwrap();
    let second = graph.add_series(line(8, None, &[])).unwrap();
    assert_eq!((first, second), (SeriesId(0), SeriesId(1)));
    assert_eq!(
        edits(&mut graph),
        vec![
            HostEdit::AddSeries {
                id: first,
                at: 0,
                series: Box::new(line(7, None, &[on(BTC, 0)])),
            },
            HostEdit::AddSeries {
                id: second,
                at: 1,
                series: Box::new(line(8, None, &[])),
            },
        ]
    );
    assert_eq!(order(&graph), vec![(0, 7), (1, 8)]);
    assert_eq!(graph.series(first), Some(&line(7, None, &[on(BTC, 0)])));
    assert_eq!(graph.series(SeriesId(2)), None, "never added");
}

#[test]
fn a_series_needs_its_owner_and_its_charts() {
    let mut graph = two_charts();
    let gone = ChartId(5);
    let cases = [
        (
            "a missing chart as owner",
            line(0, Some(Owner::Chart(gone)), &[]),
            SeriesError::NoSuchOwner(Owner::Chart(gone)),
        ),
        (
            "a missing window as owner",
            line(0, Some(Owner::Window(WindowId(2))), &[]),
            SeriesError::NoSuchOwner(Owner::Window(WindowId(2))),
        ),
        (
            "a placement on a missing chart",
            line(0, None, &[on(BTC, 0), on(gone, 0)]),
            SeriesError::NoSuchChart(gone),
        ),
    ];
    for (case, series, error) in cases {
        assert_eq!(graph.add_series(series.clone()), Err(error), "add: {case}");
        let id = graph.add_series(line(0, None, &[])).unwrap();
        assert_eq!(graph.set_series(id, series), Err(error), "set: {case}");
        assert_eq!(graph.series(id), Some(&line(0, None, &[])), "{case}");
    }
    let revision = graph.revision();
    let missing = SeriesId(40);
    assert_eq!(
        graph.set_series(missing, line(0, None, &[])),
        Err(SeriesError::NoSuchSeries(missing))
    );
    assert_eq!(graph.remove_series(missing), None);
    assert_eq!(
        graph.move_series(missing, 0),
        Err(SeriesError::NoSuchSeries(missing))
    );
    assert_eq!(
        graph.move_series(SeriesId(0), 3),
        Err(SeriesError::NoSuchPosition(3)),
        "the loop added three series, so 3 is past the end"
    );
    assert_eq!(graph.revision(), revision, "a refused edit changes nothing");
}

#[test]
fn ids_are_not_handed_out_again() {
    let mut graph = two_charts();
    let first = graph.add_series(line(0, None, &[])).unwrap();
    graph.remove_series(first).unwrap();
    assert_eq!(graph.add_series(line(1, None, &[])), Ok(SeriesId(1)));
    graph.next_series = MAX_SERIES_ID;
    assert_eq!(
        graph.add_series(line(2, None, &[])),
        Err(SeriesError::IdsExhausted)
    );
    graph.next_series = MAX_SERIES_ID - 1;
    assert_eq!(
        graph.add_series(line(2, None, &[])),
        Ok(SeriesId(MAX_SERIES_ID - 1)),
        "the last id below the bound"
    );
}

/// An edit a test makes.
type Edit = fn(&mut Graph);

#[test]
fn each_edit_is_one_step_that_undo_takes_back() {
    let mut graph = four_series();
    edits(&mut graph);
    let edited: [(&str, Edit, HostEdit); 3] = [
        (
            "set",
            |graph| {
                let series = line(9, None, &[on(BTC, 2)]);
                graph.set_series(SeriesId(3), series).unwrap();
            },
            HostEdit::SetSeries {
                id: SeriesId(3),
                series: Box::new(line(9, None, &[on(BTC, 2)])),
            },
        ),
        (
            "move",
            |graph| graph.move_series(SeriesId(3), 0).unwrap(),
            HostEdit::MoveSeries {
                id: SeriesId(3),
                to: 0,
            },
        ),
        (
            "remove",
            |graph| assert!(graph.remove_series(SeriesId(1)).is_some()),
            HostEdit::RemoveSeries { id: SeriesId(1) },
        ),
    ];
    let mut states = vec![order(&graph)];
    for (case, edit, journaled) in edited {
        edit(&mut graph);
        assert_eq!(edits(&mut graph), vec![journaled], "{case}");
        states.push(order(&graph));
    }
    assert_eq!(
        states,
        vec![
            vec![(0, 0), (1, 1), (2, 2), (3, 3)],
            vec![(0, 0), (1, 1), (2, 2), (3, 9)],
            vec![(3, 9), (0, 0), (1, 1), (2, 2)],
            vec![(3, 9), (0, 0), (2, 2)],
        ]
    );
    let set_back = graph.save();
    for state in states.iter().rev().skip(1) {
        undo(&mut graph);
        assert_eq!(&order(&graph), state, "undo");
    }
    assert_eq!(
        graph.series(SeriesId(3)),
        Some(&line(3, None, &[on(ETH, 1)])),
        "an undo of a set puts back the whole series"
    );
    for state in states.iter().skip(1) {
        redo(&mut graph);
        assert_eq!(&order(&graph), state, "redo");
    }
    assert_eq!(graph.save().series, set_back.series, "the redone series");
}

#[test]
fn edits_that_change_nothing_record_nothing() {
    let mut graph = four_series();
    edits(&mut graph);
    let revision = graph.revision();
    graph
        .set_series(
            SeriesId(1),
            line(1, Some(Owner::Chart(ETH)), &[on(BTC, 1), on(ETH, 0)]),
        )
        .unwrap();
    graph.move_series(SeriesId(2), 2).unwrap();
    assert_eq!(edits(&mut graph), vec![]);
    assert_eq!(graph.revision(), revision);
}

#[test]
fn removing_a_chart_takes_its_series_and_its_placements_in_one_step() {
    let mut graph = four_series();
    let before = graph.save().series;
    edits(&mut graph);
    assert!(graph.remove_chart(BTC).is_some());
    assert_eq!(
        edits(&mut graph),
        vec![
            HostEdit::BeginGroup { label: None },
            HostEdit::RemoveSeries { id: SeriesId(0) },
            HostEdit::SetSeries {
                id: SeriesId(1),
                series: Box::new(line(1, Some(Owner::Chart(ETH)), &[on(ETH, 0)])),
            },
            HostEdit::SetSeries {
                id: SeriesId(2),
                series: Box::new(line(2, Some(Owner::Window(LEFT)), &[])),
            },
            HostEdit::RemoveChart { id: BTC },
            HostEdit::EndGroup,
        ],
        "the series BTC owns go, and the others leave it"
    );
    assert_eq!(order(&graph), vec![(1, 1), (2, 2), (3, 3)]);
    undo(&mut graph);
    assert_eq!(
        graph.save().series,
        before,
        "one undo puts every series back"
    );
    assert!(graph.chart(BTC).is_some(), "with the chart");
    redo(&mut graph);
    assert_eq!(order(&graph), vec![(1, 1), (2, 2), (3, 3)], "redo");
}

#[test]
fn a_chart_shown_by_a_series_it_does_not_own_is_removed_in_a_group() {
    let mut graph = two_charts();
    graph.add_series(line(0, None, &[on(BTC, 0)])).unwrap();
    edits(&mut graph);
    assert!(graph.remove_chart(BTC).is_some());
    assert_eq!(
        edits(&mut graph),
        vec![
            HostEdit::BeginGroup { label: None },
            HostEdit::SetSeries {
                id: SeriesId(0),
                series: Box::new(line(0, None, &[])),
            },
            HostEdit::RemoveChart { id: BTC },
            HostEdit::EndGroup,
        ]
    );
}

#[test]
fn a_chart_with_no_series_on_it_is_removed_alone() {
    let mut graph = two_charts();
    graph.add_series(line(0, None, &[on(ETH, 0)])).unwrap();
    edits(&mut graph);
    assert!(graph.remove_chart(BTC).is_some());
    assert_eq!(edits(&mut graph), vec![HostEdit::RemoveChart { id: BTC }]);
}

#[test]
fn removing_a_window_takes_the_series_it_and_its_charts_own() {
    let mut graph = four_series();
    let before = graph.save().series;
    edits(&mut graph);
    assert!(graph.remove_window(LEFT));
    assert_eq!(
        edits(&mut graph),
        vec![
            HostEdit::BeginGroup { label: None },
            HostEdit::BeginGroup { label: None },
            HostEdit::RemoveSeries { id: SeriesId(0) },
            HostEdit::SetSeries {
                id: SeriesId(1),
                series: Box::new(line(1, Some(Owner::Chart(ETH)), &[on(ETH, 0)])),
            },
            HostEdit::SetSeries {
                id: SeriesId(2),
                series: Box::new(line(2, Some(Owner::Window(LEFT)), &[])),
            },
            HostEdit::RemoveChart { id: BTC },
            HostEdit::EndGroup,
            HostEdit::RemoveSeries { id: SeriesId(2) },
            HostEdit::RemoveWindow { id: LEFT },
            HostEdit::EndGroup,
        ]
    );
    assert_eq!(order(&graph), vec![(1, 1), (3, 3)]);
    undo(&mut graph);
    assert_eq!(graph.save().series, before, "one undo puts them back");
}

#[test]
fn a_window_that_owns_only_series_is_removed_in_a_group() {
    let mut graph = Graph::new();
    assert!(graph.add_window(LEFT));
    let owned = graph
        .add_series(line(0, Some(Owner::Window(LEFT)), &[]))
        .unwrap();
    edits(&mut graph);
    assert!(graph.remove_window(LEFT));
    assert_eq!(
        edits(&mut graph),
        vec![
            HostEdit::BeginGroup { label: None },
            HostEdit::RemoveSeries { id: owned },
            HostEdit::RemoveWindow { id: LEFT },
            HostEdit::EndGroup,
        ]
    );
}

#[test]
fn a_replay_builds_the_same_series_and_history() {
    let mut graph = four_series();
    graph.move_series(SeriesId(3), 1).unwrap();
    graph.remove_chart(BTC);
    undo(&mut graph);
    graph.remove_window(RIGHT);
    edits(&mut graph);
    let (replayed, results) = replay_all(&graph, RandomWalk::new(100.0));
    assert_eq!(results, vec![Ok(())], "the replay applies every edit");
    assert_eq!(replayed.save(), graph.save(), "the same series and history");
}

/// An add of series `id` at `at`, as the journal records it.
fn add_edit(id: u64, at: usize, series: Series) -> HostEdit {
    HostEdit::AddSeries {
        id: SeriesId(id),
        at,
        series: Box::new(series),
    }
}

#[test]
fn a_replay_refuses_series_edits_that_do_not_fit() {
    let window = HostEdit::AddWindow { id: LEFT };
    let cases = [
        (
            "an add past the end",
            vec![add_edit(0, 1, line(0, None, &[]))],
        ),
        (
            "an add of a taken id",
            vec![
                add_edit(0, 0, line(0, None, &[])),
                add_edit(0, 1, line(1, None, &[])),
            ],
        ),
        (
            "an add at the bound",
            vec![add_edit(MAX_SERIES_ID, 0, line(0, None, &[]))],
        ),
        (
            "an add with no owner",
            vec![
                window,
                add_edit(0, 0, line(0, Some(Owner::Chart(BTC)), &[])),
            ],
        ),
        (
            "an add on no chart",
            vec![add_edit(0, 0, line(0, None, &[on(BTC, 0)]))],
        ),
        (
            "a set of no series",
            vec![HostEdit::SetSeries {
                id: SeriesId(0),
                series: Box::new(line(0, None, &[])),
            }],
        ),
        (
            "a remove of no series",
            vec![HostEdit::RemoveSeries { id: SeriesId(0) }],
        ),
        (
            "a move past the end",
            vec![
                add_edit(0, 0, line(0, None, &[])),
                HostEdit::MoveSeries {
                    id: SeriesId(0),
                    to: 1,
                },
            ],
        ),
    ];
    for (case, edits) in cases {
        assert_refused(case, edits);
    }
}

#[test]
fn a_replay_refuses_a_remove_that_leaves_series_behind() {
    let window = HostEdit::AddWindow { id: LEFT };
    let chart = HostEdit::AddChart {
        id: BTC,
        chart: hourly("BTC", LEFT),
    };
    let remove_chart = HostEdit::RemoveChart { id: BTC };
    let cases = [
        (
            "a chart that owns a series",
            vec![
                window.clone(),
                chart.clone(),
                add_edit(0, 0, line(0, Some(Owner::Chart(BTC)), &[])),
                remove_chart.clone(),
            ],
        ),
        (
            "a chart a series is placed on",
            vec![
                window.clone(),
                chart,
                add_edit(0, 0, line(0, None, &[on(BTC, 0)])),
                remove_chart,
            ],
        ),
        (
            "a window that owns a series",
            vec![
                window,
                add_edit(0, 0, line(0, Some(Owner::Window(LEFT)), &[])),
                HostEdit::RemoveWindow { id: LEFT },
            ],
        ),
    ];
    for (case, edits) in cases {
        assert_refused(case, edits);
    }
}

#[test]
fn a_save_keeps_the_series_with_their_ids_in_order() {
    let mut graph = four_series();
    graph.remove_series(SeriesId(0));
    graph.move_series(SeriesId(3), 0).unwrap();
    let saved = graph.save();
    let ids: Vec<u64> = saved.series.iter().map(|saved| saved.id.0).collect();
    assert_eq!(ids, vec![3, 1, 2], "the graph's order, with the ids");
    let mut loaded = Graph::load(&saved, &mut factory(RandomWalk::new(100.0))).unwrap();
    assert!(loaded.history_dropped.is_none(), "the history fits");
    assert_eq!(order(&loaded.graph), order(&graph), "the same series");
    assert_eq!(loaded.graph.save(), saved, "and the same save");
    assert_eq!(
        loaded.graph.add_series(line(4, None, &[])),
        Ok(SeriesId(4)),
        "the history names series 0, so the next id is above every id it and the save name"
    );
    // Take back the add of series 4, then the move and the remove from before the save.
    undo(&mut loaded.graph);
    undo(&mut loaded.graph);
    undo(&mut loaded.graph);
    assert_eq!(
        order(&loaded.graph),
        vec![(0, 0), (1, 1), (2, 2), (3, 3)],
        "the loaded history undoes the move and the remove"
    );
}

#[test]
fn a_load_takes_series_whose_kind_and_inputs_it_does_not_know() {
    let mut graph = two_charts();
    let mut unknown = line(0, None, &[on(BTC, 0)]);
    unknown.kind = "someone.else".to_owned();
    unknown.inputs = vec![NodeId(30).output(2)];
    graph.add_series(unknown.clone()).unwrap();
    let loaded = Graph::load(&graph.save(), &mut factory(RandomWalk::new(100.0))).unwrap();
    assert_eq!(loaded.graph.series(SeriesId(0)), Some(&unknown));
}

#[test]
fn a_load_refuses_series_that_do_not_fit() {
    let saved = four_series().save();
    let with = |change: &dyn Fn(&mut Vec<SavedSeries>)| {
        let mut saved = saved.clone();
        change(&mut saved.series);
        saved
    };
    let gone = ChartId(8);
    let cases: [(&str, SavedGraph, LoadError); 3] = [
        (
            "an id at the bound",
            with(&|series| series[0].id = SeriesId(MAX_SERIES_ID)),
            LoadError::SeriesIdTooHigh {
                series: SeriesId(MAX_SERIES_ID),
            },
        ),
        (
            "an id twice",
            with(&|series| series[2].id = SeriesId(1)),
            LoadError::SeriesIdTwice {
                series: SeriesId(1),
            },
        ),
        (
            "an owner not saved",
            with(&|series| series[1].series.owner = Some(Owner::Chart(gone))),
            LoadError::NoSuchSeriesOwner {
                series: SeriesId(1),
                owner: Owner::Chart(gone),
            },
        ),
    ];
    for (case, saved, error) in cases {
        let loaded = Graph::load(&saved, &mut factory(RandomWalk::new(100.0)));
        assert_eq!(loaded.err(), Some(error), "{case}");
        assert!(!error.to_string().is_empty(), "{case}");
    }
    let mut window_owned = saved.clone();
    window_owned.series[2].series.owner = Some(Owner::Window(WindowId(77)));
    assert_eq!(
        Graph::load(&window_owned, &mut factory(RandomWalk::new(100.0))).err(),
        Some(LoadError::NoSuchSeriesOwner {
            series: SeriesId(2),
            owner: Owner::Window(WindowId(77)),
        }),
        "a window not saved"
    );
}

#[test]
fn a_load_drops_and_reports_placements_on_charts_not_saved() {
    let mut saved = four_series().save();
    let gone = ChartId(8);
    let lost = [
        Unplaced {
            series: SeriesId(1),
            placement: on(gone, 3),
            missing: Missing::Chart,
        },
        Unplaced {
            series: SeriesId(3),
            placement: on(gone, 0),
            missing: Missing::Chart,
        },
    ];
    saved.series[1].series.placements.insert(1, on(gone, 3));
    saved.series[3].series.placements.insert(0, on(gone, 0));
    let loaded = Graph::load(&saved, &mut factory(RandomWalk::new(100.0))).unwrap();
    assert_eq!(
        loaded.unplaced, lost,
        "each lost placement, in series order"
    );
    assert_eq!(
        loaded.graph.save().series,
        four_series().save().series,
        "every series loads with the placements that fit, in their order"
    );
    assert_eq!(
        lost[0].to_string(),
        "series 1 was on pane 3 of chart 8, which is gone"
    );
    let no_pane = Unplaced {
        missing: Missing::Pane,
        ..lost[0]
    };
    assert_eq!(
        no_pane.to_string(),
        "series 1 was on pane 3 of chart 8, which has no such pane"
    );
    let whole = Graph::load(&four_series().save(), &mut factory(RandomWalk::new(100.0))).unwrap();
    assert_eq!(
        whole.unplaced,
        [],
        "nothing is reported when every chart is saved"
    );
}

#[test]
fn a_series_that_loses_every_placement_loads_with_none() {
    let mut saved = four_series().save();
    let gone = ChartId(8);
    saved.series[2].series.placements = vec![on(gone, 0)];
    let loaded = Graph::load(&saved, &mut factory(RandomWalk::new(100.0))).unwrap();
    assert_eq!(
        loaded.unplaced,
        [Unplaced {
            series: SeriesId(2),
            placement: on(gone, 0),
            missing: Missing::Chart,
        }]
    );
    let mut expected = four_series().save().series;
    expected[2].series.placements = Vec::new();
    assert_eq!(
        loaded.graph.save().series,
        expected,
        "the series stays, placed nowhere"
    );
}

#[test]
fn a_replay_of_a_load_that_dropped_placements_ends_with_the_same_graph() {
    let mut saved = four_series().save();
    saved.series[1].series.placements.push(on(ChartId(8), 2));
    let mut loaded = Graph::load(&saved, &mut factory(RandomWalk::new(100.0)))
        .unwrap()
        .graph;
    loaded.step(Timestamp(1)).unwrap();
    let (replayed, results) = replay_all(&loaded, RandomWalk::new(100.0));
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    assert_eq!(
        replayed.save(),
        loaded.save(),
        "the journal holds the series as loaded, without the placement"
    );
}

/// [`two_charts`], saved with `step` as its one step to undo.
fn saved_with_step(step: Vec<SavedEdit>) -> SavedGraph {
    SavedGraph {
        history: SavedHistory {
            undo: vec![SavedStep {
                edits: step,
                label: None,
            }],
            redo: Vec::new(),
        },
        ..two_charts().save()
    }
}

/// A saved add of series `id` at position 0.
fn saved_add(id: u64, series: Series) -> SavedEdit {
    SavedEdit::AddSeries {
        id: SeriesId(id),
        at: 0,
        series,
    }
}

/// Whether a load of `saved` drops its history.
fn drops_history(saved: &SavedGraph) -> bool {
    Graph::load(saved, &mut factory(RandomWalk::new(1.0)))
        .unwrap()
        .history_dropped
        .is_some()
}

#[test]
fn a_load_keeps_a_history_whose_series_edits_fit() {
    let fits = [
        ("an add", vec![saved_add(0, line(0, None, &[on(BTC, 0)]))]),
        (
            "an add, then a move, a set and a remove of it",
            vec![
                saved_add(0, line(0, Some(Owner::Window(LEFT)), &[])),
                SavedEdit::MoveSeries {
                    id: SeriesId(0),
                    to: 0,
                },
                SavedEdit::SetSeries {
                    id: SeriesId(0),
                    series: line(1, None, &[]),
                },
                SavedEdit::RemoveSeries { id: SeriesId(0) },
            ],
        ),
    ];
    for (case, step) in fits {
        assert!(!drops_history(&saved_with_step(step)), "{case} fits");
    }
}

#[test]
fn a_load_drops_a_history_whose_series_edits_do_not_fit() {
    let gone = ChartId(6);
    let misfits = [
        (
            "a remove of no series",
            vec![SavedEdit::RemoveSeries { id: SeriesId(0) }],
        ),
        (
            "a set of no series",
            vec![SavedEdit::SetSeries {
                id: SeriesId(0),
                series: line(0, None, &[]),
            }],
        ),
        (
            "a move of no series",
            vec![SavedEdit::MoveSeries {
                id: SeriesId(0),
                to: 0,
            }],
        ),
        (
            "an add whose owner isn't there",
            vec![saved_add(0, line(0, Some(Owner::Chart(gone)), &[]))],
        ),
        (
            "an add on a chart that isn't there",
            vec![saved_add(0, line(0, None, &[on(gone, 0)]))],
        ),
        (
            "a set on a chart that isn't there",
            vec![
                saved_add(0, line(0, None, &[])),
                SavedEdit::SetSeries {
                    id: SeriesId(0),
                    series: line(0, None, &[on(gone, 0)]),
                },
            ],
        ),
        (
            "an add of a series twice",
            vec![
                saved_add(0, line(0, None, &[])),
                saved_add(0, line(0, None, &[])),
            ],
        ),
        (
            "an id at the bound",
            vec![saved_add(MAX_SERIES_ID, line(0, None, &[]))],
        ),
    ];
    for (case, step) in misfits {
        assert!(drops_history(&saved_with_step(step)), "{case} doesn't fit");
    }
}

#[test]
fn a_loaded_history_reserves_the_series_ids_it_names() {
    let mut saved = two_charts().save();
    saved.history.undo = vec![SavedStep {
        edits: vec![SavedEdit::AddSeries {
            id: SeriesId(6),
            at: 0,
            series: line(0, None, &[]),
        }],
        label: None,
    }];
    let mut loaded = Graph::load(&saved, &mut factory(RandomWalk::new(1.0))).unwrap();
    assert!(loaded.history_dropped.is_none());
    assert_eq!(loaded.graph.add_series(line(1, None, &[])), Ok(SeriesId(7)));
}

#[test]
fn series_edits_describe_themselves() {
    let series = line(0, None, &[]);
    let described = [
        (
            HostEdit::AddSeries {
                id: SeriesId(2),
                at: 1,
                series: Box::new(series.clone()),
            },
            "add series 2 of kind chart.line at position 1",
        ),
        (
            HostEdit::SetSeries {
                id: SeriesId(2),
                series: Box::new(series),
            },
            "change series 2",
        ),
        (
            HostEdit::RemoveSeries { id: SeriesId(2) },
            "remove series 2",
        ),
        (
            HostEdit::MoveSeries {
                id: SeriesId(2),
                to: 4,
            },
            "move series 2 to position 4",
        ),
    ];
    for (edit, text) in described {
        assert_eq!(edit.to_string(), text);
    }
    let errors = [
        (
            SeriesError::NoSuchSeries(SeriesId(1)),
            "the graph has no series 1",
        ),
        (
            SeriesError::NoSuchOwner(Owner::Chart(BTC)),
            "the graph has no chart 0 to own a series",
        ),
        (
            SeriesError::NoSuchChart(ETH),
            "the graph has no chart 1 to show a series",
        ),
        (
            SeriesError::NoSuchPosition(3),
            "the graph has no series at position 3",
        ),
        (
            SeriesError::IdsExhausted,
            "the graph has no series ids left",
        ),
    ];
    for (error, text) in errors {
        assert_eq!(error.to_string(), text);
    }
}
