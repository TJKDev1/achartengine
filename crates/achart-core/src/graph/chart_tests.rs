//! Tests of the charts and windows the graph keeps: their edits, undo and redo, replays and
//! saves (ADR 0062, #325).

use super::replay_tests::{RandomWalk, factory, replay_all};
use super::{Graph, LoadError, ReplayError, SavedEdit, SavedGraph, SavedHistory, SavedStep};
use crate::chart::{ChartError, ChartId, ChartState, MAX_CHART_ID, MAX_WINDOW_ID, WindowId};
use crate::column::Timestamp;
use crate::journal::{HostEdit, JournalStep};
use alloc::borrow::ToOwned;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

pub(super) const LEFT: WindowId = WindowId(4);
pub(super) const RIGHT: WindowId = WindowId(9);

/// A chart showing `symbol` hourly in `window`.
pub(super) fn hourly(symbol: &str, window: WindowId) -> ChartState {
    ChartState {
        symbol: symbol.to_owned(),
        timeframe: "1h".to_owned(),
        window,
    }
}

/// Each chart's id, symbol, timeframe and window number, in order of id.
fn charts(graph: &Graph) -> Vec<(u64, String, String, u64)> {
    graph
        .charts()
        .map(|(id, chart)| {
            (
                id.0,
                chart.symbol.clone(),
                chart.timeframe.clone(),
                chart.window.0,
            )
        })
        .collect()
}

/// The windows' numbers, in order.
fn windows(graph: &Graph) -> Vec<u64> {
    graph.windows().map(|window| window.0).collect()
}

/// A graph with windows `LEFT` and `RIGHT`, BTC as chart 0 in `LEFT` and ETH as chart 1 in
/// `RIGHT`.
fn two_windows() -> Graph {
    let mut graph = Graph::with_seed(5);
    assert!(graph.add_window(LEFT));
    assert!(graph.add_window(RIGHT));
    graph.add_chart(hourly("BTC", LEFT)).unwrap();
    graph.add_chart(hourly("ETH", RIGHT)).unwrap();
    graph
}

/// Undoes the latest step, which must exist and touch no node.
pub(super) fn undo(graph: &mut Graph) {
    let undone = graph.undo(&mut factory(RandomWalk::new(100.0)));
    assert!(
        undone.is_ok_and(|walked| walked.is_step()),
        "there was a step to undo"
    );
}

/// Redoes the latest undone step, which must exist and touch no node.
pub(super) fn redo(graph: &mut Graph) {
    let redone = graph.redo(&mut factory(RandomWalk::new(100.0)));
    assert!(
        redone.is_ok_and(|walked| walked.is_step()),
        "there was a step to redo"
    );
}

/// The host's edits since the last step.
pub(super) fn edits(graph: &mut Graph) -> Vec<HostEdit> {
    graph.step(Timestamp(1)).unwrap();
    graph.journal().steps.last().unwrap().edits.clone()
}

#[test]
fn windows_are_added_once_by_the_hosts_id() {
    let mut graph = Graph::new();
    assert!(graph.add_window(RIGHT), "new");
    assert!(graph.add_window(LEFT), "new");
    assert!(!graph.add_window(RIGHT), "the graph has it");
    assert_eq!(windows(&graph), vec![4, 9], "in order of id");
    assert!(graph.has_window(LEFT), "added");
    assert!(!graph.has_window(WindowId(5)), "never added");
    assert_eq!(
        edits(&mut graph),
        vec![
            HostEdit::AddWindow { id: RIGHT },
            HostEdit::AddWindow { id: LEFT },
        ],
        "the refused add isn't journaled"
    );
}

#[test]
fn charts_get_ids_counting_up_across_windows() {
    let graph = two_windows();
    assert_eq!(
        charts(&graph),
        vec![
            (0, "BTC".to_owned(), "1h".to_owned(), 4),
            (1, "ETH".to_owned(), "1h".to_owned(), 9),
        ],
        "one id sequence for every window"
    );
    assert_eq!(
        graph.chart(ChartId(1)),
        Some(&hourly("ETH", RIGHT)),
        "found by id"
    );
    assert_eq!(graph.chart(ChartId(2)), None, "no third chart");
}

