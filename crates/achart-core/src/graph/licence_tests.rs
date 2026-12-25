use super::replay_tests::describe;
use super::tests::{
    Scale, bars, bars_at, bars_output, close_column, needs_close, script, time_column,
};
use super::{Context, Graph, Input, Node, NodeError, NodeId};
use crate::change::Change;
use crate::column::Timestamp;
use crate::dataset::Dataset;
use crate::description::NodeDescription;
use crate::meta::{ColumnMeta, Licence, LicenceRule};
use crate::recompute::{Recompute, Recomputed};
use crate::schema::Schema;
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

const NOW: Timestamp = Timestamp(0);

const NO_REDISTRIBUTION: Licence = Licence {
    export: LicenceRule::Allowed,
    redistribute: LicenceRule::Forbidden,
};

const NO_EXPORT: Licence = Licence {
    export: LicenceRule::Forbidden,
    redistribute: LicenceRule::Allowed,
};

/// [`bars`] whose `close` column has `licence`.
fn licensed_bars(closes: &[f64], licence: Licence) -> Dataset {
    let columns = bars(closes)
        .columns()
        .iter()
        .cloned()
        .map(|column| {
            if column.name == "close" {
                column.with_meta(ColumnMeta {
                    licence,
                    ..ColumnMeta::default()
                })
            } else {
                column
            }
        })
        .collect();
    Dataset::new(columns, Some("t")).unwrap()
}

/// The same rows without their metadata.
fn stripped(dataset: &Dataset) -> Dataset {
    bars_at(time_column(dataset), close_column(dataset))
}

/// Copies its input without the metadata, sending only the rows that differ.
#[derive(Debug)]
struct Strip;

impl Recompute for Strip {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn recompute(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[&Dataset],
    ) -> Result<Vec<Dataset>, NodeError> {
        Ok(inputs.iter().map(|&input| stripped(input)).collect())
    }
}

fn strip() -> Box<dyn Node> {
    Box::new(Recomputed::new(Strip))
}

/// Keeps the first rows it reads, without their metadata, and answers every reset with them.
#[derive(Debug, Default)]
struct Hold(Option<Dataset>);

impl Node for Hold {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let held = self.0.get_or_insert_with(|| {
            inputs
                .first()
                .map_or_else(|| bars(&[]), |i| stripped(i.dataset))
        });
        if context.starting_over() {
            Ok(vec![vec![Change::Reset(held.clone())]])
        } else {
            Ok(vec![Vec::new()])
        }
    }
}

/// Resets its output to the first reset it is handed in each update, without its metadata, and
/// ignores the rest.
#[derive(Debug)]
struct First;

impl Node for First {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let first = inputs
            .iter()
            .flat_map(|input| input.changes)
            .find_map(|change| match change {
                Change::Reset(dataset) => Some(Change::Reset(stripped(dataset))),
                Change::Append(_) | Change::UpdateLast(_) | Change::Revise { .. } => None,
            });
        Ok(vec![first.into_iter().collect()])
    }
}

/// Answers a reset with one empty reset, and anything else with no changes.
#[derive(Debug)]
struct Ignore;

impl Node for Ignore {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        if context.starting_over() {
            Ok(vec![vec![Change::Reset(bars(&[]))]])
        } else {
            Ok(vec![Vec::new()])
        }
    }
}

/// Reads two inputs and resets its output to empty bars each time.
#[derive(Debug)]
struct Join;

impl Node for Join {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close(), needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![vec![Change::Reset(bars(&[]))]])
    }
}

/// Reads one input and has no outputs, like a sink. Records its context's
/// [`read_licence`](Context::read_licence) at each update.
#[derive(Debug, Default)]
struct Sink {
    seen: Rc<RefCell<Vec<Option<Licence>>>>,
    /// Whether its input may stay empty, as a panel's has to for a view wire.
    is_optional: bool,
}

impl Node for Sink {
    fn inputs(&self) -> Vec<Schema> {
        vec![if self.is_optional {
            bars_output()
        } else {
            needs_close()
        }]
    }
    fn input_is_optional(&self, _: usize) -> bool {
        self.is_optional
    }
    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.seen.borrow_mut().push(context.read_licence());
        Ok(Vec::new())
    }
}

/// Adds a [`Sink`] fed by `source`, and returns it with what it sees.
fn add_sink(graph: &mut Graph, source: NodeId) -> (NodeId, Rc<RefCell<Vec<Option<Licence>>>>) {
    let sink = Sink::default();
    let seen = Rc::clone(&sink.seen);
    (add_after(graph, source, Box::new(sink)), seen)
}

