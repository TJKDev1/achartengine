use super::BarReplay;
use crate::test_support::{Probe, Row, bars, describe, meta_of, script, with_meta};
use achart_core::{
    Change, ColumnMeta, ColumnSpec, ColumnType, Dataset, Graph, Node, NodeDescription, NodeError,
    NodeId, Precision, Timestamp,
};
use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

/// Four bars, a minute apart from 60.
const ROWS: [Row; 4] = [
    (60, 1.0, 2.0, 0.5, 1.5, 10.0),
    (120, 1.5, 2.5, 1.0, 2.0, 11.0),
    (180, 2.0, 3.0, 1.5, 2.5, 12.0),
    (240, 2.5, 3.5, 2.0, 3.0, 13.0),
];

/// A replay that needs only `close`, so the other columns pass through without being asked for.
fn replay_close() -> BarReplay {
    BarReplay::new(vec![ColumnSpec::new("close", ColumnType::F64)])
}

/// A script feeding a bar replay, whose output goes to a probe.
struct ReplayGraph {
    graph: Graph,
    source: NodeId,
    replay: NodeId,
    seen: Rc<RefCell<Vec<Vec<Change>>>>,
}

impl ReplayGraph {
    /// The script sends `batches`, one each time it is woken.
    fn new(batches: Vec<Vec<Change>>) -> Self {
        let mut graph = Graph::new();
        let source = graph.add_node(script(batches), describe("script"));
        let replay = graph.add_node(Box::new(replay_close()), describe("bar_replay"));
        let probe = Probe::default();
        let seen = Rc::clone(&probe.seen);
        let probe = graph.add_node(Box::new(probe), describe("probe"));
        graph.connect(source.output(0), replay.input(0)).unwrap();
        graph.connect(replay.output(0), probe.input(0)).unwrap();
        Self {
            graph,
            source,
            replay,
            seen,
        }
    }

    /// Moves the clock to `now`, waking the replay as a host does.
    fn seek(&mut self, now: i64) {
        self.graph.wake(self.replay);
        self.graph.step(Timestamp(now)).unwrap();
    }

    /// Moves the clock to `now` with the script's next batch.
    fn feed(&mut self, now: i64) {
        self.graph.wake(self.source);
        self.seek(now);
    }

    fn output(&self) -> &Dataset {
        self.graph.output(self.replay.output(0)).unwrap()
    }

    /// The changes the probe got in its last update.
    fn last_seen(&self) -> Vec<Change> {
        self.seen.borrow().last().cloned().unwrap_or_default()
    }

    fn updates(&self) -> usize {
        self.seen.borrow().len()
    }
}

/// The rows of [`ROWS`] whose times are in `times`, as bars.
fn rows_at(times: &[i64]) -> Dataset {
    let rows: Vec<Row> = ROWS
        .iter()
        .copied()
        .filter(|row| times.contains(&row.0))
        .collect();
    bars(&rows)
}

/// The rows at `times`, added after the first `end` rows of the output as a revise, since the
/// rows the clock reaches are history (ADR 0037).
fn reached(end: usize, times: &[i64]) -> Change {
    Change::Revise {
        rows: end..end,
        with: rows_at(times),
    }
}

#[test]
fn the_first_step_resets_to_the_rows_up_to_the_clock() {
    let mut replay = ReplayGraph::new(vec![vec![Change::Reset(bars(&ROWS))]]);
    replay.feed(150);
    assert_eq!(replay.last_seen(), vec![Change::Reset(rows_at(&[60, 120]))]);
}

#[test]
fn a_bar_shows_once_the_clock_reaches_its_time() {
    let mut replay = ReplayGraph::new(vec![vec![Change::Reset(bars(&ROWS))]]);
    replay.feed(179);
    assert_eq!(replay.output(), &rows_at(&[60, 120]));
    replay.seek(180);
    assert_eq!(replay.last_seen(), vec![reached(2, &[180])]);
}

#[test]
fn a_clock_before_every_bar_shows_none() {
    let mut replay = ReplayGraph::new(vec![vec![Change::Reset(bars(&ROWS))]]);
    replay.feed(0);
    assert_eq!(replay.output().row_count(), 0);
    assert_eq!(replay.output().schema(), bars(&ROWS).schema());
    replay.seek(60);
    assert_eq!(replay.last_seen(), vec![reached(0, &[60])]);
}

#[test]
fn stepping_forward_adds_the_bars_the_clock_reaches() {
    let mut replay = ReplayGraph::new(vec![vec![Change::Reset(bars(&ROWS))]]);
    replay.feed(60);
    replay.seek(200);
    assert_eq!(replay.last_seen(), vec![reached(1, &[120, 180])]);
    replay.seek(1_000);
    assert_eq!(replay.last_seen(), vec![reached(3, &[240])]);
    assert_eq!(replay.output(), &bars(&ROWS));
}

