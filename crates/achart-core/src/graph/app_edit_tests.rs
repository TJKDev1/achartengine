//! Tests of app edits in the undo history: bytes the graph records in a group and hands back
//! on undo and redo, which a replay records and never applies (ADR 0065, #317).

use super::chart_tests::edits;
use super::replay_tests::{RandomWalk, describe, factory, replay_all};
use super::undo_tests::{as_orders, chain, shape};
use super::{AbandonError, AppEdit, Graph, Node, NodeError, SavedEdit, UndoError, Walked};
use crate::chart::{ChartState, Owner, WindowId};
use crate::column::Timestamp;
use crate::description::NodeDescription;
use crate::journal::HostEdit;
use crate::layer::{LayerScope, SettingsLayer};
use crate::series::{AxisId, PaneId, Placement, Series};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

/// The app edits `walked` hands back, which must be a step.
fn app_edits(walked: Result<Walked, UndoError>) -> Vec<Vec<u8>> {
    match walked {
        Ok(Walked::Step { app_edits, .. }) => app_edits,
        other => panic!("not a step: {other:?}"),
    }
}

/// The app edits an undo of `graph` hands back, which must take a step.
fn undo(graph: &mut Graph) -> Vec<Vec<u8>> {
    app_edits(graph.undo(&mut factory(RandomWalk::new(100.0))))
}

/// The app edits a redo of `graph` hands back, which must take a step.
fn redo(graph: &mut Graph) -> Vec<Vec<u8>> {
    app_edits(graph.redo(&mut factory(RandomWalk::new(100.0))))
}

/// `text` as bytes.
fn bytes(text: &str) -> Vec<u8> {
    text.as_bytes().to_vec()
}

/// An app edit `apply` takes back with `take_back`.
fn app_edit(apply: &str, take_back: &str) -> AppEdit {
    AppEdit {
        apply: bytes(apply),
        take_back: bytes(take_back),
    }
}

#[test]
fn an_app_edit_is_a_step_an_undo_hands_back() {
    let mut graph = Graph::new();
    let revision = graph.revision();
    graph.app_edit(app_edit("split", "unsplit"));
    assert!(graph.revision() > revision, "the history changed");
    assert_eq!(
        edits(&mut graph),
        vec![HostEdit::App(app_edit("split", "unsplit"))],
        "the journal marks it"
    );
    assert_eq!(
        undo(&mut graph),
        vec![bytes("unsplit")],
        "an undo takes it back"
    );
    assert_eq!(
        redo(&mut graph),
        vec![bytes("split")],
        "a redo makes it again"
    );
    assert_eq!(undo(&mut graph), vec![bytes("unsplit")], "and again");
    assert_eq!(
        graph.undo(&mut factory(RandomWalk::new(100.0))),
        Ok(Walked::Nothing),
        "nothing before it"
    );
}

#[test]
fn a_step_without_app_edits_hands_back_a_step_with_none() {
    let mut graph = Graph::new();
    assert!(graph.add_window(WindowId(0)), "window added");
    let chart = ChartState {
        symbol: alloc::string::String::new(),
        timeframe: alloc::string::String::new(),
        window: WindowId(0),
    };
    assert_eq!(graph.add_chart(chart), Ok(crate::ChartId(0)));
    graph.add_drawing(super::drawing_tests::line(&[])).unwrap();
    assert_eq!(
        graph.undo(&mut factory(RandomWalk::new(100.0))),
        Ok(Walked::Step {
            app_edits: Vec::new(),
            label: None,
        })
    );
}

/// Adds an indicator as one group: a new pane, the node, its connection from `walk`, and its
/// series placed in the pane, as the app would. Returns the graph, with the walk as node 0
/// and the indicator as node 1.
fn with_rsi() -> Graph {
    let mut graph = Graph::new();
    let mut nodes = factory(RandomWalk::new(100.0));
    let walk = graph.add_described(describe("walk"), &mut nodes).unwrap();
    graph.begin_group();
    graph.app_edit(app_edit("add pane", "remove pane"));
    let rsi = graph.add_described(describe("jitter"), &mut nodes).unwrap();
    graph.connect(walk.output(0), rsi.input(0)).unwrap();
    graph.app_edit(app_edit("place series", "unplace series"));
    graph.end_group();
    graph
}

