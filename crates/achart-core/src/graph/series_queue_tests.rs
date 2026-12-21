//! Tests of the changes the graph queues for each series and hands over with
//! [`Graph::take_series_changes`] (ADR 0065, #285).

use super::replay_tests::describe;
use super::tests::{bar, bars, bars_at, script};
use super::{Graph, NodeId, Walked};
use crate::change::Change;
use crate::column::Timestamp;
use crate::description::NodeDescription;
use crate::series::{Series, SeriesId};
use alloc::borrow::ToOwned;
use alloc::vec;
use alloc::vec::Vec;

/// A series of `settings` reading `inputs`, with no owner and no placements.
pub(super) fn reading(settings: u8, inputs: &[NodeId]) -> Series {
    Series {
        settings_version: None,
        kind: "chart.line".to_owned(),
        settings: vec![settings],
        inputs: inputs.iter().map(|node| node.output(0)).collect(),
        owner: None,
        placements: Vec::new(),
    }
}

/// A graph with a source that sends `batches`, one per step, and a series reading it.
fn source_and_series(batches: Vec<Vec<Change>>) -> (Graph, NodeId, SeriesId) {
    let mut graph = Graph::new();
    let source = graph.add_node(script(batches), describe("script"));
    let series = graph.add_series(reading(0, &[source])).unwrap();
    (graph, source, series)
}

/// Runs `steps` steps, waking `source` before each.
fn run(graph: &mut Graph, source: NodeId, steps: usize) {
    for _ in 0..steps {
        graph.wake(source);
        graph.step(Timestamp(1)).unwrap();
    }
}

/// What series `id` has queued on its only input.
fn take(graph: &mut Graph, id: SeriesId) -> Vec<Change> {
    let mut taken = graph.take_series_changes(id).unwrap();
    assert_eq!(taken.len(), 1, "one list for the one input");
    taken.pop().unwrap()
}

#[test]
fn a_new_series_starts_from_a_reset_then_gets_the_changes() {
    let (mut graph, source, series) = source_and_series(vec![
        vec![Change::Reset(bars(&[1.0, 2.0]))],
        vec![Change::Append(bar(3, 3.0))],
        vec![Change::UpdateLast(bar(3, 4.0))],
    ]);
    assert_eq!(
        take(&mut graph, series),
        vec![],
        "no dataset yet, so no rows"
    );
    run(&mut graph, source, 1);
    assert_eq!(
        take(&mut graph, series),
        vec![Change::Reset(bars(&[1.0, 2.0]))]
    );
    assert_eq!(take(&mut graph, series), vec![], "nothing since the take");
    run(&mut graph, source, 2);
    assert_eq!(
        take(&mut graph, series),
        vec![Change::Append(bar(3, 3.0)), Change::UpdateLast(bar(3, 4.0))],
        "the changes since the last take, in order"
    );
}

#[test]
fn a_series_added_after_the_rows_starts_from_a_reset_of_them() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([vec![Change::Reset(bars(&[1.0, 2.0]))]]),
        describe("script"),
    );
    run(&mut graph, source, 1);
    let series = graph.add_series(reading(0, &[source])).unwrap();
    assert_eq!(
        take(&mut graph, series),
        vec![Change::Reset(bars(&[1.0, 2.0]))]
    );
}

#[test]
fn a_reset_from_the_output_replaces_what_is_queued() {
    let (mut graph, source, series) = source_and_series(vec![
        vec![Change::Reset(bars(&[1.0, 2.0]))],
        vec![Change::Append(bar(3, 3.0))],
        vec![Change::Reset(bars(&[7.0]))],
        vec![Change::Append(bar(2, 8.0))],
    ]);
    run(&mut graph, source, 1);
    take(&mut graph, series);
    run(&mut graph, source, 3);
    assert_eq!(
        take(&mut graph, series),
        vec![Change::Reset(bars(&[7.0, 8.0]))],
        "one reset of the dataset as it is at the take"
    );
}

#[test]
fn a_queue_with_more_rows_than_its_output_turns_into_a_reset() {
    let last = |close: f64| vec![Change::UpdateLast(bar(2, close))];
    let (mut graph, source, series) = source_and_series(vec![
        vec![Change::Reset(bars(&[1.0, 2.0]))],
        last(3.0),
        last(4.0),
        last(5.0),
        last(6.0),
        last(7.0),
    ]);
    run(&mut graph, source, 1);
    take(&mut graph, series);
    run(&mut graph, source, 2);
    assert_eq!(
        take(&mut graph, series),
        vec![
            Change::UpdateLast(bar(2, 3.0)),
            Change::UpdateLast(bar(2, 4.0))
        ],
        "two rows queued for an output of two"
    );
    run(&mut graph, source, 3);
    assert_eq!(
        take(&mut graph, series),
        vec![Change::Reset(bars(&[1.0, 7.0]))],
        "three rows queued for an output of two"
    );
}

/// What a series has queued after the first take and `steps` more steps of a source that
/// sends `batches`.
fn queued_after(batches: Vec<Vec<Change>>, steps: usize) -> Vec<Change> {
    let (mut graph, source, series) = source_and_series(batches);
    run(&mut graph, source, 1);
    take(&mut graph, series);
    run(&mut graph, source, steps);
    take(&mut graph, series)
}

