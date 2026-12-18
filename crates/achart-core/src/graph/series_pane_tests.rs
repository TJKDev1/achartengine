//! Tests of the series a pane draws and of removing a pane with the series placed in it
//! (ADR 0065, #316).

use super::chart_tests::edits;
use super::replay_tests::{RandomWalk, factory, replay_all};
use super::series_tests::{BTC, ETH, four_series, line, two_charts};
use super::{AppEdit, Graph, Walked};
use crate::chart::ChartId;
use crate::journal::HostEdit;
use crate::series::{AxisId, PaneId, Placement, SeriesError, SeriesId};
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

/// Each series in pane `pane` of `chart` with its axis, in the order the pane draws them.
fn in_pane(graph: &Graph, chart: ChartId, pane: u64) -> Vec<(u64, u64)> {
    graph
        .series_in_pane(chart, PaneId(pane))
        .map(|(id, axis, _)| (id.0, axis.0))
        .collect()
}

/// The app's removal of a pane, as bytes the graph doesn't read.
fn pane_removal() -> AppEdit {
    AppEdit {
        apply: b"remove pane".to_vec(),
        take_back: b"insert pane".to_vec(),
    }
}

/// The app edits a walk of the history hands back, which must be a step.
fn app_edits(walked: Walked) -> Vec<Vec<u8>> {
    match walked {
        Walked::Step { app_edits, .. } => app_edits,
        Walked::Nothing => panic!("not a step"),
    }
}

#[test]
fn a_pane_lists_the_series_placed_in_it_in_the_graphs_order() {
    let graph = four_series();
    assert_eq!(in_pane(&graph, BTC, 0), [(0, 0), (2, 0)], "BTC's pane 0");
    assert_eq!(in_pane(&graph, BTC, 1), [(1, 0)], "BTC's pane 1");
    assert_eq!(in_pane(&graph, ETH, 0), [(1, 0)], "ETH's pane 0");
    assert_eq!(in_pane(&graph, ETH, 1), [(3, 0)], "ETH's pane 1");
    assert_eq!(in_pane(&graph, ETH, 2), [], "a pane with nothing in it");
}

#[test]
fn moving_a_series_changes_the_order_its_pane_draws_in() {
    let mut graph = four_series();
    edits(&mut graph);
    graph.move_series(SeriesId(2), 0).unwrap();
    assert_eq!(
        in_pane(&graph, BTC, 0),
        [(2, 0), (0, 0)],
        "series 2 now draws under series 0"
    );
    assert_eq!(
        edits(&mut graph),
        vec![HostEdit::MoveSeries {
            id: SeriesId(2),
            to: 0
        }],
        "a host edit the journal records"
    );
    assert!(
        graph
            .undo(&mut factory(RandomWalk::new(100.0)))
            .is_ok_and(|walked| walked.is_step())
    );
    assert_eq!(in_pane(&graph, BTC, 0), [(0, 0), (2, 0)], "undone");
    edits(&mut graph);
    graph.move_series(SeriesId(2), 2).unwrap();
    assert_eq!(edits(&mut graph), [], "a move onto itself records nothing");
    assert_eq!(
        in_pane(&graph, BTC, 0),
        [(0, 0), (2, 0)],
        "and keeps the order"
    );
}

#[test]
fn a_series_on_two_axes_of_a_pane_is_listed_for_each() {
    let mut graph = two_charts();
    let price = Placement {
        chart: BTC,
        pane: PaneId(0),
        axis: AxisId(1),
    };
    let hidden = Placement {
        axis: AxisId(2),
        ..price
    };
    graph.add_series(line(0, None, &[price, hidden])).unwrap();
    assert_eq!(in_pane(&graph, BTC, 0), [(0, 1), (0, 2)], "once per axis");
}

#[test]
fn removing_a_pane_clears_its_placements_with_the_app_edit_in_one_group() {
    let mut graph = four_series();
    edits(&mut graph);
    assert_eq!(graph.remove_pane(BTC, PaneId(0), pane_removal()), Ok(()));
    assert_eq!(in_pane(&graph, BTC, 0), [], "nothing is placed in it");
    assert_eq!(
        in_pane(&graph, BTC, 1),
        [(1, 0)],
        "BTC's other pane keeps its series"
    );
    assert_eq!(
        in_pane(&graph, ETH, 0),
        [(1, 0)],
        "the same pane id on ETH is another pane"
    );
    assert_eq!(
        graph.series(SeriesId(0)).unwrap().placements,
        [],
        "placed nowhere"
    );
    assert!(
        graph.series(SeriesId(2)).is_some(),
        "a series placed nowhere stays in the graph"
    );
    let set = |id: u64| HostEdit::SetSeries {
        id: SeriesId(id),
        series: Box::new(graph.series(SeriesId(id)).unwrap().clone()),
    };
    let expected = vec![
        HostEdit::BeginGroup { label: None },
        set(0),
        set(2),
        HostEdit::App(pane_removal()),
        HostEdit::EndGroup,
    ];
    assert_eq!(
        edits(&mut graph),
        expected,
        "the journal, in the graph's order"
    );

    let mut walk = factory(RandomWalk::new(100.0));
    assert_eq!(
        app_edits(graph.undo(&mut walk).unwrap()),
        [b"insert pane".to_vec()],
        "one undo hands the pane back"
    );
    assert_eq!(in_pane(&graph, BTC, 0), [(0, 0), (2, 0)], "with its series");
    assert_eq!(
        app_edits(graph.redo(&mut walk).unwrap()),
        [b"remove pane".to_vec()],
        "a redo removes it again"
    );
    assert_eq!(in_pane(&graph, BTC, 0), [], "and its placements");
}

#[test]
fn a_pane_with_no_series_is_removed_as_the_app_edit_alone() {
    let mut graph = four_series();
    edits(&mut graph);
    graph.remove_pane(ETH, PaneId(2), pane_removal()).unwrap();
    assert_eq!(
        edits(&mut graph),
        [
            HostEdit::BeginGroup { label: None },
            HostEdit::App(pane_removal()),
            HostEdit::EndGroup
        ],
        "no series changed"
    );
}

#[test]
fn removing_a_pane_of_a_chart_the_graph_lacks_is_refused() {
    let mut graph = four_series();
    edits(&mut graph);
    let revision = graph.revision();
    assert_eq!(
        graph.remove_pane(ChartId(7), PaneId(0), pane_removal()),
        Err(SeriesError::NoSuchChart(ChartId(7)))
    );
    assert_eq!(graph.revision(), revision, "nothing changed");
    assert_eq!(edits(&mut graph), [], "nothing recorded");
}

#[test]
fn a_replay_removes_the_pane_and_its_placements_too() {
    let mut graph = four_series();
    graph.remove_pane(BTC, PaneId(0), pane_removal()).unwrap();
    graph.step(crate::column::Timestamp(1)).unwrap();
    let (replayed, results) = replay_all(&graph, RandomWalk::new(100.0));
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    let all = |graph: &Graph| {
        graph
            .series_in_order()
            .map(|(id, series)| (id, series.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        all(&replayed),
        all(&graph),
        "the same series and placements"
    );
}