#[test]
fn adding_an_indicator_is_one_step_with_its_app_edits() {
    let mut graph = with_rsi();
    assert_eq!(
        undo(&mut graph),
        vec![bytes("unplace series"), bytes("remove pane")],
        "one undo hands back both, the latest first"
    );
    assert_eq!(graph.descriptions().count(), 1, "and removes the indicator");
    assert_eq!(
        redo(&mut graph),
        vec![bytes("add pane"), bytes("place series")],
        "a redo hands them back in the order they were made"
    );
    assert_eq!(graph.descriptions().count(), 2, "with the indicator");
}

#[test]
fn an_undo_in_an_open_group_hands_back_its_app_edits() {
    let mut graph = Graph::new();
    graph.begin_group();
    graph.app_edit(app_edit("drag", "drag back"));
    assert_eq!(undo(&mut graph), vec![bytes("drag back")]);
    graph.end_group();
    assert_eq!(redo(&mut graph), vec![bytes("drag")]);
}

// The graph never applies an app edit, so no test can see a replay apply none.
#[test]
fn a_replay_records_app_edits_in_the_history() {
    let mut graph = with_rsi();
    undo(&mut graph);
    redo(&mut graph);
    graph.app_edit(app_edit("move divider", "move it back"));
    undo(&mut graph);
    graph.step(Timestamp(10)).unwrap();
    let (mut replayed, results) = replay_all(&graph, RandomWalk::new(100.0));
    assert_eq!(results, vec![Ok(())], "the replay makes every edit");
    assert_eq!(
        replayed.save().history,
        graph.save().history,
        "and builds the same history"
    );
    assert_eq!(
        redo(&mut replayed),
        redo(&mut graph),
        "which hands back the same"
    );
    assert_eq!(undo(&mut replayed), undo(&mut graph));
    assert_eq!(undo(&mut replayed), undo(&mut graph));
}

#[test]
fn a_save_keeps_app_edits_in_the_history() {
    let graph = with_rsi();
    let saved = graph.save();
    assert!(
        saved
            .history
            .undo
            .iter()
            .flat_map(|step| &step.edits)
            .any(|edit| matches!(
                edit,
                SavedEdit::App(edit) if *edit == app_edit("remove pane", "add pane")
            )),
        "the step keeps what takes the pane back"
    );
    let mut nodes = factory(RandomWalk::new(100.0));
    let mut loaded = Graph::load(&saved, &mut nodes).unwrap();
    assert!(
        loaded.history_dropped.is_none(),
        "an app edit fits any graph"
    );
    assert_eq!(
        undo(&mut loaded.graph),
        vec![bytes("unplace series"), bytes("remove pane")],
        "an undo after a load hands them back"
    );
}

#[test]
fn an_app_edit_reads_as_a_sentence() {
    let edit = HostEdit::App(app_edit("abc", ""));
    assert_eq!(edit.to_string(), "record an app edit of 3 bytes");
}

#[test]
fn app_edits_in_nested_groups_are_one_step() {
    let mut graph = Graph::new();
    graph.begin_group();
    graph.app_edit(app_edit("a", "undo a"));
    graph.begin_group();
    graph.app_edit(app_edit("b", "undo b"));
    graph.end_group();
    graph.app_edit(app_edit("c", "undo c"));
    graph.end_group();
    assert_eq!(
        undo(&mut graph),
        vec![bytes("undo c"), bytes("undo b"), bytes("undo a")]
    );
    assert_eq!(redo(&mut graph), vec![bytes("a"), bytes("b"), bytes("c")]);
    assert_eq!(
        graph.undo(&mut factory(RandomWalk::new(100.0))),
        Ok(Walked::Step {
            app_edits: vec![bytes("undo c"), bytes("undo b"), bytes("undo a")],
            label: None,
        }),
        "the inner group is no step of its own"
    );
    assert_eq!(
        graph.undo(&mut factory(RandomWalk::new(100.0))),
        Ok(Walked::Nothing)
    );
}

#[test]
fn with_no_history_an_app_edit_is_not_kept() {
    let mut graph = Graph::new();
    graph.set_undo_limit(0);
    graph.app_edit(app_edit("split", "unsplit"));
    assert_eq!(
        graph.undo(&mut factory(RandomWalk::new(100.0))),
        Ok(Walked::Nothing)
    );
}

#[test]
fn an_app_edit_clears_what_could_be_redone() {
    let mut graph = Graph::new();
    graph.app_edit(app_edit("split", "unsplit"));
    undo(&mut graph);
    graph.app_edit(app_edit("move divider", "move it back"));
    assert_eq!(
        graph.redo(&mut factory(RandomWalk::new(100.0))),
        Ok(Walked::Nothing)
    );
    assert_eq!(undo(&mut graph), vec![bytes("move it back")]);
}