#[test]
fn a_chart_needs_its_window() {
    let mut graph = two_windows();
    let revision = graph.revision();
    assert_eq!(
        graph.add_chart(hourly("SOL", WindowId(5))),
        Err(ChartError::NoSuchWindow(WindowId(5))),
        "an add"
    );
    assert_eq!(
        graph.move_chart(ChartId(0), WindowId(5)),
        Err(ChartError::NoSuchWindow(WindowId(5))),
        "a move"
    );
    assert_eq!(graph.revision(), revision, "nothing changed");
    assert_eq!(
        graph.add_chart(hourly("SOL", LEFT)),
        Ok(ChartId(2)),
        "a refused add takes no id"
    );
}

#[test]
fn symbol_timeframe_and_window_edits_change_one_field() {
    let mut graph = two_windows();
    let chart = ChartId(0);
    graph.set_chart_symbol(chart, "SOL".to_owned()).unwrap();
    assert_eq!(graph.chart(chart), Some(&hourly("SOL", LEFT)), "the symbol");
    graph.set_chart_timeframe(chart, "1d".to_owned()).unwrap();
    graph.move_chart(chart, RIGHT).unwrap();
    let moved = ChartState {
        symbol: "SOL".to_owned(),
        timeframe: "1d".to_owned(),
        window: RIGHT,
    };
    assert_eq!(graph.chart(chart), Some(&moved), "the timeframe and window");
    assert_eq!(
        graph.chart(ChartId(1)),
        Some(&hourly("ETH", RIGHT)),
        "the other chart stays"
    );
}

#[test]
fn edits_of_a_missing_chart_are_refused() {
    let mut graph = two_windows();
    let missing = ChartId(7);
    let refused = Err(ChartError::NoSuchChart(missing));
    assert_eq!(graph.set_chart_symbol(missing, "X".to_owned()), refused);
    assert_eq!(graph.set_chart_timeframe(missing, "1m".to_owned()), refused);
    assert_eq!(graph.move_chart(missing, LEFT), refused);
    assert_eq!(graph.remove_chart(missing), None, "a remove");
}

#[test]
fn setting_what_a_chart_has_records_nothing() {
    let mut graph = two_windows();
    edits(&mut graph);
    let revision = graph.revision();
    let chart = ChartId(0);
    graph.set_chart_symbol(chart, "BTC".to_owned()).unwrap();
    graph.set_chart_timeframe(chart, "1h".to_owned()).unwrap();
    graph.move_chart(chart, LEFT).unwrap();
    assert_eq!(graph.revision(), revision, "the save is the same");
    assert_eq!(edits(&mut graph), Vec::new(), "nothing journaled");
}

#[test]
fn chart_ids_are_not_handed_out_again() {
    let mut graph = two_windows();
    assert_eq!(graph.remove_chart(ChartId(1)), Some(hourly("ETH", RIGHT)));
    assert_eq!(graph.remove_chart(ChartId(1)), None, "already gone");
    assert_eq!(
        graph.add_chart(hourly("SOL", LEFT)),
        Ok(ChartId(2)),
        "after a remove"
    );
    undo(&mut graph);
    assert_eq!(
        graph.add_chart(hourly("ADA", LEFT)),
        Ok(ChartId(3)),
        "after an undone add"
    );
}

