use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Graph, Input, Node,
    NodeDescription, NodeError, NodeId, Schema, Timestamp,
};
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::Cell;

use super::{Meter, Metered, Usage};

/// A clock that moves on by `step` ticks each time it's read, starting at 100.
fn ticking(step: u64) -> super::Clock {
    let time = Cell::new(100);
    Rc::new(move || {
        let now = time.get();
        time.set(now + step);
        now
    })
}

fn schema() -> Schema {
    Schema {
        columns: vec![ColumnSpec::new("value", ColumnType::I64)],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

/// A source that outputs one row at the step's time, and can say it's journaled and how late
/// its rows can be.
#[derive(Debug)]
struct Clockwork {
    journaled: bool,
    window: u64,
}

impl Node for Clockwork {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![schema()]
    }

    fn input_is_optional(&self, port: usize) -> bool {
        port == 1
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let row = Dataset::new(
            vec![
                Column::new("time", ColumnValues::Timestamp(vec![context.now()])),
                Column::new("value", ColumnValues::I64(vec![context.now().0])),
            ],
            Some("time"),
        )
        .map_err(|error| NodeError {
            message: alloc::string::ToString::to_string(&error),
        })?;
        Ok(vec![vec![Change::Reset(row)]])
    }

    fn journaled(&self) -> bool {
        self.journaled
    }

    fn live_window(&self) -> u64 {
        self.window
    }
}

fn describe() -> NodeDescription {
    NodeDescription {
        kind: "clockwork".into(),
        settings: Vec::new(),
        settings_version: 1,
    }
}

/// A graph holding a metered [`Clockwork`], woken and stepped at `times`, and the node's id.
fn run_metered(meter: &Meter, times: &[i64]) -> (Graph, NodeId) {
    let mut graph = Graph::new();
    let node = Metered::new(
        Box::new(Clockwork {
            journaled: false,
            window: 0,
        }),
        meter.clone(),
    );
    let id = graph.add_node(Box::new(node), describe());
    for &time in times {
        graph.wake(id);
        graph.step(Timestamp(time)).unwrap();
    }
    (graph, id)
}

#[test]
fn a_meter_records_the_latest_update_until_taken() {
    let meter = Meter::new();
    meter.set_clock(ticking(5));
    run_metered(&meter, &[1, 2]);
    assert_eq!(
        meter.latest().map(|usage| usage.now),
        Some(Timestamp(2)),
        "readable without taking"
    );
    assert_eq!(
        meter.take(),
        Some(Usage {
            now: Timestamp(2),
            fuel: None,
            ticks: Some(5),
        }),
        "the second update, timed by two reads of the clock"
    );
    assert_eq!(meter.take(), None, "taking empties it");
    assert_eq!(meter.latest(), None, "and leaves nothing to read");
}

#[test]
fn a_meter_without_a_clock_records_no_time() {
    let meter = Meter::new();
    run_metered(&meter, &[3]);
    assert_eq!(
        meter.take(),
        Some(Usage {
            now: Timestamp(3),
            fuel: None,
            ticks: None,
        }),
        "the update is recorded, without ticks"
    );
}

#[test]
fn the_clock_changes_no_output() {
    let timed = Meter::new();
    timed.set_clock(ticking(7));
    let (timed_graph, timed_node) = run_metered(&timed, &[1, 2, 3]);
    let (untimed_graph, _) = run_metered(&Meter::new(), &[1, 2, 3]);
    assert_eq!(
        timed_graph.outputs_hash(),
        untimed_graph.outputs_hash(),
        "the wall time stays in the meter"
    );
    let value = timed_graph
        .output(timed_node.output(0))
        .unwrap()
        .column("value");
    assert_eq!(
        value.map(|column| &column.values),
        Some(&ColumnValues::I64(vec![3])),
        "the wrapped node's output reaches the graph"
    );
}

#[test]
fn metered_shows_the_graph_the_node_it_wraps() {
    for (journaled, window) in [(false, 0), (true, 7)] {
        let node = Metered::new(Box::new(Clockwork { journaled, window }), Meter::new());
        assert_eq!(node.inputs(), [], "inputs");
        assert_eq!(node.outputs(), [schema()], "outputs");
        assert_eq!(
            [0, 1].map(|port| node.input_is_optional(port)),
            [false, true],
            "optional inputs"
        );
        assert_eq!(node.journaled(), journaled, "journaled");
        assert_eq!(node.live_window(), window, "live window");
    }
}

/// Sends its input on with every column, as a bar replay does. Of those columns it only promises
/// `value`.
#[derive(Debug)]
struct Replay;

impl Node for Replay {
    fn inputs(&self) -> Vec<Schema> {
        vec![schema()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![schema()]
    }

    fn outputs_for(&self, inputs: &[Schema]) -> Vec<Schema> {
        inputs.to_vec()
    }

    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(inputs.iter().map(|input| input.changes.to_vec()).collect())
    }
}

/// Outputs and reads `value` and `volume`: the first node of the chain and the last.
#[derive(Debug)]
struct Volume {
    reads: bool,
}

impl Volume {
    fn schema() -> Schema {
        let mut schema = schema();
        let volume = ColumnSpec::new("volume", ColumnType::I64);
        schema.columns.push(volume);
        schema
    }
}

impl Node for Volume {
    fn inputs(&self) -> Vec<Schema> {
        self.reads.then(Self::schema).into_iter().collect()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Self::schema()]
    }

    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        if let [input] = inputs {
            return Ok(vec![input.changes.to_vec()]);
        }
        let rows = Dataset::new(
            vec![
                Column::new("time", ColumnValues::Timestamp(vec![Timestamp(1)])),
                Column::new("value", ColumnValues::I64(vec![2])),
                Column::new("volume", ColumnValues::I64(vec![3])),
            ],
            Some("time"),
        );
        Ok(vec![vec![Change::Reset(rows.unwrap())]])
    }
}