#[test]
fn an_app_edit_between_two_replaces_comes_back_with_the_first_description() {
    let (mut graph, [_, jitter, ..]) = chain();
    let before = shape(&graph);
    let mut nodes = factory(RandomWalk::new(100.0));
    graph.begin_group();
    graph.replace(jitter, describe("walk"), &mut nodes).unwrap();
    graph.app_edit(app_edit("restyle", "style back"));
    graph
        .replace(jitter, describe("orders"), &mut nodes)
        .unwrap();
    graph.end_group();
    assert_eq!(undo(&mut graph), vec![bytes("style back")]);
    assert_eq!(shape(&graph), before, "the jitter is back, with its wires");
    assert_eq!(redo(&mut graph), vec![bytes("restyle")]);
    assert_eq!(
        graph
            .descriptions()
            .find(|(id, _)| *id == jitter)
            .map(|(_, description)| description.kind.as_str()),
        Some("orders"),
        "the redo makes both replaces"
    );
}

#[test]
fn an_undo_that_diverges_hands_back_the_app_edits_it_walked() {
    let (mut graph, [_, jitter, ..]) = chain();
    graph.begin_group();
    graph.app_edit(app_edit("first", "undo first"));
    assert!(graph.remove(jitter));
    graph.app_edit(app_edit("second", "undo second"));
    graph.end_group();
    // A loaded history keeps no ports, so the jitter built as orders gets past the build and
    // the connect out of it fails part-way through the step.
    let mut nodes = factory(RandomWalk::new(100.0));
    let mut loaded = Graph::load(&graph.save(), &mut nodes).unwrap().graph;
    let error = loaded.undo(&mut as_orders).unwrap_err();
    assert!(
        matches!(
            &error,
            UndoError::Diverged { app_edits, .. } if *app_edits == vec![bytes("undo second")]
        ),
        "only the app edit before the failed edit: {error:?}"
    );
    assert!(!loaded.can_undo(), "the history is cleared");
}

/// Abandons the innermost group of `graph` using the standard test factory.
fn abandon(graph: &mut Graph) -> Result<Walked, AbandonError> {
    graph.abandon_group(&mut factory(RandomWalk::new(100.0)))
}

#[test]
fn abandoning_a_group_returns_app_edits_in_reverse_order() {
    let mut graph = Graph::new();
    graph.begin_group();
    assert!(graph.add_window(WindowId(0)), "graph edit only");
    assert_eq!(
        abandon(&mut graph),
        Ok(Walked::Step {
            app_edits: Vec::new(),
            label: None,
        }),
        "zero app edits returns an empty step"
    );

    graph.begin_group();
    graph.app_edit(app_edit("add pane", "remove pane"));
    assert_eq!(
        abandon(&mut graph),
        Ok(Walked::Step {
            app_edits: vec![bytes("remove pane")],
            label: None,
        }),
        "one app edit returns its take_back"
    );
    assert!(!graph.can_undo(), "nothing stays to undo");
    assert!(!graph.can_redo(), "nothing stays to redo");

    graph.begin_group();
    graph.app_edit(app_edit("a", "undo a"));
    graph.app_edit(app_edit("b", "undo b"));
    graph.app_edit(app_edit("c", "undo c"));
    let abandoned = abandon(&mut graph);

    let mut closed = Graph::new();
    closed.begin_group();
    closed.app_edit(app_edit("a", "undo a"));
    closed.app_edit(app_edit("b", "undo b"));
    closed.app_edit(app_edit("c", "undo c"));
    closed.end_group();
    assert_eq!(
        abandoned,
        Ok(Walked::Step {
            app_edits: vec![bytes("undo c"), bytes("undo b"), bytes("undo a")],
            label: None,
        }),
        "multiple app edits return latest first"
    );
    assert_eq!(
        abandoned.unwrap(),
        closed.undo(&mut factory(RandomWalk::new(100.0))).unwrap(),
        "matches undo's Walked"
    );
}

/// A line series owned by `chart`, bound to `input`, placed on pane 1.
fn line_series(input: crate::OutputPort, chart: crate::ChartId) -> Series {
    Series {
        settings_version: None,
        kind: "chart.line".to_owned(),
        settings: vec![1],
        inputs: vec![input],
        owner: Some(Owner::Chart(chart)),
        placements: vec![Placement {
            chart,
            pane: PaneId(1),
            axis: AxisId(0),
        }],
    }
}