#[test]
fn undo_and_redo_take_back_each_chart_edit() {
    let mut graph = two_windows();
    let chart = ChartId(0);
    graph.set_chart_symbol(chart, "SOL".to_owned()).unwrap();
    graph.set_chart_timeframe(chart, "1d".to_owned()).unwrap();
    graph.move_chart(chart, RIGHT).unwrap();
    graph.remove_chart(ChartId(1));
    let edited = charts(&graph);
    let mut before = Vec::new();
    for _ in 0..4 {
        undo(&mut graph);
        before.push(charts(&graph));
    }
    let hourly_btc = (0, "BTC".to_owned(), "1h".to_owned(), 4);
    let eth = (1, "ETH".to_owned(), "1h".to_owned(), 9);
    assert_eq!(
        before,
        vec![
            vec![(0, "SOL".to_owned(), "1d".to_owned(), 9), eth.clone()],
            vec![(0, "SOL".to_owned(), "1d".to_owned(), 4), eth.clone()],
            vec![(0, "SOL".to_owned(), "1h".to_owned(), 4), eth.clone()],
            vec![hourly_btc.clone(), eth],
        ],
        "the remove, the move, the timeframe and the symbol, latest first"
    );
    undo(&mut graph);
    assert_eq!(charts(&graph), vec![hourly_btc], "the add of ETH");
    undo(&mut graph);
    assert_eq!(charts(&graph), Vec::new(), "the add of BTC");
    assert_eq!(windows(&graph), vec![4, 9], "the windows' adds are left");
    undo(&mut graph);
    assert_eq!(windows(&graph), vec![4], "the right window's add");
    undo(&mut graph);
    assert_eq!(windows(&graph), Vec::<u64>::new(), "the left window's add");

    for _ in 0..8 {
        redo(&mut graph);
    }
    assert_eq!(charts(&graph), edited, "the redos make the edits again");
    assert_eq!(windows(&graph), vec![4, 9], "and the windows");
}

#[test]
fn removing_a_window_removes_its_charts_as_one_step() {
    let mut graph = two_windows();
    graph.add_chart(hourly("SOL", RIGHT)).unwrap();
    edits(&mut graph);
    assert!(graph.remove_window(RIGHT));
    assert_eq!(windows(&graph), vec![4], "the window went");
    assert_eq!(
        charts(&graph),
        vec![(0, "BTC".to_owned(), "1h".to_owned(), 4)],
        "with its charts"
    );
    assert_eq!(
        edits(&mut graph),
        vec![
            HostEdit::BeginGroup { label: None },
            HostEdit::RemoveChart { id: ChartId(1) },
            HostEdit::RemoveChart { id: ChartId(2) },
            HostEdit::RemoveWindow { id: RIGHT },
            HostEdit::EndGroup,
        ],
        "each chart's remove, then the window's, in a group"
    );
    let removed = charts(&graph);

    undo(&mut graph);
    assert_eq!(windows(&graph), vec![4, 9], "one undo puts the window back");
    assert_eq!(
        charts(&two_windows_and_sol()),
        charts(&graph),
        "and its charts"
    );
    redo(&mut graph);
    assert_eq!(charts(&graph), removed, "the redo removes them again");
    assert_eq!(windows(&graph), vec![4], "and the window");
    assert!(!graph.remove_window(RIGHT), "no such window");
}

/// [`two_windows`] with SOL as chart 2 in `RIGHT`.
fn two_windows_and_sol() -> Graph {
    let mut graph = two_windows();
    graph.add_chart(hourly("SOL", RIGHT)).unwrap();
    graph
}

#[test]
fn removing_an_empty_window_needs_no_group() {
    let mut graph = two_windows();
    graph.remove_chart(ChartId(1));
    edits(&mut graph);
    assert!(graph.remove_window(RIGHT));
    assert_eq!(
        edits(&mut graph),
        vec![HostEdit::RemoveWindow { id: RIGHT }],
        "only the window's remove"
    );
    undo(&mut graph);
    assert_eq!(windows(&graph), vec![4, 9], "one undo puts it back");
    assert_eq!(charts(&graph).len(), 1, "with no chart");
}

