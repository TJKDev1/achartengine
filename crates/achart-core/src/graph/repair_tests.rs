//! Tests of repairs, the edits a host makes after a load outside the undo history (#465,
//! ADR 0045).

use super::chart_tests::{RIGHT, edits, hourly, redo, undo};
use super::repair::Repair;
use super::replay_tests::{RandomWalk, describe, factory, replay_all};
use super::series_tests::{BTC, ETH, line, on, two_charts};
use super::settings_version_tests::{removed_jitter, upgraded};
use super::undo_tests::chain;
use super::{
    AbandonError, AppEdit, Connection, Graph, Node, NodeError, NodeId, RepairError, Repaired,
    SavedEdit, SavedGraph, SavedHistory, SavedNode, SavedStep, UndoError, Walked,
};
use crate::chart::{ChartId, Owner, WindowId};
use crate::drawing::DrawingId;
use crate::journal::HostEdit;
use crate::layer::{LayerScope, SettingsLayer};
use crate::series::SeriesId;
use crate::{NodeDescription, Timestamp};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// The chart a repair adds.
const ADA: ChartId = ChartId(2);

/// [`two_charts`] after the user's edits, saved: a series on BTC, ETH showing SOL, and BTC
/// showing XRP undone. That makes seven steps to undo, the latest first: the symbol, the
/// series, the walk, ETH, BTC, `RIGHT` and `LEFT`, and one to redo.
fn saved() -> SavedGraph {
    let mut graph = two_charts();
    graph
        .add_series(line(0, Some(Owner::Chart(BTC)), &[on(BTC, 0)]))
        .unwrap();
    graph.set_chart_symbol(ETH, "SOL".to_owned()).unwrap();
    graph.set_chart_symbol(BTC, "XRP".to_owned()).unwrap();
    undo(&mut graph);
    graph.save()
}

/// Loads `saved`, which must keep its history.
fn load(saved: &SavedGraph) -> Graph {
    let loaded = Graph::load(saved, &mut factory(RandomWalk::new(100.0))).unwrap();
    assert_eq!(loaded.history_dropped, None, "the history fits");
    loaded.graph
}

/// The repair an app makes to [`saved`] once loaded: chart ADA in `RIGHT` with a series of its
/// own, and a series for ETH, which had none.
fn repair(graph: &mut Graph) -> Repaired {
    graph.begin_repair().unwrap();
    assert_eq!(graph.add_chart(hourly("ADA", RIGHT)), Ok(ADA));
    let ada = line(9, Some(Owner::Chart(ADA)), &[on(ADA, 0)]);
    assert_eq!(graph.add_series(ada), Ok(SeriesId(1)));
    let eth = line(8, Some(Owner::Chart(ETH)), &[on(ETH, 0)]);
    assert_eq!(graph.add_series(eth), Ok(SeriesId(2)));
    graph.end_repair()
}

/// Each chart's id and symbol, in order of id.
fn symbols(graph: &Graph) -> Vec<(u64, String)> {
    graph
        .charts()
        .map(|(id, chart)| (id.0, chart.symbol.clone()))
        .collect()
}

/// The ids of the series, in the graph's order.
fn series(graph: &Graph) -> Vec<u64> {
    graph.series_in_order().map(|(id, _)| id.0).collect()
}

/// [`saved`]'s history without its `oldest` steps to undo. The first four add `LEFT`, `RIGHT`,
/// BTC and ETH.
fn floored(oldest: usize) -> SavedHistory {
    let history = saved().history;
    SavedHistory {
        undo: history.undo.get(oldest..).unwrap().to_vec(),
        redo: history.redo,
    }
}