/// Adds `node` fed by `source`'s first output.
fn add_after(graph: &mut Graph, source: NodeId, node: Box<dyn Node>) -> NodeId {
    let id = graph.add_node(node, describe("node"));
    graph.connect(source.output(0), id.input(0)).unwrap();
    id
}

fn licence(graph: &Graph, node: NodeId) -> Option<Licence> {
    graph.licence(node.output(0))
}

/// Steps `graph` with `source` woken, so it sends its next batch.
fn send_next(graph: &mut Graph, source: NodeId) {
    graph.wake(source);
    graph.step(NOW).unwrap();
}

#[test]
fn a_node_that_drops_the_metadata_still_passes_the_licence_on() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([vec![Change::Reset(licensed_bars(
            &[1.0, 2.0],
            NO_REDISTRIBUTION,
        ))]]),
        describe("node"),
    );
    let first = add_after(&mut graph, source, Box::new(Scale(2.0)));
    let second = add_after(&mut graph, first, Box::new(Scale(3.0)));
    graph.step(NOW).unwrap();
    assert_eq!(
        graph.output(second.output(0)).map(Dataset::licence),
        Some(Licence::default()),
        "Scale's own columns have the default"
    );
    for (name, node) in [("source", source), ("first", first), ("second", second)] {
        assert_eq!(licence(&graph, node), Some(NO_REDISTRIBUTION), "{name}");
    }
}

#[test]
fn a_consumer_that_does_not_run_is_still_marked() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([
            vec![Change::Reset(bars(&[1.0, 2.0]))],
            vec![Change::Reset(licensed_bars(&[1.0, 2.0], NO_EXPORT))],
        ]),
        describe("node"),
    );
    let stripped = add_after(&mut graph, source, strip());
    let scaled = add_after(&mut graph, stripped, Box::new(Scale(2.0)));
    graph.step(NOW).unwrap();
    assert_eq!(licence(&graph, scaled), Some(Licence::default()), "free");
    let before = graph.output(scaled.output(0)).cloned();
    send_next(&mut graph, source);
    assert_eq!(
        graph.output(scaled.output(0)).cloned(),
        before,
        "the stripped rows didn't change, so Scale didn't run"
    );
    for (name, node) in [("stripped", stripped), ("scaled", scaled)] {
        assert_eq!(licence(&graph, node), Some(NO_EXPORT), "{name}");
    }
}

#[test]
fn a_node_that_keeps_earlier_rows_stays_licensed() {
    let mut graph = Graph::new();
    let licensed = graph.add_node(
        script([vec![Change::Reset(licensed_bars(&[1.0], NO_EXPORT))]]),
        describe("node"),
    );
    let free = graph.add_node(
        script([vec![Change::Reset(bars(&[5.0]))]]),
        describe("node"),
    );
    let hold = add_after(&mut graph, licensed, Box::<Hold>::default());
    graph.step(NOW).unwrap();
    graph.disconnect(hold.input(0));
    graph.connect(free.output(0), hold.input(0)).unwrap();
    graph.step(NOW).unwrap();
    assert_eq!(
        graph.output(hold.output(0)).map(close_column),
        Some([1.0].as_slice()),
        "still the licensed feed's rows"
    );
    assert_eq!(licence(&graph, hold), Some(NO_EXPORT));
}

#[test]
fn a_free_reset_does_not_relax_the_licence() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([
            vec![Change::Reset(licensed_bars(&[1.0], NO_EXPORT))],
            vec![Change::Reset(bars(&[1.0, 2.0]))],
        ]),
        describe("node"),
    );
    let first = add_after(&mut graph, source, strip());
    let second = add_after(&mut graph, first, strip());
    let scaled = add_after(&mut graph, source, Box::new(Scale(2.0)));
    graph.step(NOW).unwrap();
    send_next(&mut graph, source);
    assert_eq!(licence(&graph, source), Some(Licence::default()), "source");
    for (name, node) in [("first", first), ("second", second), ("scaled", scaled)] {
        assert_eq!(licence(&graph, node), Some(NO_EXPORT), "{name}");
    }
}