#[test]
fn chart_and_window_edits_change_the_revision() {
    type Edit = fn(&mut Graph);
    let mut graph = two_windows();
    let cases: [(&str, Edit); 7] = [
        ("add a window", |graph| {
            assert!(graph.add_window(WindowId(1)));
        }),
        ("remove a window", |graph| {
            assert!(graph.remove_window(LEFT));
        }),
        ("add a chart", |graph| {
            graph.add_chart(hourly("SOL", LEFT)).unwrap();
        }),
        ("set a symbol", |graph| {
            graph
                .set_chart_symbol(ChartId(0), "SOL".to_owned())
                .unwrap();
        }),
        ("set a timeframe", |graph| {
            graph
                .set_chart_timeframe(ChartId(0), "1d".to_owned())
                .unwrap();
        }),
        ("move a chart", |graph| {
            graph.move_chart(ChartId(0), RIGHT).unwrap();
        }),
        ("remove a chart", |graph| {
            assert!(graph.remove_chart(ChartId(0)).is_some());
        }),
    ];
    for (case, edit) in cases {
        let revision = graph.revision();
        let saved = graph.save();
        edit(&mut graph);
        assert_ne!(graph.revision(), revision, "{case}");
        assert_ne!(graph.save(), saved, "{case}: the save changed");
        graph = two_windows();
    }
}

#[test]
fn the_journal_records_chart_edits_and_a_replay_repeats_them() {
    let mut graph = two_windows();
    graph
        .set_chart_symbol(ChartId(0), "SOL".to_owned())
        .unwrap();
    graph.move_chart(ChartId(1), LEFT).unwrap();
    graph.remove_window(RIGHT);
    graph.remove_chart(ChartId(0));
    undo(&mut graph);
    graph.step(Timestamp(10)).unwrap();
    let edits = &graph.journal().steps.first().unwrap().edits;
    assert_eq!(
        edits.get(2..),
        Some(
            &[
                HostEdit::AddChart {
                    id: ChartId(0),
                    chart: hourly("BTC", LEFT),
                },
                HostEdit::AddChart {
                    id: ChartId(1),
                    chart: hourly("ETH", RIGHT),
                },
                HostEdit::SetChart {
                    id: ChartId(0),
                    chart: hourly("SOL", LEFT),
                },
                HostEdit::SetChart {
                    id: ChartId(1),
                    chart: hourly("ETH", LEFT),
                },
                HostEdit::RemoveWindow { id: RIGHT },
                HostEdit::RemoveChart { id: ChartId(0) },
                HostEdit::Undo {
                    edits: vec![HostEdit::AddChart {
                        id: ChartId(0),
                        chart: hourly("SOL", LEFT),
                    }],
                },
            ][..]
        ),
        "every edit after the windows' adds, the undo's too"
    );
    let (replayed, results) = replay_all(&graph, RandomWalk::new(100.0));
    assert_eq!(results, vec![Ok(())], "the replay applies every edit");
    assert_eq!(charts(&replayed), charts(&graph), "the same charts");
    assert_eq!(windows(&replayed), windows(&graph), "the same windows");
    assert_eq!(
        replayed.save().history,
        graph.save().history,
        "a replay builds the same history"
    );
}

/// Replays `edits` into an empty graph, and checks that the replay refuses the last of them.
pub(super) fn assert_refused(case: &str, edits: Vec<HostEdit>) {
    let last = edits.last().cloned().unwrap();
    let step = JournalStep {
        edits,
        now: Timestamp(10),
        entries: Vec::new(),
    };
    let mut graph = Graph::new();
    let result = graph.replay(&step, &mut factory(RandomWalk::new(100.0)));
    assert_eq!(result, Err(ReplayError::Diverged { edit: last }), "{case}");
}

#[test]
fn a_replay_refuses_window_edits_that_do_not_fit() {
    let add_left = HostEdit::AddWindow { id: LEFT };
    assert_refused(
        "an add of a window the graph has",
        vec![add_left.clone(), add_left.clone()],
    );
    assert_refused(
        "a remove of a window the graph lacks",
        vec![HostEdit::RemoveWindow { id: LEFT }],
    );
    let add_btc = HostEdit::AddChart {
        id: ChartId(0),
        chart: hourly("BTC", LEFT),
    };
    assert_refused(
        "a remove of a window with a chart in it",
        vec![add_left, add_btc, HostEdit::RemoveWindow { id: LEFT }],
    );
}