#[test]
fn an_undo_after_a_repair_takes_back_the_latest_saved_step() {
    let mut graph = load(&saved());
    let before = graph.revision();
    assert_eq!(
        repair(&mut graph),
        Repaired {
            undo_dropped: 4,
            redo_dropped: 0,
        },
        "the steps that remove ETH or RIGHT, and those before them"
    );
    assert!(graph.revision() > before, "the repair changed the graph");
    assert_eq!(graph.save().history, floored(4), "no step of the repair's");
    let repaired = vec![
        (0, "BTC".to_owned()),
        (1, "SOL".to_owned()),
        (2, "ADA".to_owned()),
    ];
    assert_eq!(symbols(&graph), repaired);
    assert_eq!(series(&graph), [0, 1, 2]);

    undo(&mut graph);
    assert_eq!(
        symbols(&graph).get(1),
        Some(&(1, "ETH".to_owned())),
        "the first undo takes back ETH's symbol"
    );
    assert_eq!(series(&graph), [0, 1, 2], "and keeps the repair");
    redo(&mut graph);
    assert_eq!(symbols(&graph), repaired, "the redo makes it again");
    redo(&mut graph);
    assert_eq!(
        symbols(&graph).first(),
        Some(&(0, "XRP".to_owned())),
        "the step the user had undone before the save"
    );
    undo(&mut graph);

    let mut reopened = load(&graph.save());
    assert_eq!(reopened.save(), graph.save(), "the same graph and history");
    undo(&mut reopened);
    assert_eq!(
        symbols(&reopened).get(1),
        Some(&(1, "ETH".to_owned())),
        "after a reopen too"
    );
    let mut undone = 1;
    // Bounded, so a history that never empties fails instead of hanging.
    for _ in 0..10 {
        match reopened.undo(&mut factory(RandomWalk::new(100.0))) {
            Ok(walked) if walked.is_step() => undone += 1,
            Ok(_) => break,
            Err(error) => panic!("every kept step applies on top of the repair: {error}"),
        }
    }
    assert_eq!(undone, 3, "the symbol, the series and the walk");
    assert_eq!(series(&reopened), [1, 2], "the repair's series stay");
    assert_eq!(symbols(&reopened).len(), 3, "and so do the charts");
    assert!(!reopened.can_undo(), "the repair is the floor");
}

#[test]
fn a_replay_builds_the_same_graph_and_history() {
    let mut graph = load(&saved());
    repair(&mut graph);
    graph.set_chart_symbol(BTC, "DOGE".to_owned()).unwrap();
    graph.set_chart_symbol(ADA, "DOT".to_owned()).unwrap();
    undo(&mut graph);
    edits(&mut graph);
    let (replayed, results) = replay_all(&graph, RandomWalk::new(100.0));
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    assert_eq!(replayed.save(), graph.save(), "the graph and the history");
    let history = graph.save().history;
    assert_eq!(
        history.undo.len(),
        4,
        "the user's edit on top of the kept steps"
    );
    assert_eq!(history.redo.len(), 1, "the undone edit");
}

#[test]
fn a_repair_is_refused_after_an_edit_an_undo_or_a_group() {
    let mut edited = load(&saved());
    edited.set_chart_symbol(BTC, "DOGE".to_owned()).unwrap();
    assert_eq!(edited.begin_repair(), Err(RepairError::Edited), "an edit");
    assert_eq!(edited.end_repair(), Repaired::default(), "none is open");

    let mut undone = load(&saved());
    undo(&mut undone);
    assert_eq!(undone.begin_repair(), Err(RepairError::Edited), "an undo");

    let mut redone = load(&saved());
    redo(&mut redone);
    assert_eq!(redone.begin_repair(), Err(RepairError::Edited), "a redo");

    let mut grouped = load(&saved());
    let loaded = grouped.edits.len();
    grouped.begin_group();
    assert_eq!(grouped.begin_repair(), Err(RepairError::Edited), "a group");
    grouped.end_repair();
    assert_eq!(
        grouped.edits.split_off(loaded),
        [HostEdit::BeginGroup { label: None }],
        "ending no repair leaves the user's group open"
    );

    let mut repaired = load(&saved());
    repaired.begin_repair().unwrap();
    assert_eq!(
        repaired.begin_repair(),
        Err(RepairError::Open),
        "one is open"
    );
    repaired.end_repair();
    repair(&mut repaired);
    assert_eq!(
        repaired.begin_repair(),
        Ok(()),
        "a repair's edits are no edits of the user's"
    );

    let mut new = Graph::new();
    assert_eq!(new.begin_repair(), Ok(()), "a new graph has no edits yet");
}