#[test]
fn a_step_that_reaches_no_new_bar_wakes_nothing_downstream() {
    let mut replay = ReplayGraph::new(vec![vec![Change::Reset(bars(&ROWS))]]);
    replay.feed(120);
    let updates = replay.updates();
    replay.seek(179);
    assert_eq!(replay.updates(), updates);
    assert_eq!(replay.output(), &rows_at(&[60, 120]));
}

#[test]
fn the_clock_alone_doesnt_wake_the_replay() {
    let mut replay = ReplayGraph::new(vec![vec![Change::Reset(bars(&ROWS))]]);
    replay.feed(60);
    replay.graph.step(Timestamp(1_000)).unwrap();
    assert_eq!(replay.output(), &rows_at(&[60]), "the host didn't wake it");
}

#[test]
fn moving_the_clock_back_revises_the_later_bars_away() {
    let mut replay = ReplayGraph::new(vec![vec![Change::Reset(bars(&ROWS))]]);
    replay.feed(240);
    replay.seek(130);
    assert_eq!(
        replay.last_seen(),
        vec![Change::Revise {
            rows: 2..4,
            with: rows_at(&[]),
        }]
    );
    assert_eq!(replay.output(), &rows_at(&[60, 120]));
}

#[test]
fn moving_back_and_forward_again_shows_the_same_bars() {
    let mut replay = ReplayGraph::new(vec![vec![Change::Reset(bars(&ROWS))]]);
    replay.feed(240);
    replay.seek(60);
    replay.seek(180);
    assert_eq!(replay.last_seen(), vec![reached(1, &[120, 180])]);
    assert_eq!(replay.output(), &rows_at(&[60, 120, 180]));
}

#[test]
fn a_new_bar_past_the_clock_waits_for_it() {
    let first: Vec<Row> = ROWS.iter().copied().take(2).collect();
    let later: Vec<Row> = ROWS.iter().copied().skip(2).collect();
    let mut replay = ReplayGraph::new(vec![
        vec![Change::Reset(bars(&first))],
        vec![Change::Append(bars(&later))],
    ]);
    replay.feed(120);
    let updates = replay.updates();
    replay.feed(120);
    assert_eq!(replay.updates(), updates, "nothing reached the clock");
    replay.seek(180);
    assert_eq!(replay.last_seen(), vec![reached(2, &[180])]);
}

#[test]
fn a_new_bar_the_clock_has_passed_shows_at_once() {
    let first: Vec<Row> = ROWS.iter().copied().take(2).collect();
    let mut replay = ReplayGraph::new(vec![
        vec![Change::Reset(bars(&first))],
        vec![Change::Append(rows_at(&[180]))],
    ]);
    replay.feed(500);
    replay.feed(500);
    assert_eq!(replay.last_seen(), vec![reached(2, &[180])]);
}

#[test]
fn a_change_to_the_last_shown_bar_revises_it() {
    let mut forming = ROWS;
    forming[1].4 = 9.0;
    // With the clock at 120, the second batch changes the bar at 240, which isn't shown, and the
    // third revises the bar at 120, the last one shown.
    let mut replay = ReplayGraph::new(vec![
        vec![Change::Reset(bars(&ROWS))],
        vec![Change::UpdateLast(bars(&forming[3..]))],
        vec![Change::Revise {
            rows: 1..2,
            with: bars(&forming[1..2]),
        }],
    ]);
    replay.feed(120);
    let updates = replay.updates();
    replay.feed(120);
    assert_eq!(replay.updates(), updates, "the last input row isn't shown");
    replay.feed(120);
    assert_eq!(
        replay.last_seen(),
        vec![Change::Revise {
            rows: 1..2,
            with: bars(&forming[1..2]),
        }],
        "as a revise, since the bars a replay reaches are history"
    );
    assert_eq!(replay.output(), &bars(&forming[..2]));
}

#[test]
fn a_revise_of_shown_bars_passes_on_from_its_first_row() {
    let mut revised = ROWS;
    revised[0].4 = 7.0;
    let mut replay = ReplayGraph::new(vec![
        vec![Change::Reset(bars(&ROWS))],
        vec![Change::Revise {
            rows: 0..1,
            with: bars(&revised[..1]),
        }],
    ]);
    replay.feed(180);
    replay.feed(180);
    assert_eq!(
        replay.last_seen(),
        vec![Change::Revise {
            rows: 0..3,
            with: bars(&revised[..3]),
        }]
    );
}

