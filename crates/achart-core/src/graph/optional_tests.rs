//! Tests of optional inputs, which read as an empty dataset while nothing feeds them (ADR 0105).

use super::replay_tests::{bar, bars_schema, describe};
use super::{Context, Graph, Input, Node, NodeError, NodeId, UndoError};
use crate::change::Change;
use crate::column::{Column, ColumnType, ColumnValues, Timestamp};
use crate::dataset::Dataset;
use crate::description::NodeDescription;
use crate::schema::{ColumnSpec, Schema};
use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::ops::Range;

/// `t`, `close` and `volume`, keyed by `t`.
fn volume_schema() -> Schema {
    let mut schema = bars_schema();
    schema
        .columns
        .push(ColumnSpec::new("volume", ColumnType::F64));
    schema
}

/// A journaled source with a bar at the time of each step. It fails in the steps in `fails`.
#[derive(Debug)]
struct Feed {
    fails: Range<i64>,
    schema: Schema,
}

impl Feed {
    fn row(&self, now: Timestamp) -> Dataset {
        let columns = self
            .schema
            .columns
            .iter()
            .map(|spec| {
                let values = if spec.name == "t" {
                    ColumnValues::Timestamp(vec![now])
                } else {
                    ColumnValues::F64(vec![5.0])
                };
                Column::new(spec.name.clone(), values)
            })
            .collect();
        Dataset::new(columns, Some("t")).unwrap()
    }
}

impl Node for Feed {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![self.schema.clone()]
    }

    fn journaled(&self) -> bool {
        true
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        if self.fails.contains(&context.now().0) {
            return Err(NodeError {
                message: "no feed yet".into(),
            });
        }
        let row = self.row(context.now());
        let change = if context.starting_over() {
            Change::Reset(row)
        } else {
            Change::Append(row)
        };
        Ok(vec![vec![change]])
    }
}

/// What a [`Broker`] got in one update.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    now: i64,
    starting_over: bool,
    /// The dataset on its optional input.
    orders: Dataset,
    /// The changes on its optional input.
    changes: Vec<Change>,
    /// The kinds of the changes on its other input.
    bars: Vec<&'static str>,
}

fn kind(change: &Change) -> &'static str {
    match change {
        Change::Reset(_) => "reset",
        Change::Append(_) => "append",
        Change::UpdateLast(_) => "update last",
        Change::Revise { .. } => "revise",
    }
}

/// Reads bars on input 0 and, if `optional`, may go without input 1. Each update adds a bar at
/// the step's time whose close is the number of rows on input 1, and records what it held.
#[derive(Debug)]
struct Broker {
    optional: bool,
    /// What input 1 needs.
    orders: Schema,
    seen: Rc<RefCell<Vec<Seen>>>,
}

impl Node for Broker {
    fn inputs(&self) -> Vec<Schema> {
        vec![bars_schema(), self.orders.clone()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }

    fn input_is_optional(&self, port: usize) -> bool {
        self.optional && port == 1
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [bars, orders] = inputs else {
            panic!("Broker has two inputs, got {}", inputs.len());
        };
        self.seen.borrow_mut().push(Seen {
            now: context.now().0,
            starting_over: context.starting_over(),
            orders: orders.dataset.clone(),
            changes: orders.changes.to_vec(),
            bars: bars.changes.iter().map(kind).collect(),
        });
        let rows = f64::from(u32::try_from(orders.dataset.row_count()).unwrap());
        let row = bar(context.now(), rows);
        let change = if context.starting_over() {
            Change::Reset(row)
        } else {
            Change::Append(row)
        };
        Ok(vec![vec![change]])
    }
}

/// Passes its one input on with every column it has.
#[derive(Debug)]
struct Pass {
    optional: bool,
}

impl Node for Pass {
    fn inputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }

    fn input_is_optional(&self, _port: usize) -> bool {
        self.optional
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

/// Builds this file's nodes. Every broker records into `seen`. A `feed` always works, a `late`
/// one from time 30, and a `flaky` one except at time 20. A `strict` broker needs both of its
/// inputs, and a `relay` is a `pass` that needs its one.
fn factory(
    seen: Rc<RefCell<Vec<Seen>>>,
) -> impl FnMut(&NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    let feed = |fails, schema| -> Box<dyn Node> { Box::new(Feed { fails, schema }) };
    move |description| match description.kind.as_str() {
        "feed" => Ok(feed(0..0, bars_schema())),
        "late" => Ok(feed(0..30, volume_schema())),
        "flaky" => Ok(feed(20..21, bars_schema())),
        "closeless" => Ok(feed(
            0..0,
            Schema {
                columns: vec![ColumnSpec::new("t", ColumnType::Timestamp)],
                ..bars_schema()
            },
        )),
        kind @ ("broker" | "strict") => Ok(Box::new(Broker {
            optional: kind == "broker",
            orders: bars_schema(),
            seen: Rc::clone(&seen),
        })),
        "pass" => Ok(Box::new(Pass { optional: true })),
        "relay" => Ok(Box::new(Pass { optional: false })),
        other => Err(NodeError {
            message: format!("there is no {other} node"),
        }),
    }
}

/// `bars → broker`, with `orders`, a source of the kind given, not connected to its input 1.
struct Setup {
    graph: Graph,
    bars: NodeId,
    orders: NodeId,
    broker: NodeId,
    seen: Rc<RefCell<Vec<Seen>>>,
}

impl Setup {
    fn new(orders: &str) -> Self {
        let seen = Rc::default();
        let mut nodes = factory(Rc::clone(&seen));
        let mut graph = Graph::with_seed(3);
        let [bars, orders, broker] = ["feed", orders, "broker"]
            .map(|kind| graph.add_described(describe(kind), &mut nodes).unwrap());
        graph.connect(bars.output(0), broker.input(0)).unwrap();
        Self {
            graph,
            bars,
            orders,
            broker,
            seen,
        }
    }

    fn connect(&mut self) {
        self.graph
            .connect(self.orders.output(0), self.broker.input(1))
            .unwrap();
    }

    /// A step at `now` after waking the bars, whatever the orders' source answers.
    fn step(&mut self, now: i64) {
        self.graph.wake(self.bars);
        let _failed = self.graph.step(Timestamp(now));
    }

    /// What the broker got since the last call.
    fn seen(&self) -> Vec<Seen> {
        self.seen.take()
    }
}

/// What the broker gets at `now` when it starts over with `orders` on its optional input.
fn started_over(now: i64, orders: Dataset) -> Vec<Seen> {
    vec![Seen {
        now,
        starting_over: true,
        changes: vec![Change::Reset(orders.clone())],
        orders,
        bars: vec!["reset"],
    }]
}

fn no_orders() -> Dataset {
    Dataset::empty(&bars_schema()).unwrap()
}

#[test]
fn a_node_runs_while_its_optional_input_is_free() {
    let mut setup = Setup::new("feed");
    setup.step(10);
    assert_eq!(setup.seen(), started_over(10, no_orders()));
    setup.graph.step(Timestamp(20)).unwrap();
    assert_eq!(setup.seen(), [], "a free input doesn't make the node due");
    setup.step(30);
    assert_eq!(
        setup.seen(),
        [Seen {
            now: 30,
            starting_over: false,
            orders: no_orders(),
            changes: Vec::new(),
            bars: vec!["append"],
        }],
        "it stays empty, and only the bars change"
    );
}

/// Adds a broker that reads the output of `node`, and returns what it gets.
fn read_by_another(graph: &mut Graph, node: NodeId) -> Rc<RefCell<Vec<Seen>>> {
    let seen = Rc::default();
    let reader = Broker {
        optional: true,
        orders: bars_schema(),
        seen: Rc::clone(&seen),
    };
    let reader = graph.add_node(Box::new(reader), describe("broker"));
    graph.connect(node.output(0), reader.input(0)).unwrap();
    seen
}

/// The kinds of the changes in each update of `seen`.
fn kinds(seen: &RefCell<Vec<Seen>>) -> Vec<Vec<&'static str>> {
    seen.take().into_iter().map(|seen| seen.bars).collect()
}

#[test]
fn a_free_input_leaves_the_nodes_own_appends_live() {
    let mut setup = Setup::new("feed");
    let sent = read_by_another(&mut setup.graph, setup.broker);
    for now in [10, 20, 30] {
        setup.step(now);
    }
    assert_eq!(kinds(&sent), [["reset"], ["append"], ["append"]]);
}

/// Has one optional input. It starts with no rows and then sends a row dated as `rows` says at
/// each update that no change on its input caused.
#[derive(Debug)]
struct Fetch {
    rows: Vec<i64>,
    live_window: u64,
}

impl Node for Fetch {
    fn inputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }

    fn input_is_optional(&self, _port: usize) -> bool {
        true
    }

    fn live_window(&self) -> u64 {
        self.live_window
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let change = if context.starting_over() {
            Change::Reset(no_orders())
        } else if inputs.iter().any(|input| !input.changes.is_empty()) {
            return Ok(vec![Vec::new()]);
        } else {
            Change::Append(bar(Timestamp(self.rows.remove(0)), 1.0))
        };
        Ok(vec![vec![change]])
    }
}

/// What a [`Fetch`] with `live_window` sends when it starts at 10 and brings in a row dated
/// `late` at 20 and one dated 30 at 30, with its input connected to a source of kind `fed`.
fn sent_by_fetch(late: i64, live_window: u64, fed: Option<&str>) -> Vec<Vec<&'static str>> {
    let mut graph = Graph::new();
    let fetch = Fetch {
        rows: vec![late, 30],
        live_window,
    };
    let fetch = graph.add_node(Box::new(fetch), describe("fetch"));
    if let Some(kind) = fed {
        let mut nodes = factory(Rc::default());
        let source = graph.add_described(describe(kind), &mut nodes).unwrap();
        graph.connect(source.output(0), fetch.input(0)).unwrap();
    }
    let sent = read_by_another(&mut graph, fetch);
    for now in [10, 20, 30] {
        graph.wake(fetch);
        let _failed = graph.step(Timestamp(now));
    }
    kinds(&sent)
}

#[test]
fn a_node_whose_inputs_are_all_free_dates_its_rows_as_a_source_does() {
    let live = [["reset"], ["append"], ["append"]];
    let held_back = [["reset"], ["revise"], ["append"]];
    let widest = u64::MAX;
    for fed in [None, Some("late")] {
        assert_eq!(sent_by_fetch(20, 0, fed), live, "{fed:?}");
        assert_eq!(sent_by_fetch(15, 0, fed), held_back, "{fed:?}: it is late");
        assert_eq!(sent_by_fetch(15, 5, fed), live, "{fed:?}: in its window");
        assert_eq!(
            sent_by_fetch(10, widest, fed),
            held_back,
            "{fed:?}: dated as it started"
        );
        assert_eq!(sent_by_fetch(11, widest, fed), live, "{fed:?}");
    }
    assert_eq!(
        sent_by_fetch(11, 0, Some("feed")),
        live,
        "with a dataset on the input, that dates the rows"
    );
}

#[test]
fn a_first_dataset_on_an_input_leaves_what_a_node_fetches_from_before_its_start_history() {
    let mut graph = Graph::new();
    let fetch = Fetch {
        rows: vec![10, 30, 10],
        live_window: 0,
    };
    let fetch = graph.add_node(Box::new(fetch), describe("fetch"));
    let feed = Feed {
        fails: 0..15,
        schema: bars_schema(),
    };
    let feed = graph.add_node(Box::new(feed), describe("feed"));
    graph.connect(feed.output(0), fetch.input(0)).unwrap();
    let sent = read_by_another(&mut graph, fetch);
    for (now, woken) in [(10, fetch), (15, feed), (20, fetch), (30, fetch)] {
        graph.wake(woken);
        let _failed = graph.step(Timestamp(now));
    }
    assert!(graph.output(feed.output(0)).is_some(), "it came at 15");
    assert_eq!(kinds(&sent), [["reset"], ["revise"], ["append"]]);

    graph.disconnect(fetch.input(0));
    graph.connect(feed.output(0), fetch.input(0)).unwrap();
    for now in [40, 50] {
        graph.wake(fetch);
        graph.step(Timestamp(now)).unwrap();
    }
    assert_eq!(
        kinds(&sent),
        [["reset"], ["append"]],
        "it started over beside a dataset, which dates its rows from then on"
    );
}

#[test]
fn the_graph_says_which_inputs_are_optional() {
    let mut graph = Graph::new();
    let (node, _) = broker_needing(&mut graph, volume_schema());
    assert_eq!(graph.input_is_optional(node.input(0)), Some(false));
    assert_eq!(graph.input_is_optional(node.input(1)), Some(true));
    assert_eq!(graph.input_is_optional(node.input(2)), None);
    assert!(graph.remove(node));
    assert_eq!(graph.input_is_optional(node.input(1)), None);
}