#[test]
fn undo_and_redo_walk_nothing_in_a_repair() {
    let mut graph = load(&saved());
    graph.begin_repair().unwrap();
    assert!(graph.add_window(WindowId(1)));
    assert!(!graph.can_undo(), "no undo");
    assert!(!graph.can_redo(), "no redo");
    let mut nodes = factory(RandomWalk::new(100.0));
    assert_eq!(
        graph.undo(&mut nodes).map(|walked| walked.is_step()),
        Ok(false)
    );
    assert_eq!(
        graph.redo(&mut nodes).map(|walked| walked.is_step()),
        Ok(false)
    );
    assert!(graph.has_window(WindowId(1)), "the repair's edit stays");
    graph.end_repair();
    assert!(graph.can_undo(), "the saved steps");
    assert!(graph.can_redo(), "the saved step to redo");
}

#[test]
fn a_save_in_a_repair_saves_the_history_it_leaves() {
    let mut graph = load(&saved());
    graph.begin_repair().unwrap();
    graph.add_chart(hourly("ADA", RIGHT)).unwrap();
    assert_eq!(
        graph.save().history,
        floored(2),
        "without the repair's step, and floored at the add of RIGHT"
    );
    graph.end_repair();
    assert_eq!(graph.save().history, floored(2));
}

#[test]
fn ending_a_repair_ends_its_groups() {
    let mut graph = load(&saved());
    let loaded = graph.edits.len();
    graph.begin_repair().unwrap();
    graph.begin_group();
    graph.begin_group();
    graph.add_chart(hourly("ADA", RIGHT)).unwrap();
    graph.end_repair();
    let journaled = graph.edits.split_off(loaded);
    assert_eq!(
        journaled.get(3..5),
        Some(&[HostEdit::EndGroup, HostEdit::EndGroup][..]),
        "{journaled:?}"
    );
    assert!(
        matches!(journaled.last(), Some(HostEdit::SetHistory { .. })),
        "then the history the repair leaves"
    );
    assert_eq!(
        graph.begin_repair(),
        Ok(()),
        "a group in a repair is no edit of the user's"
    );
    graph.end_repair();
    graph.set_chart_symbol(BTC, "DOGE".to_owned()).unwrap();
    undo(&mut graph);
    assert_eq!(
        symbols(&graph),
        [
            (0, "BTC".to_owned()),
            (1, "SOL".to_owned()),
            (2, "ADA".to_owned())
        ],
        "the user's edit is a step of its own"
    );
}

#[test]
fn a_repair_without_edits_leaves_the_journal_and_the_history() {
    let mut graph = load(&saved());
    let loaded = graph.edits.len();
    let revision = graph.revision();
    graph.begin_repair().unwrap();
    graph.begin_group();
    graph.end_group();
    assert_eq!(graph.end_repair(), Repaired::default());
    assert_eq!(
        graph.edits.split_off(loaded),
        [HostEdit::BeginGroup { label: None }, HostEdit::EndGroup],
        "no history set"
    );
    assert_eq!(graph.revision(), revision, "nothing changed");
    assert_eq!(graph.save().history, saved().history);
}