#[test]
fn a_metered_replay_keeps_the_columns_it_derives_from_its_input() {
    let mut graph = Graph::new();
    let source = graph.add_node(Box::new(Volume { reads: false }), describe());
    let replay = Metered::new(Box::new(Replay), Meter::new());
    let replay = graph.add_node(Box::new(replay), describe());
    let reader = graph.add_node(Box::new(Volume { reads: true }), describe());
    graph.connect(source.output(0), replay.input(0)).unwrap();
    graph
        .connect(replay.output(0), reader.input(0))
        .expect("the replay's output has the volume of its input");
    graph.step(Timestamp(1)).unwrap();
    let read = graph.output(reader.output(0)).unwrap().column("volume");
    assert_eq!(
        read.map(|column| &column.values),
        Some(&ColumnValues::I64(vec![3]))
    );
}

#[test]
fn a_meter_says_whether_it_has_a_clock() {
    let meter = Meter::new();
    assert_eq!(
        alloc::format!("{meter:?}"),
        "Meter { clock: false, latest: None, updates: 0, panel: None }",
        "without a clock"
    );
    meter.set_clock(ticking(1));
    assert_eq!(
        alloc::format!("{meter:?}"),
        "Meter { clock: true, latest: None, updates: 0, panel: None }",
        "with one"
    );
}

#[test]
fn a_meter_counts_every_update_whether_taken_or_not() {
    let meter = Meter::new();
    run_metered(&meter, &[1, 2, 3]);
    assert_eq!(meter.updates(), 3);
    let _taken = meter.take();
    assert_eq!(meter.updates(), 3, "taking keeps the count");
    assert_eq!(
        meter.take_panel(),
        None,
        "updates aren't a panel's messages"
    );
}

#[test]
fn message_usage_adds_up_and_keeps_the_slowest() {
    let mut usage = super::MessageUsage::default();
    usage.add(Some(5), Some(3));
    usage.add(Some(7), Some(9));
    usage.add(Some(1), Some(2));
    assert_eq!(
        usage,
        super::MessageUsage {
            count: 3,
            fuel: Some(13),
            ticks: Some(14),
            slowest: Some(9),
        }
    );
    usage.add(None, None);
    assert_eq!(
        usage,
        super::MessageUsage {
            count: 4,
            fuel: None,
            ticks: None,
            slowest: None,
        },
        "one unknown makes the totals unknown"
    );
    let mut first_unknown = super::MessageUsage::default();
    first_unknown.add(None, Some(4));
    first_unknown.add(Some(2), Some(6));
    assert_eq!(first_unknown.fuel, None, "unknown from the first");
    assert_eq!(first_unknown.ticks, Some(10));
}

#[test]
fn a_clone_shares_the_meter_and_a_new_one_doesnt() {
    let meter = Meter::new();
    assert!(meter.shares_with(&meter.clone()), "a clone");
    assert!(!meter.shares_with(&Meter::new()), "another meter");
}