#[test]
fn a_node_still_waits_for_its_required_input() {
    let mut setup = Setup::new("feed");
    setup.graph.disconnect(setup.broker.input(0));
    setup.connect();
    setup.step(10);
    assert_eq!(setup.seen(), []);
}

#[test]
fn a_source_that_fails_before_its_first_dataset_reads_as_empty() {
    let mut setup = Setup::new("late");
    setup.connect();
    setup.step(10);
    let empty = Dataset::empty(&volume_schema()).unwrap();
    assert_eq!(
        setup.seen(),
        started_over(10, empty),
        "with the source's columns"
    );
    setup.graph.wake(setup.orders);
    setup.step(30);
    let sent = setup.graph.output(setup.orders.output(0)).unwrap().clone();
    assert_eq!(
        setup.seen(),
        [Seen {
            now: 30,
            starting_over: false,
            orders: sent.clone(),
            changes: vec![Change::Reset(sent)],
            bars: vec!["append"],
        }],
        "the first reset comes as a change"
    );
}

#[test]
fn connecting_and_disconnecting_an_optional_input_starts_the_node_over() {
    let mut setup = Setup::new("feed");
    setup.step(10);
    let orders = setup.graph.output(setup.orders.output(0)).unwrap().clone();
    setup.seen();
    setup.connect();
    setup.graph.step(Timestamp(20)).unwrap();
    assert_eq!(setup.seen(), started_over(20, orders));
    setup.graph.disconnect(setup.broker.input(1));
    setup.graph.step(Timestamp(30)).unwrap();
    assert_eq!(setup.seen(), started_over(30, no_orders()));
}

#[test]
fn undo_and_redo_of_both_start_the_node_over() {
    let mut setup = Setup::new("feed");
    let mut nodes = factory(Rc::clone(&setup.seen));
    setup.step(10);
    let orders = setup.graph.output(setup.orders.output(0)).unwrap().clone();
    setup.connect();
    setup.graph.step(Timestamp(20)).unwrap();
    setup.seen();

    assert!(setup.graph.undo(&mut nodes).unwrap().is_step());
    setup.graph.step(Timestamp(30)).unwrap();
    assert_eq!(setup.seen(), started_over(30, no_orders()), "undo connect");
    assert!(setup.graph.redo(&mut nodes).unwrap().is_step());
    setup.graph.step(Timestamp(40)).unwrap();
    assert_eq!(
        setup.seen(),
        started_over(40, orders.clone()),
        "redo connect"
    );

    setup.graph.disconnect(setup.broker.input(1));
    setup.graph.step(Timestamp(50)).unwrap();
    setup.seen();
    assert!(setup.graph.undo(&mut nodes).unwrap().is_step());
    setup.graph.step(Timestamp(60)).unwrap();
    assert_eq!(setup.seen(), started_over(60, orders), "undo disconnect");
    assert!(setup.graph.redo(&mut nodes).unwrap().is_step());
    setup.graph.step(Timestamp(70)).unwrap();
    assert_eq!(
        setup.seen(),
        started_over(70, no_orders()),
        "redo disconnect"
    );
}

/// An edit of the graph that takes away what feeds the optional input.
type Edit<'a> = &'a dyn Fn(&mut Setup);