#[test]
fn a_repair_hands_out_ids_above_the_historys() {
    // The user added chart 2 and series 0, then undid both, so the steps to redo name them.
    let mut graph = two_charts();
    graph.add_chart(hourly("ADA", RIGHT)).unwrap();
    graph.add_series(line(1, None, &[])).unwrap();
    undo(&mut graph);
    undo(&mut graph);
    let mut loaded = load(&graph.save());
    loaded.begin_repair().unwrap();
    assert_eq!(loaded.add_chart(hourly("DOT", RIGHT)), Ok(ChartId(3)));
    assert_eq!(loaded.add_series(line(2, None, &[])), Ok(SeriesId(1)));
    loaded.end_repair();
    redo(&mut loaded);
    redo(&mut loaded);
    assert_eq!(
        series(&loaded),
        [0, 1],
        "the redo puts the user's series back at its saved place, below the repair's"
    );
    assert_eq!(symbols(&loaded).get(2), Some(&(2, "ADA".to_owned())));
    edits(&mut loaded);
    let (replayed, results) = replay_all(&loaded, RandomWalk::new(100.0));
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    assert_eq!(
        replayed.save(),
        loaded.save(),
        "the replay hands out the same ids"
    );
}

#[test]
fn a_group_abandoned_in_a_repair_takes_back_only_its_edits() {
    let mut graph = load(&saved());
    graph.begin_repair().unwrap();
    graph.add_chart(hourly("ADA", RIGHT)).unwrap();
    graph.begin_group();
    graph.add_series(line(9, None, &[on(ADA, 0)])).unwrap();
    assert_eq!(
        graph.abandon_group(&mut factory(RandomWalk::new(100.0))),
        Ok(Walked::Step {
            app_edits: Vec::new(),
            label: None,
        })
    );
    graph.end_repair();
    assert_eq!(series(&graph), [0], "the abandoned series went");
    assert_eq!(symbols(&graph).len(), 3, "the chart stayed");
    assert_eq!(graph.save().history, floored(2));
}

#[test]
fn a_history_dropped_in_a_repair_stays_dropped() {
    let mut graph = load(&removed_jitter());
    graph.begin_repair().unwrap();
    graph.add_window(WindowId(1));
    assert!(graph.check_history(&upgraded()).is_some(), "the old jitter");
    graph.end_repair();
    assert_eq!(graph.save().history, SavedHistory::default());
}

/// A history of one step to undo, `undo`, and one to redo, `redo`.
fn one_each(undo: SavedEdit, redo: SavedEdit) -> SavedHistory {
    SavedHistory {
        undo: vec![SavedStep {
            edits: vec![undo],
            label: None,
        }],
        redo: vec![SavedStep {
            edits: vec![redo],
            label: None,
        }],
    }
}

/// Whether a repair of `edit`, which `inverse` takes back, drops a step of `step` to undo and
/// one to redo.
fn drops_taken_back(edit: &HostEdit, inverse: &[SavedEdit], step: &SavedEdit) -> bool {
    let history = one_each(step.clone(), step.clone());
    let mut repair = Repair::new(history.clone());
    repair.note(edit, inverse);
    let kept = repair.floored(&mut |_| false);
    assert_eq!(kept.undo.len(), kept.redo.len(), "both or neither");
    kept != history
}

/// Whether a repair of `edit` drops a step of `step` to undo and one to redo.
fn drops(edit: &HostEdit, step: &SavedEdit) -> bool {
    drops_taken_back(edit, &[], step)
}