#[test]
fn appends_count_their_rows() {
    let batches = vec![
        vec![Change::Reset(bars(&[1.0]))],
        vec![Change::Append(bars_at(
            &[Timestamp(2), Timestamp(3), Timestamp(4)],
            &[2.0, 3.0, 4.0],
        ))],
        vec![Change::UpdateLast(bar(4, 5.0))],
        vec![Change::UpdateLast(bar(4, 6.0))],
    ];
    assert_eq!(
        queued_after(batches.clone(), 2).len(),
        2,
        "three rows appended and one updated, for an output of four"
    );
    assert_eq!(
        queued_after(batches, 3),
        vec![Change::Reset(bars(&[1.0, 2.0, 3.0, 6.0]))],
        "five rows for an output of four"
    );
}

#[test]
fn revises_count_their_rows() {
    let all = Change::Revise {
        rows: 0..3,
        with: bars(&[4.0, 5.0, 6.0]),
    };
    let batches = vec![
        vec![Change::Reset(bars(&[1.0, 2.0, 3.0]))],
        vec![all.clone()],
        vec![Change::Revise {
            rows: 2..3,
            with: bar(3, 7.0),
        }],
    ];
    assert_eq!(
        queued_after(batches.clone(), 1),
        vec![all],
        "three rows for an output of three"
    );
    assert_eq!(
        queued_after(batches, 2),
        vec![Change::Reset(bars(&[4.0, 5.0, 7.0]))],
        "four rows for an output of three"
    );
}

#[test]
fn reset_series_makes_the_next_take_a_reset() {
    let (mut graph, source, series) = source_and_series(vec![
        vec![Change::Reset(bars(&[1.0]))],
        vec![Change::Append(bar(2, 2.0))],
    ]);
    run(&mut graph, source, 2);
    take(&mut graph, series);
    let revision = graph.revision();
    assert!(graph.reset_series(series));
    assert_eq!(
        take(&mut graph, series),
        vec![Change::Reset(bars(&[1.0, 2.0]))]
    );
    assert!(!graph.reset_series(SeriesId(4)), "no such series");
    assert_eq!(graph.take_series_changes(SeriesId(4)), None);
    assert_eq!(graph.revision(), revision, "the queues are no edit");
}

#[test]
fn a_rebound_series_starts_again_from_a_reset() {
    let (mut graph, source, series) = source_and_series(vec![
        vec![Change::Reset(bars(&[1.0]))],
        vec![Change::Append(bar(2, 2.0))],
        vec![Change::Append(bar(3, 3.0))],
    ]);
    let other = graph.add_node(
        script([vec![Change::Reset(bars(&[9.0]))]]),
        describe("script"),
    );
    run(&mut graph, source, 1);
    graph.wake(other);
    run(&mut graph, source, 1);
    take(&mut graph, series);
    run(&mut graph, source, 1);
    graph.set_series(series, reading(1, &[source])).unwrap();
    assert_eq!(
        take(&mut graph, series),
        vec![Change::Append(bar(3, 3.0))],
        "new settings keep the queue"
    );
    graph.set_series(series, reading(1, &[other])).unwrap();
    assert_eq!(
        take(&mut graph, series),
        vec![Change::Reset(bars(&[9.0]))],
        "a new output starts from a reset"
    );
    graph
        .set_series(series, reading(1, &[other, source]))
        .unwrap();
    assert_eq!(
        graph.take_series_changes(series),
        Some(vec![
            vec![Change::Reset(bars(&[9.0]))],
            vec![Change::Reset(bars(&[1.0, 2.0, 3.0]))],
        ]),
        "one list per input, each from a reset"
    );
}

#[test]
fn an_input_with_no_dataset_has_no_rows() {
    let (mut graph, source, _) = source_and_series(vec![vec![Change::Reset(bars(&[1.0]))]]);
    let both = graph.add_series(reading(0, &[source, NodeId(7)])).unwrap();
    run(&mut graph, source, 1);
    assert_eq!(
        graph.take_series_changes(both),
        Some(vec![vec![Change::Reset(bars(&[1.0]))], vec![]]),
        "node 7 doesn't exist"
    );
    assert!(graph.remove(source));
    assert_eq!(
        graph.take_series_changes(both),
        Some(vec![vec![], vec![]]),
        "a removed node has no dataset"
    );
}

#[test]
fn an_undone_remove_starts_the_series_from_a_reset() {
    let (mut graph, source, series) = source_and_series(vec![
        vec![Change::Reset(bars(&[1.0]))],
        vec![Change::Append(bar(2, 2.0))],
    ]);
    run(&mut graph, source, 2);
    take(&mut graph, series);
    graph.remove_series(series).unwrap();
    let undone = graph.undo(&mut |_: &NodeDescription| Ok(script([])));
    assert_eq!(
        undone,
        Ok(Walked::Step {
            app_edits: Vec::new(),
            label: None,
        })
    );
    assert_eq!(
        take(&mut graph, series),
        vec![Change::Reset(bars(&[1.0, 2.0]))]
    );
}