#[test]
fn abandoning_a_mixed_group_restores_graph_and_returns_app_edits() {
    let mut graph = Graph::with_seed(7);
    let mut nodes = factory(RandomWalk::new(100.0));
    assert!(graph.add_window(WindowId(0)), "window added");
    let chart = graph
        .add_chart(ChartState {
            symbol: "BTC".to_owned(),
            timeframe: "1h".to_owned(),
            window: WindowId(0),
        })
        .unwrap();
    let walk = graph.add_described(describe("walk"), &mut nodes).unwrap();
    graph.app_edit(app_edit("before", "undo before"));
    let before = graph.save();

    graph.begin_group();
    graph.app_edit(app_edit("add pane", "remove pane"));
    let jitter = graph.add_described(describe("jitter"), &mut nodes).unwrap();
    graph.connect(walk.output(0), jitter.input(0)).unwrap();
    let series = graph
        .add_series(line_series(jitter.output(0), chart))
        .unwrap();
    let layer = SettingsLayer {
        scope: LayerScope::Workspace,
        version: 1,
        values: vec![2],
    };
    graph.set_layer(bytes("layer"), layer).unwrap();
    graph.set_chart_symbol(chart, "ETH".to_owned()).unwrap();
    graph.app_edit(app_edit("place series", "unplace series"));
    assert_eq!(
        graph.abandon_group(&mut nodes),
        Ok(Walked::Step {
            app_edits: vec![bytes("unplace series"), bytes("remove pane")],
            label: None,
        }),
        "both app edits come back in reverse order"
    );

    assert!(graph.description(jitter).is_none(), "node is gone");
    assert!(graph.series(series).is_none(), "series is gone");
    assert!(graph.layer(&bytes("layer")).is_none(), "layer is gone");
    assert_eq!(
        graph.chart(chart).map(|state| state.symbol.as_str()),
        Some("BTC"),
        "chart symbol is back"
    );
    assert_eq!(graph.save(), before, "whole saved graph and history match");
    assert!(!graph.can_redo(), "nothing to redo");
    assert_eq!(
        undo(&mut graph),
        vec![bytes("undo before")],
        "earlier step stays intact"
    );
}

#[test]
fn abandoning_empty_or_unopened_group_returns_nothing_and_keeps_redo() {
    let mut graph = Graph::new();
    graph.app_edit(app_edit("first", "undo first"));
    graph.app_edit(app_edit("second", "undo second"));
    assert_eq!(undo(&mut graph), vec![bytes("undo second")]);

    assert_eq!(
        abandon(&mut graph),
        Ok(Walked::Nothing),
        "no open group returns Nothing"
    );
    graph.begin_group();
    assert_eq!(
        abandon(&mut graph),
        Ok(Walked::Nothing),
        "empty open group returns Nothing"
    );
    graph.step(Timestamp(10)).unwrap();

    let (mut replayed, results) = replay_all(&graph, RandomWalk::new(100.0));
    assert_eq!(results, vec![Ok(())], "replay succeeds");
    assert_eq!(replayed.save().history, graph.save().history);
    assert_eq!(
        redo(&mut graph),
        vec![bytes("second")],
        "redo stack stayed intact"
    );
    assert_eq!(redo(&mut replayed), vec![bytes("second")]);
    assert_eq!(undo(&mut graph), vec![bytes("undo second")]);
    assert_eq!(undo(&mut replayed), vec![bytes("undo second")]);
    assert_eq!(undo(&mut graph), vec![bytes("undo first")]);
    assert_eq!(undo(&mut replayed), vec![bytes("undo first")]);
}