#[test]
#[expect(clippy::too_many_lines, reason = "one short case per kind of edit")]
fn a_step_is_dropped_if_it_names_what_the_repair_named_or_removes_what_it_needs() {
    let node = NodeId(3);
    let walk = SavedNode {
        id: node,
        description: describe("walk"),
    };
    let layer = |scope| SettingsLayer {
        scope,
        version: 1,
        values: Vec::new(),
    };
    let add_series = |id, series| HostEdit::AddSeries {
        id: SeriesId(id),
        at: 0,
        series: Box::new(series),
    };
    let on_eth = line(0, Some(Owner::Chart(BTC)), &[on(ETH, 0)]);
    let drawing = super::drawing_tests::on(BTC, 0, &[]);
    let wire = Connection::forward(NodeId(0).output(0), node.input(0));
    let cases: Vec<(&str, HostEdit, SavedEdit, bool)> = vec![
        (
            "a series needs its placement's chart",
            add_series(5, on_eth.clone()),
            SavedEdit::RemoveChart { id: ETH },
            true,
        ),
        (
            "and its owner",
            add_series(5, on_eth.clone()),
            SavedEdit::RemoveChart { id: BTC },
            true,
        ),
        (
            "a chart it needs can change",
            add_series(5, on_eth.clone()),
            SavedEdit::SetChart {
                id: ETH,
                chart: hourly("SOL", RIGHT),
            },
            false,
        ),
        (
            "a series it set",
            HostEdit::SetSeries {
                id: SeriesId(5),
                series: Box::new(on_eth.clone()),
            },
            SavedEdit::RemoveSeries { id: SeriesId(5) },
            true,
        ),
        (
            "a chart needs its window",
            HostEdit::AddChart {
                id: ADA,
                chart: hourly("ADA", RIGHT),
            },
            SavedEdit::RemoveWindow { id: RIGHT },
            true,
        ),
        (
            "a chart it changed",
            HostEdit::SetChart {
                id: ETH,
                chart: hourly("SOL", RIGHT),
            },
            SavedEdit::SetChart {
                id: ETH,
                chart: hourly("ETH", RIGHT),
            },
            true,
        ),
        (
            "a chart it removed",
            HostEdit::RemoveChart { id: ETH },
            SavedEdit::SetChart {
                id: ETH,
                chart: hourly("ETH", RIGHT),
            },
            true,
        ),
        (
            "an owner",
            HostEdit::SetOwner {
                node,
                owner: Some(Owner::Chart(ETH)),
            },
            SavedEdit::RemoveChart { id: ETH },
            true,
        ),
        (
            "an owned node",
            HostEdit::SetOwner { node, owner: None },
            SavedEdit::Remove { node },
            true,
        ),
        (
            "a layer's scope",
            HostEdit::SetLayer {
                key: b"k".to_vec(),
                layer: layer(LayerScope::Node(node)),
            },
            SavedEdit::Remove { node },
            true,
        ),
        (
            "a layer's key",
            HostEdit::SetLayer {
                key: b"k".to_vec(),
                layer: layer(LayerScope::Workspace),
            },
            SavedEdit::RemoveLayer { key: b"k".to_vec() },
            true,
        ),
        (
            "another layer",
            HostEdit::RemoveLayer { key: b"k".to_vec() },
            SavedEdit::RemoveLayer { key: b"j".to_vec() },
            false,
        ),
        (
            "a removed layer",
            HostEdit::RemoveLayer { key: b"k".to_vec() },
            SavedEdit::SetLayer {
                key: b"k".to_vec(),
                layer: layer(LayerScope::Workspace),
            },
            true,
        ),
        (
            "a wire's input",
            HostEdit::Connect {
                from: NodeId(0).output(0),
                to: node.input(0),
            },
            SavedEdit::Disconnect {
                input: node.input(0),
            },
            true,
        ),
        (
            "a feedback wire's output",
            HostEdit::ConnectFeedback {
                from: NodeId(0).output(0),
                to: node.input(0),
            },
            SavedEdit::Remove { node: NodeId(0) },
            true,
        ),
        (
            "a disconnected input",
            HostEdit::Disconnect {
                input: node.input(0),
            },
            SavedEdit::Connect(wire),
            true,
        ),
        (
            "a replaced node",
            HostEdit::Replace {
                node,
                description: describe("walk"),
            },
            SavedEdit::Replace { node: walk.clone() },
            true,
        ),
        (
            "a restarted node",
            HostEdit::Restart { node: NodeId(0) },
            SavedEdit::Restart {
                node: NodeId(1),
                nodes: vec![SavedNode {
                    id: NodeId(0),
                    description: describe("walk"),
                }],
            },
            true,
        ),
        (
            "a removed node",
            HostEdit::Remove { node },
            SavedEdit::Restore { node: walk.clone() },
            true,
        ),
        (
            "a drawing",
            HostEdit::AddDrawing {
                id: DrawingId(4),
                drawing,
            },
            SavedEdit::RemoveDrawing { id: DrawingId(4) },
            true,
        ),
        (
            "a window",
            HostEdit::AddWindow { id: WindowId(7) },
            SavedEdit::RemoveWindow { id: WindowId(7) },
            true,
        ),
        (
            "a removed series shifts the positions of adds",
            HostEdit::RemoveSeries { id: SeriesId(5) },
            SavedEdit::AddSeries {
                id: SeriesId(6),
                at: 1,
                series: line(0, None, &[]),
            },
            true,
        ),
        (
            "and of moves",
            HostEdit::MoveSeries {
                id: SeriesId(5),
                to: 0,
            },
            SavedEdit::MoveSeries {
                id: SeriesId(6),
                to: 1,
            },
            true,
        ),
        (
            "but not of changes",
            HostEdit::RemoveSeries { id: SeriesId(5) },
            SavedEdit::SetSeries {
                id: SeriesId(6),
                series: line(0, None, &[]),
            },
            false,
        ),
        (
            "an added series moves none",
            add_series(5, line(0, None, &[])),
            SavedEdit::MoveSeries {
                id: SeriesId(6),
                to: 1,
            },
            false,
        ),
        (
            "an app edit names nothing",
            HostEdit::App(AppEdit::default()),
            SavedEdit::Remove { node },
            false,
        ),
        (
            "an added node is new",
            HostEdit::Add {
                node: NodeId(9),
                description: describe("walk"),
            },
            SavedEdit::Remove { node },
            false,
        ),
    ];
    for (case, edit, step, dropped) in cases {
        assert_eq!(drops(&edit, &step), dropped, "{case}");
    }
}