#[test]
fn a_replay_refuses_chart_edits_that_do_not_fit() {
    let id = ChartId(0);
    let add_left = HostEdit::AddWindow { id: LEFT };
    let add_btc = HostEdit::AddChart {
        id,
        chart: hourly("BTC", LEFT),
    };
    assert_refused(
        "an add of a chart the graph has",
        vec![add_left.clone(), add_btc.clone(), add_btc.clone()],
    );
    assert_refused(
        "an add of a chart in a window the graph lacks",
        vec![add_btc.clone()],
    );
    let set = |window| HostEdit::SetChart {
        id,
        chart: hourly("BTC", window),
    };
    assert_refused(
        "a set of a chart the graph lacks",
        vec![add_left.clone(), set(LEFT)],
    );
    assert_refused(
        "a set of a chart to a window the graph lacks",
        vec![add_left, add_btc, set(RIGHT)],
    );
    assert_refused(
        "a remove of a chart the graph lacks",
        vec![HostEdit::RemoveChart { id }],
    );
}

#[test]
fn a_replayed_add_moves_the_next_chart_id_past_it() {
    let step = JournalStep {
        edits: vec![
            HostEdit::AddWindow { id: LEFT },
            HostEdit::AddChart {
                id: ChartId(4),
                chart: hourly("BTC", LEFT),
            },
        ],
        now: Timestamp(10),
        entries: Vec::new(),
    };
    let mut graph = Graph::new();
    graph
        .replay(&step, &mut factory(RandomWalk::new(100.0)))
        .unwrap();
    assert_eq!(graph.add_chart(hourly("ETH", LEFT)), Ok(ChartId(5)));
}

#[test]
fn chart_and_window_edits_read_as_sentences() {
    let id = ChartId(3);
    let cases = [
        (HostEdit::AddWindow { id: LEFT }, "add window 4"),
        (HostEdit::RemoveWindow { id: LEFT }, "remove window 4"),
        (
            HostEdit::AddChart {
                id,
                chart: hourly("BTC", LEFT),
            },
            "add chart 3, showing BTC at 1h in window 4",
        ),
        (
            HostEdit::SetChart {
                id,
                chart: hourly("ETH", RIGHT),
            },
            "set chart 3 to show ETH at 1h in window 9",
        ),
        (HostEdit::RemoveChart { id }, "remove chart 3"),
    ];
    for (edit, expected) in cases {
        assert_eq!(edit.to_string(), expected, "{edit:?}");
    }
    assert_eq!(
        ChartError::NoSuchChart(id).to_string(),
        "the graph has no chart 3"
    );
    assert_eq!(
        ChartError::NoSuchWindow(LEFT).to_string(),
        "the graph has no window 4"
    );
}

#[test]
fn a_save_keeps_the_windows_and_the_charts_with_their_ids() {
    let mut graph = two_windows();
    graph.remove_chart(ChartId(0));
    assert!(graph.add_window(WindowId(1)));
    let saved = graph.save();
    assert_eq!(
        saved
            .windows
            .iter()
            .map(|window| window.0)
            .collect::<Vec<_>>(),
        vec![1, 4, 9],
        "the windows, an empty one too"
    );
    assert_eq!(
        saved.charts.into_iter().collect::<Vec<_>>(),
        vec![(ChartId(1), hourly("ETH", RIGHT))],
        "the chart with its id"
    );

    let mut nodes = factory(RandomWalk::new(100.0));
    let mut loaded = Graph::load(&graph.save(), &mut nodes).unwrap();
    assert!(loaded.history_dropped.is_none(), "the history fits");
    assert_eq!(charts(&loaded.graph), charts(&graph), "the same charts");
    assert_eq!(windows(&loaded.graph), windows(&graph), "the same windows");
    assert_eq!(loaded.graph.save(), graph.save(), "and the same save");
    assert_eq!(
        loaded.graph.add_chart(hourly("SOL", LEFT)),
        Ok(ChartId(2)),
        "ids go on after the highest saved"
    );
    // The add of SOL, of window 1, then the remove of BTC.
    for _ in 0..3 {
        undo(&mut loaded.graph);
    }
    assert_eq!(
        charts(&loaded.graph),
        charts(&two_windows()),
        "the loaded history puts the removed chart back"
    );
}