#[test]
fn the_record_only_gets_stricter() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([
            vec![Change::Reset(bars(&[1.0]))],
            vec![Change::Reset(licensed_bars(&[1.0], NO_EXPORT))],
            vec![Change::Reset(licensed_bars(&[1.0], NO_REDISTRIBUTION))],
            vec![Change::Reset(bars(&[1.0]))],
        ]),
        describe("node"),
    );
    let ignore = add_after(&mut graph, source, Box::new(Ignore));
    let both = NO_EXPORT.and(NO_REDISTRIBUTION);
    let expected = [
        ("unlicensed", Licence::default()),
        ("no export", NO_EXPORT),
        ("then no redistribution", both),
        ("then unlicensed", both),
    ];
    for (case, expected) in expected {
        send_next(&mut graph, source);
        assert_eq!(licence(&graph, ignore), Some(expected), "{case}");
    }
}

#[test]
fn a_node_connected_later_reads_the_licence_when_it_runs() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([vec![Change::Reset(licensed_bars(&[1.0], NO_EXPORT))]]),
        describe("node"),
    );
    graph.step(NOW).unwrap();
    let late = graph.add_node(Box::new(Scale(2.0)), describe("node"));
    let after = add_after(&mut graph, late, Box::new(Scale(3.0)));
    graph.connect(source.output(0), late.input(0)).unwrap();
    assert_eq!(
        graph.read_licence(late),
        Some(Licence::default()),
        "not read"
    );
    graph.step(NOW).unwrap();
    assert_eq!(graph.read_licence(late), Some(NO_EXPORT), "late");
    assert_eq!(graph.read_licence(after), Some(NO_EXPORT), "after");
}

#[test]
fn a_node_waiting_for_an_input_has_read_nothing() {
    let mut graph = Graph::new();
    let licensed = graph.add_node(
        script([vec![Change::Reset(licensed_bars(&[1.0], NO_EXPORT))]]),
        describe("node"),
    );
    let silent = graph.add_node(script([]), describe("node"));
    let join = graph.add_node(Box::new(Join), describe("node"));
    graph.connect(silent.output(0), join.input(0)).unwrap();
    graph.step(NOW).unwrap();
    graph.connect(licensed.output(0), join.input(1)).unwrap();
    graph.step(NOW).unwrap();
    assert_eq!(graph.read_licence(join), Some(Licence::default()));
}

#[test]
fn replacing_or_removing_a_node_clears_its_record() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([
            vec![Change::Reset(licensed_bars(&[1.0], NO_EXPORT))],
            vec![Change::Reset(bars(&[1.0]))],
        ]),
        describe("node"),
    );
    let scaled = add_after(&mut graph, source, Box::new(Scale(2.0)));
    let after = add_after(&mut graph, scaled, Box::new(Scale(3.0)));
    graph.step(NOW).unwrap();
    send_next(&mut graph, source);
    assert_eq!(graph.read_licence(scaled), Some(NO_EXPORT), "before");
    let description = NodeDescription {
        kind: String::from("scale"),
        settings: Vec::new(),
        settings_version: 1,
    };
    let mut factory =
        |_: &NodeDescription| -> Result<Box<dyn Node>, NodeError> { Ok(Box::new(Scale(2.0))) };
    graph.replace(scaled, description, &mut factory).unwrap();
    assert_eq!(
        graph.read_licence(scaled),
        Some(Licence::default()),
        "replaced"
    );
    graph.step(NOW).unwrap();
    assert_eq!(licence(&graph, scaled), Some(Licence::default()), "rerun");
    assert_eq!(
        licence(&graph, after),
        Some(NO_EXPORT),
        "after keeps its own"
    );
    assert!(graph.remove(after));
    assert_eq!(graph.read_licence(after), None, "removed");
}

#[test]
fn a_sink_reports_what_it_has_read() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([vec![Change::Reset(licensed_bars(
            &[1.0],
            NO_REDISTRIBUTION,
        ))]]),
        describe("node"),
    );
    let (sink, _) = add_sink(&mut graph, source);
    assert_eq!(
        graph.read_licence(sink),
        Some(Licence::default()),
        "not run"
    );
    graph.step(NOW).unwrap();
    assert_eq!(graph.read_licence(sink), Some(NO_REDISTRIBUTION), "run");
    assert_eq!(graph.licence(sink.output(0)), None, "no outputs");
}

/// A source that sends free bars, then a licensed reset that a free one replaces at once.
fn superseded_reset() -> Box<dyn Node> {
    script([
        vec![Change::Reset(bars(&[1.0]))],
        vec![
            Change::Reset(licensed_bars(&[1.0], NO_EXPORT)),
            Change::Reset(bars(&[2.0])),
        ],
    ])
}

