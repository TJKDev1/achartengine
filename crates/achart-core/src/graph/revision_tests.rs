//! Tests of the revision that tells a host whether a save would change (#278).

use super::chart_tests::{LEFT, hourly};
use super::replay_tests::{RandomWalk, describe, factory};
use super::undo_tests::chain;
use super::{Connection, Graph, NodeId, wiring};
use crate::chart::ChartId;
use crate::column::Timestamp;
use crate::drawing::Drawing;
use alloc::vec;

fn line() -> Drawing {
    super::drawing_tests::line(&[1])
}

/// Adds window `LEFT` and chart 0 in it, which [`line`] draws on.
fn add_chart(graph: &mut Graph) {
    assert!(graph.add_window(LEFT));
    assert_eq!(graph.add_chart(hourly("BTC", LEFT)), Ok(ChartId(0)));
}

#[test]
fn every_saved_edit_changes_the_revision() {
    type Edit = fn(&mut Graph, [NodeId; 4]);
    let cases: [(&str, Edit); 8] = [
        ("connect", |graph, [walk, _, _, spare]| {
            graph.connect(walk.output(0), spare.input(0)).unwrap();
        }),
        ("disconnect", |graph, [_, jitter, _, _]| {
            graph.disconnect(jitter.input(0)).unwrap();
        }),
        ("add", |graph, _| {
            let mut nodes = factory(RandomWalk::new(100.0));
            graph.add_described(describe("walk"), &mut nodes).unwrap();
        }),
        ("remove", |graph, [_, jitter, _, _]| {
            assert!(graph.remove(jitter));
        }),
        ("replace", |graph, [_, jitter, _, _]| {
            let mut nodes = factory(RandomWalk::new(100.0));
            graph.replace(jitter, describe("walk"), &mut nodes).unwrap();
        }),
        ("add a drawing", |graph, _| {
            graph.add_drawing(line()).unwrap();
        }),
        ("undo", |graph, _| {
            let mut nodes = factory(RandomWalk::new(100.0));
            assert_eq!(
                graph.undo(&mut nodes).map(|walked| walked.is_step()),
                Ok(true)
            );
        }),
        ("a lower undo limit", |graph, _| graph.set_undo_limit(1)),
    ];
    for (case, edit) in cases {
        let (mut graph, nodes) = chain();
        add_chart(&mut graph);
        let before = graph.revision();
        edit(&mut graph, nodes);
        assert_ne!(graph.revision(), before, "{case}");
    }
}

#[test]
fn a_redo_and_drawing_edits_change_the_revision() {
    let (mut graph, _) = chain();
    let mut nodes = factory(RandomWalk::new(100.0));
    assert!(graph.undo(&mut nodes).unwrap().is_step());
    let undone = graph.revision();
    assert_eq!(
        graph.redo(&mut nodes).map(|walked| walked.is_step()),
        Ok(true)
    );
    assert_ne!(graph.revision(), undone, "the redo");

    add_chart(&mut graph);
    let id = graph.add_drawing(line()).unwrap();
    let added = graph.revision();
    assert!(graph.set_drawing_state(id, vec![2]));
    let moved = graph.revision();
    assert_ne!(moved, added, "a drawing's new state");
    assert!(graph.remove_drawing(id).is_some());
    assert_ne!(graph.revision(), moved, "a drawing removed");
}

#[test]
fn steps_wakes_empty_groups_and_nothing_to_redo_leave_the_revision() {
    let (mut graph, [walk, ..]) = chain();
    graph.set_undo_limit(1000);
    let revision = graph.revision();
    let saved = graph.save();
    for minute in 1..=3 {
        assert!(graph.wake(walk));
        graph.step(Timestamp(minute)).unwrap();
    }
    graph.load_older(walk, Timestamp(0));
    graph.begin_group();
    graph.end_group();
    let mut nodes = factory(RandomWalk::new(100.0));
    assert_eq!(
        graph.redo(&mut nodes).map(|walked| walked.is_step()),
        Ok(false),
        "nothing to redo"
    );
    assert_eq!(graph.revision(), revision);
    assert_eq!(graph.save(), saved, "and the save is the same");
}

#[test]
fn a_group_that_pushes_out_the_oldest_step_changes_the_revision() {
    let (mut graph, [walk, _, _, spare]) = chain();
    // The chain's four adds and two connects fill the history.
    graph.set_undo_limit(6);
    graph.begin_group();
    graph.connect(walk.output(0), spare.input(0)).unwrap();
    let revision = graph.revision();
    let saved = graph.save();
    graph.end_group();
    assert_ne!(graph.save(), saved, "the oldest step went");
    assert_ne!(graph.revision(), revision);
}

#[test]
fn an_undo_that_diverges_and_clears_the_history_changes_the_revision() {
    let (mut graph, [_, jitter, last, spare]) = chain();
    graph.remove(jitter);
    // Wired behind the history's back, so undoing the remove can't connect `last` again.
    wiring::connect(
        &mut graph.ports,
        Connection::forward(spare.output(0), last.input(0)),
    )
    .unwrap();
    let revision = graph.revision();
    let mut nodes = factory(RandomWalk::new(100.0));
    assert!(graph.undo(&mut nodes).is_err(), "diverged");
    assert_ne!(graph.revision(), revision);
}