#[test]
fn a_load_reserves_the_chart_ids_the_history_names() {
    let mut graph = two_windows();
    graph.remove_chart(ChartId(1));
    graph.remove_chart(ChartId(0));
    let saved = graph.save();
    assert!(saved.charts.is_empty(), "no chart left to save");
    let mut nodes = factory(RandomWalk::new(100.0));
    let mut loaded = Graph::load(&saved, &mut nodes).unwrap();
    assert!(loaded.history_dropped.is_none(), "the history fits");
    assert_eq!(
        loaded.graph.add_chart(hourly("SOL", LEFT)),
        Ok(ChartId(2)),
        "chart 1, which an undo puts back, isn't handed out"
    );
}

#[test]
fn a_saved_graph_names_the_chart_id_a_load_hands_out_next() {
    let mut graph = two_windows();
    assert_eq!(graph.save().next_chart_id(), ChartId(2), "above the charts");
    graph.remove_chart(ChartId(1));
    let saved = graph.save();
    assert_eq!(
        saved.next_chart_id(),
        ChartId(2),
        "above chart 1, which the history puts back"
    );
    let mut nodes = factory(RandomWalk::new(100.0));
    let mut loaded = Graph::load(&saved, &mut nodes).unwrap().graph;
    assert_eq!(
        loaded.add_chart(hourly("SOL", LEFT)),
        Ok(saved.next_chart_id()),
        "the id a load hands out"
    );
    assert_eq!(
        SavedGraph::default().next_chart_id(),
        ChartId(0),
        "an empty graph starts at 0"
    );
}

#[test]
fn a_load_refuses_a_chart_in_a_window_that_was_not_saved() {
    let mut saved = two_windows().save();
    saved.windows.remove(&RIGHT);
    let mut nodes = factory(RandomWalk::new(100.0));
    let error = Graph::load(&saved, &mut nodes).unwrap_err();
    assert_eq!(
        error,
        LoadError::NoSuchWindow {
            chart: ChartId(1),
            window: RIGHT,
        }
    );
    assert_eq!(
        error.to_string(),
        "chart 1 is in window 9, which wasn't saved"
    );
}

/// Whether a load of [`left_with_btc`] with `undo` as its steps keeps the history.
fn keeps_history(undo: Vec<Vec<SavedEdit>>) -> bool {
    let mut nodes = factory(RandomWalk::new(100.0));
    let loaded = Graph::load(&left_with_btc(undo), &mut nodes).unwrap();
    loaded.history_dropped.is_none()
}

#[test]
fn a_load_drops_a_history_whose_chart_edits_do_not_fit() {
    let btc = hourly("BTC", LEFT);
    let cases = [
        (
            "an add of a window the graph has",
            SavedEdit::AddWindow { id: LEFT },
        ),
        (
            "a remove of a window the graph lacks",
            SavedEdit::RemoveWindow { id: RIGHT },
        ),
        (
            "an add of a chart the graph has",
            SavedEdit::AddChart {
                id: ChartId(0),
                chart: btc.clone(),
            },
        ),
        (
            "an add of a chart in a window the graph lacks",
            SavedEdit::AddChart {
                id: ChartId(5),
                chart: hourly("BTC", RIGHT),
            },
        ),
        (
            "a set of a chart the graph lacks",
            SavedEdit::SetChart {
                id: ChartId(5),
                chart: btc,
            },
        ),
        (
            "a set of a chart to a window the graph lacks",
            SavedEdit::SetChart {
                id: ChartId(0),
                chart: hourly("BTC", RIGHT),
            },
        ),
        (
            "a remove of a chart the graph lacks",
            SavedEdit::RemoveChart { id: ChartId(5) },
        ),
    ];
    for (case, edit) in cases {
        assert!(!keeps_history(vec![vec![edit]]), "{case}: dropped");
    }
}