#[test]
fn a_node_that_keeps_a_replaced_reset_stays_licensed() {
    let mut graph = Graph::new();
    let source = graph.add_node(superseded_reset(), describe("node"));
    let first = add_after(&mut graph, source, Box::new(First));
    graph.step(NOW).unwrap();
    send_next(&mut graph, source);
    assert_eq!(
        graph.output(source.output(0)).map(close_column),
        Some([2.0].as_slice()),
        "the source ends free"
    );
    assert_eq!(
        graph.output(first.output(0)).map(close_column),
        Some([1.0].as_slice()),
        "the node kept the licensed rows"
    );
    assert_eq!(licence(&graph, first), Some(NO_EXPORT));
}

#[test]
fn a_sink_handed_a_replaced_reset_reads_its_licence() {
    let mut graph = Graph::new();
    let source = graph.add_node(superseded_reset(), describe("node"));
    let (sink, seen) = add_sink(&mut graph, source);
    graph.step(NOW).unwrap();
    send_next(&mut graph, source);
    assert_eq!(graph.read_licence(sink), Some(NO_EXPORT));
    assert_eq!(
        *seen.borrow(),
        [Some(Licence::default()), Some(NO_EXPORT)],
        "what the sink's context said during each update"
    );
}

#[test]
fn a_node_sees_what_it_has_read_during_its_update() {
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([
            vec![Change::Reset(licensed_bars(&[1.0], NO_REDISTRIBUTION))],
            vec![Change::Append(licensed_bars(&[2.0], NO_REDISTRIBUTION))],
        ]),
        describe("node"),
    );
    let stripped = add_after(&mut graph, source, strip());
    let (_, seen) = add_sink(&mut graph, stripped);
    graph.step(NOW).unwrap();
    send_next(&mut graph, source);
    assert_eq!(
        *seen.borrow(),
        [Some(NO_REDISTRIBUTION), Some(NO_REDISTRIBUTION)],
        "the licence of the rows behind the stripped ones, in the update that hands them over"
    );
}

#[test]
fn a_panel_reads_what_a_view_wire_shows_under_its_licence() {
    let mut graph = Graph::new();
    let mut add = |licence| {
        let rows = licensed_bars(&[1.0], licence);
        graph.add_node(script([vec![Change::Reset(rows)]]), describe("node"))
    };
    let (first, second) = (add(NO_REDISTRIBUTION), add(NO_EXPORT));
    let sink = Sink {
        is_optional: true,
        ..Sink::default()
    };
    let seen = Rc::clone(&sink.seen);
    let panel = graph.add_node(Box::new(sink), describe("node"));
    for source in [first, second] {
        graph
            .connect_view(source.output(0), panel.input(0))
            .unwrap();
        graph.step(NOW).unwrap();
    }
    let both = NO_REDISTRIBUTION.and(NO_EXPORT);
    assert_eq!(
        *seen.borrow(),
        [Some(NO_REDISTRIBUTION), Some(both)],
        "a move adds the new source's rules to those of what it has read"
    );
    assert_eq!(graph.read_licence(panel), Some(both));
}

#[test]
fn any_licensed_input_forbids_the_output() {
    let mut graph = Graph::new();
    let free = graph.add_node(
        script([vec![Change::Reset(bars(&[1.0]))]]),
        describe("node"),
    );
    let licensed = graph.add_node(
        script([vec![Change::Reset(licensed_bars(&[1.0], NO_EXPORT))]]),
        describe("node"),
    );
    let join = graph.add_node(Box::new(Join), describe("node"));
    graph.connect(free.output(0), join.input(0)).unwrap();
    graph.connect(licensed.output(0), join.input(1)).unwrap();
    graph.step(NOW).unwrap();
    assert_eq!(licence(&graph, join), Some(NO_EXPORT));
}

#[test]
fn an_output_without_a_dataset_has_no_licence() {
    let mut graph = Graph::new();
    let source = graph.add_node(script([]), describe("node"));
    assert_eq!(licence(&graph, source), None, "before a step");
    graph.step(NOW).unwrap();
    assert_eq!(licence(&graph, source), None, "no reset sent");
    assert_eq!(graph.licence(source.output(1)), None, "no such port");
    assert_eq!(graph.read_licence(NodeId(9)), None, "no such node");
}

#[test]
fn a_context_built_outside_a_graph_carries_the_licence_it_is_given() {
    let mut rng = crate::rng::Rng::new(0);
    let context = Context::new(NOW, &mut rng, false);
    assert_eq!(context.read_licence(), None, "unknown by default");
    let context = context.with_read_licence(NO_EXPORT);
    assert_eq!(context.read_licence(), Some(NO_EXPORT), "given");
}