#[test]
fn a_step_is_dropped_if_it_names_a_connection_the_repair_dropped() {
    let (walk, jitter, last) = (NodeId(0), NodeId(1), NodeId(2));
    let saved = |id| SavedNode {
        id,
        description: describe("walk"),
    };
    let removed_walk = [
        SavedEdit::Restore { node: saved(walk) },
        SavedEdit::Connect(Connection::forward(walk.output(0), jitter.input(0))),
    ];
    assert!(
        drops_taken_back(
            &HostEdit::Remove { node: walk },
            &removed_walk,
            &SavedEdit::Disconnect {
                input: jitter.input(0)
            },
        ),
        "the remove dropped the wire into the jitter"
    );
    let replaced_jitter = [
        SavedEdit::Replace {
            node: saved(jitter),
        },
        SavedEdit::Connect(Connection::forward(jitter.output(0), last.input(0))),
    ];
    assert!(
        drops_taken_back(
            &HostEdit::Replace {
                node: jitter,
                description: describe("walk"),
            },
            &replaced_jitter,
            &SavedEdit::Disconnect {
                input: last.input(0)
            },
        ),
        "the replace dropped the wire into the last node"
    );
}

#[test]
fn a_saved_connection_is_dropped_after_the_repair_makes_one() {
    let walk = NodeId(0);
    let untouched = Connection::forward(NodeId(7).output(0), NodeId(8).input(0));
    assert!(
        drops(
            &HostEdit::Connect {
                from: walk.output(0),
                to: NodeId(9).input(0),
            },
            &SavedEdit::Connect(untouched),
        ),
        "a saved connection could close a cycle through the repair's"
    );
    assert!(
        drops(
            &HostEdit::ConnectFeedback {
                from: walk.output(0),
                to: NodeId(9).input(0),
            },
            &SavedEdit::Connect(untouched),
        ),
        "and through a feedback one"
    );
    assert!(
        !drops(
            &HostEdit::Disconnect {
                input: NodeId(9).input(0)
            },
            &SavedEdit::Connect(untouched),
        ),
        "a disconnect closes no cycle"
    );
}