#[test]
fn a_load_keeps_a_history_whose_chart_edits_fit() {
    let cases = [
        (
            "a set of a chart the graph has",
            vec![SavedEdit::SetChart {
                id: ChartId(0),
                chart: hourly("ETH", LEFT),
            }],
        ),
        (
            "an add of a window the graph lacks",
            vec![SavedEdit::AddWindow { id: RIGHT }],
        ),
        (
            "an add of a chart in that window",
            vec![
                SavedEdit::AddWindow { id: RIGHT },
                SavedEdit::AddChart {
                    id: ChartId(5),
                    chart: hourly("ETH", RIGHT),
                },
            ],
        ),
        (
            "a remove of a chart, then of its window",
            vec![
                SavedEdit::RemoveChart { id: ChartId(0) },
                SavedEdit::RemoveWindow { id: LEFT },
            ],
        ),
    ];
    for (case, step) in cases {
        assert!(keeps_history(vec![step]), "{case}: kept");
    }
}

#[test]
fn a_removed_window_and_chart_are_absent_to_the_edits_after_them() {
    // The latest step is undone first: the removes, then the add.
    let removes = vec![
        SavedEdit::RemoveChart { id: ChartId(0) },
        SavedEdit::RemoveWindow { id: LEFT },
    ];
    let add_in_left = |id| {
        vec![SavedEdit::AddChart {
            id,
            chart: hourly("ETH", LEFT),
        }]
    };
    assert!(
        !keeps_history(vec![add_in_left(ChartId(5)), removes.clone()]),
        "the window is gone by then"
    );
    assert!(
        keeps_history(vec![
            add_in_left(ChartId(0)),
            vec![SavedEdit::RemoveChart { id: ChartId(0) }],
        ]),
        "the chart is gone by then"
    );
    assert!(
        keeps_history(vec![vec![SavedEdit::AddWindow { id: LEFT }], removes]),
        "so is the window"
    );
}