#[test]
fn abandoning_a_nested_group_returns_only_its_app_edits() {
    let mut graph = Graph::with_seed(3);
    let mut nodes = factory(RandomWalk::new(100.0));
    let walk = graph.add_described(describe("walk"), &mut nodes).unwrap();
    graph.begin_group();
    graph.app_edit(app_edit("outer 1", "undo outer 1"));
    let jitter = graph.add_described(describe("jitter"), &mut nodes).unwrap();
    graph.begin_group();
    graph.app_edit(app_edit("inner 1", "undo inner 1"));
    graph.connect(walk.output(0), jitter.input(0)).unwrap();
    graph.app_edit(app_edit("inner 2", "undo inner 2"));
    assert_eq!(
        graph.abandon_group(&mut nodes),
        Ok(Walked::Step {
            app_edits: vec![bytes("undo inner 2"), bytes("undo inner 1")],
            label: None,
        }),
        "only the inner group's app edits come back"
    );
    graph.app_edit(app_edit("outer 2", "undo outer 2"));
    graph.end_group();
    graph.step(Timestamp(10)).unwrap();

    assert!(graph.description(jitter).is_some(), "outer node stays");
    assert_eq!(graph.connections(jitter), [], "inner wire is gone");
    let (mut replayed, results) = replay_all(&graph, RandomWalk::new(100.0));
    assert_eq!(results, vec![Ok(())], "replay succeeds");
    assert_eq!(replayed.save(), graph.save(), "replay matches save");
    assert_eq!(
        undo(&mut graph),
        vec![bytes("undo outer 2"), bytes("undo outer 1")]
    );
    assert_eq!(
        undo(&mut replayed),
        vec![bytes("undo outer 2"), bytes("undo outer 1")]
    );
    assert_eq!(redo(&mut graph), vec![bytes("outer 1"), bytes("outer 2")]);
    assert_eq!(
        redo(&mut replayed),
        vec![bytes("outer 1"), bytes("outer 2")]
    );
}

#[test]
fn abandoning_after_undo_in_a_nested_group_takes_back_new_app_edits() {
    let mut graph = Graph::new();
    graph.begin_group();
    graph.app_edit(app_edit("outer", "undo outer"));
    graph.begin_group();
    graph.app_edit(app_edit("inner", "undo inner"));
    assert_eq!(
        undo(&mut graph),
        vec![bytes("undo inner"), bytes("undo outer")]
    );
    graph.app_edit(app_edit("after", "undo after"));
    assert_eq!(
        abandon(&mut graph),
        Ok(Walked::Step {
            app_edits: vec![bytes("undo after")],
            label: None,
        }),
        "the edit made after the undo is taken back"
    );
    graph.end_group();
    graph.step(Timestamp(10)).unwrap();

    assert!(!graph.can_undo(), "no step left to undo");
    let (replayed, results) = replay_all(&graph, RandomWalk::new(100.0));
    assert_eq!(results, vec![Ok(())], "replay succeeds");
    assert_eq!(replayed.save().history, graph.save().history);
    assert!(!replayed.can_undo(), "replay agrees");
}

#[test]
fn abandoning_with_app_edits_journals_and_replays_alike() {
    let mut graph = Graph::with_seed(9);
    let mut nodes = factory(RandomWalk::new(100.0));
    let walk = graph.add_described(describe("walk"), &mut nodes).unwrap();
    graph.app_edit(app_edit("before", "undo before"));
    graph.step(Timestamp(10)).unwrap();

    graph.begin_group();
    graph.app_edit(app_edit("add pane", "remove pane"));
    let jitter = graph.add_described(describe("jitter"), &mut nodes).unwrap();
    graph.connect(walk.output(0), jitter.input(0)).unwrap();
    graph.app_edit(app_edit("place", "unplace"));
    assert_eq!(
        graph.abandon_group(&mut nodes),
        Ok(Walked::Step {
            app_edits: vec![bytes("unplace"), bytes("remove pane")],
            label: None,
        })
    );
    graph.app_edit(app_edit("after", "undo after"));
    assert_eq!(undo(&mut graph), vec![bytes("undo after")]);
    graph.step(Timestamp(20)).unwrap();

    let recorded = &graph.journal().steps[1].edits;
    assert!(
        recorded.contains(&HostEdit::AbandonGroup {
            edits: vec![
                HostEdit::App(app_edit("unplace", "place")),
                HostEdit::Disconnect {
                    input: jitter.input(0)
                },
                HostEdit::Remove { node: jitter },
                HostEdit::App(app_edit("remove pane", "add pane")),
            ],
        }),
        "journal records the abandon's graph and app inverses: {recorded:?}"
    );

    let (mut replayed, results) = replay_all(&graph, RandomWalk::new(100.0));
    assert_eq!(results, vec![Ok(()), Ok(())], "replay makes every step");
    assert_eq!(replayed.outputs_hash(), graph.outputs_hash());
    assert_eq!(replayed.save(), graph.save());
    assert_eq!(replayed.journal(), graph.journal());
    assert_eq!(redo(&mut replayed), vec![bytes("after")], "redoes after");
    assert_eq!(redo(&mut graph), vec![bytes("after")]);
    let expected = [
        vec![bytes("undo after")],
        vec![bytes("undo before")],
        vec![],
    ];
    for step in expected {
        assert_eq!(undo(&mut replayed), step, "replayed undo matches step");
        assert_eq!(undo(&mut graph), step, "live undo matches step");
    }
    assert_eq!(
        replayed.undo(&mut factory(RandomWalk::new(100.0))),
        Ok(Walked::Nothing)
    );
}