#[test]
fn a_first_undo_after_a_repair_that_drops_a_wire_does_not_fail() {
    // The user's latest step connected the walk to the spare; the repair removes the walk,
    // which drops that wire.
    let (mut graph, [walk, _, _, spare]) = chain();
    graph.connect(walk.output(0), spare.input(0)).unwrap();
    let mut loaded = load(&graph.save());
    loaded.begin_repair().unwrap();
    assert!(loaded.remove(walk));
    let repaired = loaded.end_repair();
    assert_eq!(
        repaired.undo_dropped, 7,
        "every step: the latest names the spare"
    );
    assert_eq!(
        loaded
            .undo(&mut factory(RandomWalk::new(100.0)))
            .map(|walked| walked.is_step()),
        Ok(false),
        "nothing to undo, and no undo that diverges"
    );
}

#[test]
fn the_floor_is_the_first_step_that_clashes() {
    let clashing = SavedEdit::RemoveChart { id: ETH };
    let clean = SavedEdit::RemoveChart { id: BTC };
    let step = |edit: SavedEdit| SavedStep {
        edits: vec![edit],
        label: None,
    };
    let history = SavedHistory {
        undo: vec![
            step(clean.clone()),
            step(clashing.clone()),
            step(clean.clone()),
        ],
        redo: vec![step(clean.clone()), step(clashing), step(clean.clone())],
    };
    let mut repair = Repair::new(history);
    repair.note(
        &HostEdit::AddChart {
            id: ADA,
            chart: hourly("ADA", RIGHT),
        },
        &[],
    );
    repair.note(
        &HostEdit::SetChart {
            id: ETH,
            chart: hourly("SOL", RIGHT),
        },
        &[],
    );
    assert_eq!(
        repair.floored(&mut |_| false),
        SavedHistory {
            undo: vec![step(clean.clone())],
            redo: vec![step(clean.clone())],
        },
        "the latest to undo and the next to redo"
    );
    assert_eq!(
        repair.floored(&mut |step| step.first() == Some(&clean)),
        SavedHistory::default(),
        "a step the host says clashes"
    );
}

#[test]
fn repair_errors_explain_themselves() {
    assert_eq!(
        RepairError::Edited.to_string(),
        "the graph has been edited since it was loaded, so it can't be repaired outside the \
         undo history"
    );
    assert_eq!(RepairError::Open.to_string(), "a repair is open already");
}

#[test]
fn a_host_can_drop_steps_its_own_state_no_longer_fits() {
    let mut graph = load(&saved());
    graph.begin_repair().unwrap();
    let repaired = graph.end_repair_with(|step| {
        step.iter()
            .any(|edit| matches!(edit, SavedEdit::RemoveSeries { .. }))
    });
    assert_eq!(
        repaired,
        Repaired {
            undo_dropped: 6,
            redo_dropped: 0,
        },
        "the series' add and every step before it, though the repair made no edit"
    );
    assert_eq!(graph.save().history, floored(6));
    assert!(
        matches!(edits(&mut graph).last(), Some(HostEdit::SetHistory { .. })),
        "journaled, so a replay needs no predicate"
    );
}

#[test]
fn an_abandoned_group_in_a_repair_drops_no_step_for_its_edits() {
    let mut graph = load(&saved());
    graph.begin_repair().unwrap();
    graph.begin_group();
    graph
        .add_series(line(9, Some(Owner::Chart(ETH)), &[on(ETH, 0)]))
        .unwrap();
    assert_eq!(
        graph.abandon_group(&mut factory(RandomWalk::new(100.0))),
        Ok(Walked::Step {
            app_edits: Vec::new(),
            label: None,
        })
    );
    assert!(graph.add_window(WindowId(1)));
    assert_eq!(
        graph.end_repair(),
        Repaired::default(),
        "the abandoned series needed ETH, and is gone"
    );
    assert_eq!(graph.save().history, saved().history);
}