#[test]
fn older_bars_pass_on_before_the_shown_ones() {
    let mut replay = ReplayGraph::new(vec![
        vec![Change::Reset(bars(&ROWS[2..]))],
        vec![Change::Revise {
            rows: 0..0,
            with: bars(&ROWS[..2]),
        }],
    ]);
    replay.feed(180);
    replay.feed(180);
    assert_eq!(
        replay.last_seen(),
        vec![Change::Revise {
            rows: 0..1,
            with: bars(&ROWS[..3]),
        }]
    );
    assert_eq!(replay.output(), &bars(&ROWS[..3]));
}

#[test]
fn a_reset_of_the_input_resets_the_output() {
    let mut replay = ReplayGraph::new(vec![
        vec![Change::Reset(bars(&ROWS))],
        vec![Change::Reset(bars(&ROWS[2..]))],
    ]);
    replay.feed(200);
    replay.feed(200);
    assert_eq!(replay.last_seen(), vec![Change::Reset(rows_at(&[180]))]);
}

#[test]
fn every_column_passes_through_with_its_metadata() {
    let meta = ColumnMeta {
        precision: Precision::Decimals(2),
        ..ColumnMeta::default()
    };
    let input = with_meta(&bars(&ROWS), &[("volume", meta.clone())]);
    let mut replay = ReplayGraph::new(vec![vec![Change::Reset(input)]]);
    replay.feed(120);
    assert_eq!(meta_of(replay.output(), "volume"), meta);
    assert_eq!(
        replay.output().schema(),
        bars(&ROWS).schema(),
        "every column, not only `close`"
    );
}

#[test]
fn the_replay_needs_and_promises_its_columns_and_a_time_key() {
    let replay = replay_close();
    let schema = achart_core::Schema {
        columns: vec![ColumnSpec::new("close", ColumnType::F64)],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    };
    assert_eq!(replay.inputs(), vec![schema.clone()]);
    assert_eq!(replay.outputs(), vec![schema]);
}

/// Builds the nodes of [`ReplayGraph`] again for a replay of its journal.
fn build(description: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    match description.kind.as_str() {
        "script" => Ok(script([vec![Change::Reset(bars(&ROWS))]])),
        "bar_replay" => Ok(Box::new(replay_close())),
        "probe" => Ok(Box::new(Probe::default())),
        other => Err(NodeError {
            message: format!("no node kind {other}"),
        }),
    }
}

#[test]
fn a_replay_of_the_journal_moves_the_clock_the_same_way() {
    let mut recorded = ReplayGraph::new(vec![vec![Change::Reset(bars(&ROWS))]]);
    let mut outputs = Vec::new();
    recorded.feed(60);
    for now in [180, 120, 240] {
        recorded.seek(now);
        outputs.push(recorded.output().clone());
    }
    let journal = recorded.graph.journal();
    let mut replayed = Graph::with_seed(journal.seed);
    let mut factory = build;
    for (index, step) in journal.steps.iter().enumerate() {
        replayed.replay(step, &mut factory).unwrap();
        if let Some(expected) = index.checked_sub(1).and_then(|seek| outputs.get(seek)) {
            assert_eq!(
                replayed.output(recorded.replay.output(0)),
                Some(expected),
                "step {index}"
            );
        }
    }
    assert_eq!(replayed.outputs_hash(), recorded.graph.outputs_hash());
}

#[test]
fn the_output_has_the_schema_of_what_feeds_the_input() {
    let fed = bars(&ROWS).schema();
    assert_eq!(
        replay_close().outputs_for(core::slice::from_ref(&fed)),
        vec![fed],
        "the replay passes every input column on, so it promises them all"
    );
}

#[test]
fn a_node_downstream_can_read_columns_the_replay_wasnt_told_about() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([vec![Change::Reset(bars(&ROWS))]]),
        describe("script"),
    );
    let replay = graph.add_node(Box::new(replay_close()), describe("bar_replay"));
    let resample = graph.add_node(
        Box::new(crate::Resample::new(120).unwrap()),
        describe("resample"),
    );
    assert!(
        graph.connect(replay.output(0), resample.input(0)).is_err(),
        "unfed, the replay promises only close, and a resample needs the volume too"
    );
    graph.connect(source.output(0), replay.input(0)).unwrap();
    assert_eq!(
        graph.output_schema(replay.output(0)),
        Some(&bars(&ROWS).schema()),
        "fed bars, the replay promises every bar column"
    );
    graph.connect(replay.output(0), resample.input(0)).unwrap();
    graph.step(Timestamp(240)).unwrap();
    assert_eq!(
        graph.output(resample.output(0)).map(Dataset::row_count),
        Some(3),
        "the resample gets the replayed bars, volume included"
    );
}