#[test]
fn abandoning_app_edits_with_no_history_or_broken_factory_fails_cleanly() {
    let mut untracked = Graph::new();
    untracked.set_undo_limit(0);
    untracked.begin_group();
    untracked.app_edit(app_edit("add pane", "remove pane"));
    assert_eq!(abandon(&mut untracked), Err(AbandonError::Untracked));

    let mut graph = Graph::with_seed(5);
    let mut nodes = factory(RandomWalk::new(100.0));
    let walk = graph.add_described(describe("walk"), &mut nodes).unwrap();
    graph.begin_group();
    graph.app_edit(app_edit("add pane", "remove pane"));
    assert!(graph.remove(walk), "removed walk");
    let mut broken = |_: &NodeDescription| -> Result<Box<dyn Node>, NodeError> {
        Err(NodeError {
            message: "out of memory".to_owned(),
        })
    };
    assert!(
        matches!(
            graph.abandon_group(&mut broken),
            Err(AbandonError::Undo(UndoError::Build { .. }))
        ),
        "failed build leaves both edits made"
    );
    assert!(graph.description(walk).is_none(), "walk stays removed");
    assert_eq!(
        undo(&mut graph),
        vec![bytes("remove pane")],
        "undo takes back both the remove and the app edit"
    );
    assert!(graph.description(walk).is_some(), "walk is back");
}

#[test]
fn nested_abandon_works_after_set_history_limit_zero_and_mismatched_replay() {
    let step = |edit: &str| {
        Ok(Walked::Step {
            app_edits: vec![bytes(edit)],
            label: None,
        })
    };
    // 1. `History::set` (via `set_history`) resets open group offsets so inner abandons take back
    // edits made afterwards instead of skipping past them.
    let mut after_set = Graph::new();
    after_set.begin_group();
    after_set.app_edit(app_edit("outer", "undo outer"));
    after_set.begin_group();
    after_set.set_history(crate::SavedHistory::default());
    after_set.app_edit(app_edit("inner pane", "remove inner pane"));
    assert_eq!(
        abandon(&mut after_set),
        step("remove inner pane"),
        "inner abandon takes back app edits made after set_history"
    );
    after_set.end_group();
    assert_eq!(
        after_set.undo(&mut factory(RandomWalk::new(100.0))),
        Ok(Walked::Nothing),
        "abandoned inner edit did not leak into the outer group"
    );

    // 2. `History::trim` at limit 0 resets open group offsets so re-enabling history and adding
    // edits in the inner group still lets abandon take them back.
    let mut after_trim = Graph::new();
    after_trim.begin_group();
    after_trim.app_edit(app_edit("outer", "undo outer"));
    after_trim.begin_group();
    after_trim.set_undo_limit(0);
    after_trim.set_undo_limit(100);
    after_trim.app_edit(app_edit("inner pane", "remove inner pane"));
    assert_eq!(
        abandon(&mut after_trim),
        step("remove inner pane"),
        "inner abandon takes back app edits made after limit 0 -> 100"
    );
    after_trim.end_group();

    // 3. `History::clear` (via a mismatched `AbandonGroup` during replay) resets remaining open
    // group offsets so a subsequent abandon in the enclosing group still works.
    let tampered_step = crate::journal::JournalStep {
        now: Timestamp(10),
        edits: vec![
            HostEdit::BeginGroup { label: None },
            HostEdit::App(app_edit("outer", "undo outer")),
            HostEdit::BeginGroup { label: None },
            HostEdit::BeginGroup { label: None },
            // Mismatched inverse for empty innermost group forces `History::clear`.
            HostEdit::AbandonGroup {
                edits: vec![HostEdit::App(app_edit("wrong", "inverse"))],
            },
            HostEdit::App(app_edit("middle pane", "remove middle pane")),
        ],
        entries: Vec::new(),
    };
    let mut replayed = Graph::new();
    replayed
        .replay(&tampered_step, &mut factory(RandomWalk::new(100.0)))
        .expect("tampered replay clears history cleanly");
    assert_eq!(
        abandon(&mut replayed),
        step("remove middle pane"),
        "middle abandon takes back app edit made after replay_abandon cleared history"
    );
    replayed.end_group();
}