#[test]
fn the_steps_the_undo_limit_trims_count_as_dropped() {
    let mut graph = load(&saved());
    graph.begin_repair().unwrap();
    assert!(graph.add_window(WindowId(1)));
    graph.set_undo_limit(1);
    assert_eq!(
        graph.end_repair(),
        Repaired {
            undo_dropped: 6,
            redo_dropped: 0,
        }
    );
    assert_eq!(graph.save().history, floored(6));
}

#[test]
fn a_step_closes_the_repair_window() {
    let mut graph = load(&saved());
    graph.step(Timestamp(1)).unwrap();
    assert_eq!(graph.begin_repair(), Err(RepairError::Edited));

    let mut repairing = load(&saved());
    repairing.begin_repair().unwrap();
    repairing.step(Timestamp(1)).unwrap();
    assert!(repairing.add_window(WindowId(1)), "the open repair goes on");
    repairing.end_repair();
    assert_eq!(repairing.begin_repair(), Err(RepairError::Edited));
}

#[test]
fn an_abandoned_outer_group_takes_back_what_its_inner_groups_named() {
    let mut graph = load(&saved());
    graph.begin_repair().unwrap();
    graph.begin_group();
    graph.set_chart_symbol(ETH, "DOT".to_owned()).unwrap();
    graph.begin_group();
    graph.end_group();
    assert_eq!(
        graph.abandon_group(&mut factory(RandomWalk::new(100.0))),
        Ok(Walked::Step {
            app_edits: Vec::new(),
            label: None,
        })
    );
    assert_eq!(
        graph.end_repair(),
        Repaired::default(),
        "the symbol is back, so ETH's saved steps still apply"
    );
    assert_eq!(graph.save().history, saved().history);
}

#[test]
fn an_abandoned_group_in_a_repair_returns_its_app_edits_and_replays_alike() {
    let mut graph = load(&saved());
    graph.begin_repair().unwrap();
    graph.begin_group();
    graph.app_edit(AppEdit {
        apply: b"add pane".to_vec(),
        take_back: b"remove pane".to_vec(),
    });
    graph
        .add_series(line(9, Some(Owner::Chart(ETH)), &[on(ETH, 0)]))
        .unwrap();
    graph.app_edit(AppEdit {
        apply: b"place".to_vec(),
        take_back: b"unplace".to_vec(),
    });
    assert_eq!(
        graph.abandon_group(&mut factory(RandomWalk::new(100.0))),
        Ok(Walked::Step {
            app_edits: vec![b"unplace".to_vec(), b"remove pane".to_vec()],
            label: None,
        }),
        "app edits come back in reverse order inside a repair"
    );
    assert_eq!(
        graph.end_repair(),
        Repaired::default(),
        "abandoned edits drop no saved step"
    );
    assert_eq!(graph.save().history, saved().history);
    graph.step(Timestamp(10)).unwrap();
    let (replayed, results) = replay_all(&graph, RandomWalk::new(100.0));
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    assert_eq!(replayed.save(), graph.save());
}

#[test]
fn a_failed_abandon_in_a_repair_keeps_its_clashes() {
    let (graph, [walk, ..]) = chain();
    let mut loaded = load(&graph.save());
    loaded.begin_repair().unwrap();
    loaded.begin_group();
    assert!(loaded.remove(walk), "removed walk inside repair group");
    let mut broken = |_: &NodeDescription| -> Result<Box<dyn Node>, NodeError> {
        Err(NodeError {
            message: "out of memory".to_owned(),
        })
    };
    assert!(
        matches!(
            loaded.abandon_group(&mut broken),
            Err(AbandonError::Undo(UndoError::Build { .. }))
        ),
        "failed abandon leaves the remove made"
    );
    let repaired = loaded.end_repair();
    assert!(
        repaired.undo_dropped > 0,
        "clashes from the kept remove drop the saved steps that depended on walk"
    );
}
