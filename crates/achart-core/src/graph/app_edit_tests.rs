//! Tests of app edits in the undo history: bytes the graph records in a group and hands back
//! on undo and redo, which a replay records and never applies (ADR 0065, #317).

use super::chart_tests::edits;
use super::replay_tests::{RandomWalk, describe, factory, replay_all};
use super::undo_tests::{as_orders, chain, shape};
use super::{AppEdit, Graph, SavedEdit, UndoError, Walked};
use crate::column::Timestamp;
use crate::journal::HostEdit;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

/// The app edits `walked` hands back, which must be a step.
fn app_edits(walked: Result<Walked, UndoError>) -> Vec<Vec<u8>> {
    match walked {
        Ok(Walked::Step { app_edits }) => app_edits,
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
    assert!(graph.add_window(crate::WindowId(0)));
    let chart = crate::ChartState {
        symbol: alloc::string::String::new(),
        timeframe: alloc::string::String::new(),
        window: crate::WindowId(0),
    };
    assert_eq!(graph.add_chart(chart), Ok(crate::ChartId(0)));
    graph.add_drawing(super::drawing_tests::line(&[])).unwrap();
    assert_eq!(
        graph.undo(&mut factory(RandomWalk::new(100.0))),
        Ok(Walked::Step {
            app_edits: Vec::new()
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
        saved.history.undo.iter().flatten().any(|edit| matches!(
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
            app_edits: vec![bytes("undo c"), bytes("undo b"), bytes("undo a")]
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