#[test]
fn a_node_whose_optional_source_goes_away_starts_over_without_it() {
    let removed = |setup: &mut Setup| assert!(setup.graph.remove(setup.orders));
    let replaced = |setup: &mut Setup, kind: &str| {
        let mut nodes = factory(Rc::default());
        setup
            .graph
            .replace(setup.orders, describe(kind), &mut nodes)
            .unwrap();
    };
    let volumes = Dataset::empty(&volume_schema()).unwrap();
    let cases: [(&str, Edit<'_>, Dataset); 3] = [
        ("removed", &removed, no_orders()),
        (
            "replaced by one that fails",
            &|setup| replaced(setup, "late"),
            volumes,
        ),
        (
            "replaced by one that doesn't fit, so its wire is dropped",
            &|setup| replaced(setup, "closeless"),
            no_orders(),
        ),
    ];
    for (case, edit, left) in cases {
        let mut setup = Setup::new("feed");
        setup.connect();
        setup.step(10);
        setup.seen();
        edit(&mut setup);
        let _failed = setup.graph.step(Timestamp(20));
        assert_eq!(setup.seen(), started_over(20, left), "{case}");
    }
}

#[test]
fn a_source_that_fails_later_leaves_its_last_dataset() {
    let mut setup = Setup::new("flaky");
    setup.connect();
    setup.step(10);
    let sent = setup.graph.output(setup.orders.output(0)).unwrap().clone();
    setup.seen();
    setup.graph.wake(setup.orders);
    setup.step(20);
    assert_eq!(
        setup.seen(),
        [Seen {
            now: 20,
            starting_over: false,
            orders: sent,
            changes: Vec::new(),
            bars: vec!["append"],
        }]
    );
}

#[test]
fn a_disconnected_feedback_edge_leaves_the_optional_input_empty() {
    let seen = Rc::default();
    let mut nodes = factory(Rc::clone(&seen));
    let mut graph = Graph::new();
    let [bars, broker, pass] = ["feed", "broker", "pass"]
        .map(|kind| graph.add_described(describe(kind), &mut nodes).unwrap());
    graph.connect(bars.output(0), broker.input(0)).unwrap();
    graph.connect(broker.output(0), pass.input(0)).unwrap();
    graph
        .connect_feedback(pass.output(0), broker.input(1))
        .unwrap();
    graph.step(Timestamp(10)).unwrap();
    assert_eq!(seen.take(), started_over(10, no_orders()));
    graph.disconnect(broker.input(1));
    graph.step(Timestamp(20)).unwrap();
    assert_eq!(seen.take(), started_over(20, no_orders()));
}

#[test]
fn a_replay_gives_the_same_updates_and_outputs() {
    let mut setup = Setup::new("late");
    setup.step(10);
    setup.connect();
    setup.step(20);
    setup.graph.wake(setup.orders);
    setup.step(30);
    setup.graph.disconnect(setup.broker.input(1));
    setup.step(40);
    let seen = Rc::default();
    let mut nodes = factory(Rc::clone(&seen));
    let mut replayed = Graph::with_seed(setup.graph.journal().seed);
    for step in &setup.graph.journal().steps {
        let _failed = replayed.replay(step, &mut nodes);
    }
    assert_eq!(seen.take(), setup.seen());
    assert_eq!(replayed.outputs_hash(), setup.graph.outputs_hash());
    assert_eq!(replayed.journal(), setup.graph.journal());
}

#[test]
fn a_loaded_graph_runs_with_and_without_the_input() {
    for connected in [false, true] {
        let mut setup = Setup::new("feed");
        if connected {
            setup.connect();
        }
        let seen = Rc::default();
        let mut nodes = factory(Rc::clone(&seen));
        let mut loaded = Graph::load(&setup.graph.save(), &mut nodes).unwrap();
        assert!(loaded.unconnected.is_empty(), "connected: {connected}");
        setup.graph.step(Timestamp(10)).unwrap();
        loaded.graph.step(Timestamp(10)).unwrap();
        let updates = seen.take();
        assert_eq!(updates.len(), 1, "connected: {connected}");
        assert_eq!(updates, setup.seen(), "connected: {connected}");
        assert_eq!(loaded.graph.outputs_hash(), setup.graph.outputs_hash());
    }
}

#[test]
fn a_free_optional_input_counts_as_its_declared_schema() {
    let mut nodes = factory(Rc::default());
    let mut graph = Graph::new();
    let [late, pass] =
        ["late", "pass"].map(|kind| graph.add_described(describe(kind), &mut nodes).unwrap());
    let schema = |graph: &Graph| graph.output_schema(pass.output(0)).unwrap().clone();
    assert_eq!(schema(&graph), bars_schema(), "free");
    graph.connect(late.output(0), pass.input(0)).unwrap();
    assert_eq!(schema(&graph), volume_schema(), "connected");
    // The feed fails, and the empty dataset passed on has the volume the output promises.
    let errors = graph.step(Timestamp(10)).unwrap_err();
    assert_eq!(errors.len(), 1, "only the feed fails: {errors:?}");
    assert_eq!(
        graph.output(pass.output(0)),
        Dataset::empty(&volume_schema()).as_ref()
    );
    graph.disconnect(pass.input(0));
    assert_eq!(schema(&graph), bars_schema(), "free again");
}

#[test]
fn a_reader_starts_over_when_its_empty_input_gets_other_columns() {
    let seen = Rc::default();
    let mut nodes = factory(Rc::clone(&seen));
    let mut graph = Graph::new();
    let [bars, late, relay, broker] = ["feed", "late", "relay", "broker"]
        .map(|kind| graph.add_described(describe(kind), &mut nodes).unwrap());
    graph.connect(bars.output(0), broker.input(0)).unwrap();
    graph.connect(relay.output(0), broker.input(1)).unwrap();
    graph.step(Timestamp(10)).unwrap_err();
    assert_eq!(seen.take(), started_over(10, no_orders()));

    // The relay waits for the feed, which fails, so it has no dataset, but its columns change.
    graph.connect(late.output(0), relay.input(0)).unwrap();
    graph.step(Timestamp(20)).unwrap();
    let with_volume = Dataset::empty(&volume_schema()).unwrap();
    assert_eq!(seen.take(), started_over(20, with_volume));

    graph.disconnect(relay.input(0));
    graph.step(Timestamp(21)).unwrap();
    assert_eq!(seen.take(), started_over(21, no_orders()));
}

#[test]
fn a_reader_with_a_dataset_doesnt_start_over_when_the_columns_change() {
    let seen = Rc::default();
    let mut nodes = factory(Rc::clone(&seen));
    let mut graph = Graph::new();
    let [bars, late, relay, broker] = ["feed", "late", "relay", "broker"]
        .map(|kind| graph.add_described(describe(kind), &mut nodes).unwrap());
    graph.connect(bars.output(0), broker.input(0)).unwrap();
    graph.connect(bars.output(0), relay.input(0)).unwrap();
    graph.connect(relay.output(0), broker.input(1)).unwrap();
    graph.step(Timestamp(10)).unwrap_err();
    seen.take();
    graph.disconnect(relay.input(0));
    graph.connect(late.output(0), relay.input(0)).unwrap();
    graph.step(Timestamp(20)).unwrap();
    assert_eq!(
        seen.take(),
        [],
        "it keeps the relay's last dataset, whose columns are the same"
    );
}

/// Adds a `Broker` whose optional input needs `orders`, with bars on its other input.
fn broker_needing(graph: &mut Graph, orders: Schema) -> (NodeId, Rc<RefCell<Vec<Seen>>>) {
    let seen = Rc::default();
    let bars = graph
        .add_described(describe("feed"), &mut factory(Rc::default()))
        .unwrap();
    let broker = Broker {
        optional: true,
        orders,
        seen: Rc::clone(&seen),
    };
    let broker = graph.add_node(Box::new(broker), describe("broker"));
    graph.connect(bars.output(0), broker.input(0)).unwrap();
    (broker, seen)
}

#[test]
fn an_optional_input_without_a_key_column_is_required() {
    let mut graph = Graph::new();
    let keyless = Schema {
        columns: vec![ColumnSpec::new("close", ColumnType::F64)],
        ..bars_schema()
    };
    let (_, seen) = broker_needing(&mut graph, keyless);
    graph.step(Timestamp(10)).unwrap();
    assert_eq!(seen.take(), []);
}

#[test]
fn a_source_whose_schema_describes_no_dataset_reads_as_unconnected() {
    let mut graph = Graph::new();
    let (broker, seen) = broker_needing(&mut graph, bars_schema());
    let mut schema = bars_schema();
    schema.columns.extend(bars_schema().columns);
    let twice = graph.add_node(
        Box::new(Feed {
            fails: 0..99,
            schema,
        }),
        describe("late"),
    );
    graph.connect(twice.output(0), broker.input(1)).unwrap();
    graph.step(Timestamp(10)).unwrap_err();
    assert_eq!(seen.take(), started_over(10, no_orders()));
}

#[test]
fn a_node_built_again_must_keep_its_inputs_optional() {
    let mut setup = Setup::new("feed");
    setup.graph.remove(setup.broker);
    let mut nodes = factory(Rc::default());
    let mut strict = |description: &NodeDescription| {
        let kind = match description.kind.as_str() {
            "broker" => "strict",
            other => other,
        };
        nodes(&describe(kind))
    };
    let refused = setup.graph.undo(&mut strict);
    assert!(
        matches!(refused, Err(UndoError::OtherPorts { .. })),
        "{refused:?}"
    );
}