/// A saved graph with BTC as chart 0 in `LEFT`, and `undo` as its steps to undo.
fn left_with_btc(undo: Vec<Vec<SavedEdit>>) -> SavedGraph {
    SavedGraph {
        windows: [LEFT].into(),
        charts: [(ChartId(0), hourly("BTC", LEFT))].into(),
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

#[test]
fn removing_a_window_in_an_open_group_leaves_one_step() {
    let mut graph = two_windows_and_sol();
    edits(&mut graph);
    let steps = graph.save().history.undo.len();
    graph.begin_group();
    graph
        .set_chart_symbol(ChartId(0), "SOL".to_owned())
        .unwrap();
    assert!(graph.remove_window(RIGHT));
    graph.end_group();
    assert_eq!(
        graph.save().history.undo.len(),
        steps + 1,
        "the window's group joins the host's"
    );
    undo(&mut graph);
    assert_eq!(windows(&graph), vec![4, 9], "one undo puts the window back");
    assert_eq!(
        charts(&graph),
        charts(&two_windows_and_sol()),
        "with its charts, and takes back the set"
    );
}

/// A saved graph with `LEFT` and BTC in it as chart `id`.
fn btc_as(id: u64) -> SavedGraph {
    SavedGraph {
        windows: [LEFT].into(),
        charts: [(ChartId(id), hourly("BTC", LEFT))].into(),
        ..SavedGraph::default()
    }
}

#[test]
fn chart_ids_stay_below_the_bound() {
    let mut nodes = factory(RandomWalk::new(100.0));
    let mut loaded = Graph::load(&btc_as(MAX_CHART_ID - 2), &mut nodes).unwrap();
    assert_eq!(
        loaded.graph.add_chart(hourly("ETH", LEFT)),
        Ok(ChartId(MAX_CHART_ID - 1)),
        "the last id below the bound"
    );
    edits(&mut loaded.graph);
    assert_eq!(
        loaded.graph.add_chart(hourly("SOL", LEFT)),
        Err(ChartError::IdsExhausted),
        "then none"
    );
    assert_eq!(
        charts(&loaded.graph).len(),
        2,
        "the refused add adds nothing"
    );
    assert_eq!(edits(&mut loaded.graph), vec![], "and records nothing");
    assert_eq!(
        ChartError::IdsExhausted.to_string(),
        "the graph has no chart ids left"
    );

    let error = Graph::load(&btc_as(MAX_CHART_ID), &mut nodes).unwrap_err();
    assert_eq!(
        error,
        LoadError::ChartIdTooHigh {
            chart: ChartId(MAX_CHART_ID),
        }
    );
    assert_eq!(
        error.to_string(),
        "chart 9007199254740992 isn't below the bound on chart ids, 9007199254740992"
    );
    assert!(
        matches!(
            Graph::load(&btc_as(u64::MAX), &mut nodes),
            Err(LoadError::ChartIdTooHigh { .. })
        ),
        "nor is the highest u64"
    );
    assert_refused(
        "an add of a chart at the bound",
        vec![
            HostEdit::AddWindow { id: LEFT },
            HostEdit::AddChart {
                id: ChartId(MAX_CHART_ID),
                chart: hourly("BTC", LEFT),
            },
        ],
    );
}

#[test]
fn window_ids_stay_below_the_bound() {
    let below = WindowId(MAX_WINDOW_ID - 1);
    let at = WindowId(MAX_WINDOW_ID);
    let mut graph = Graph::new();
    assert!(graph.add_window(below), "the last id below the bound");
    assert!(!graph.add_window(at), "not the bound");
    assert_eq!(windows(&graph), vec![MAX_WINDOW_ID - 1]);

    let mut nodes = factory(RandomWalk::new(100.0));
    let saved = SavedGraph {
        windows: [below].into(),
        ..SavedGraph::default()
    };
    let loaded = Graph::load(&saved, &mut nodes).unwrap();
    assert_eq!(windows(&loaded.graph), vec![MAX_WINDOW_ID - 1]);
    let saved = SavedGraph {
        windows: [below, at].into(),
        ..SavedGraph::default()
    };
    let error = Graph::load(&saved, &mut nodes).unwrap_err();
    assert_eq!(error, LoadError::WindowIdTooHigh { window: at });
    assert_eq!(
        error.to_string(),
        "window 9007199254740992 isn't below the bound on window ids, 9007199254740992"
    );
    assert_refused(
        "an add of a window at the bound",
        vec![HostEdit::AddWindow { id: at }],
    );
}

#[test]
fn a_load_drops_a_history_naming_ids_at_the_bounds() {
    let at_chart = ChartId(MAX_CHART_ID);
    let at_window = WindowId(MAX_WINDOW_ID);
    let cases = [
        (
            "an add of a chart at the bound",
            SavedEdit::AddChart {
                id: at_chart,
                chart: hourly("ETH", LEFT),
            },
        ),
        (
            "an add of a window at the bound",
            SavedEdit::AddWindow { id: at_window },
        ),
    ];
    for (case, edit) in cases {
        assert!(!keeps_history(vec![vec![edit]]), "{case}: dropped");
    }
    let add_below = SavedEdit::AddChart {
        id: ChartId(MAX_CHART_ID - 1),
        chart: hourly("ETH", LEFT),
    };
    assert!(
        keeps_history(vec![vec![add_below]]),
        "an id below the bound fits"
    );
}
