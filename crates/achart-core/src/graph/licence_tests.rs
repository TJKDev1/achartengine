use super::tests::{Scale, bars, bars_output, needs_close, script};
use super::{Context, Graph, Input, Node, NodeError, NodeId};
use crate::change::Change;
use crate::column::Timestamp;
use crate::dataset::Dataset;
use crate::meta::{ColumnMeta, Licence, LicenceRule};
use crate::schema::Schema;
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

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

/// Answers a reset with one empty reset, and anything else with no changes, so its output
/// keeps rows worked out from what it read before.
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

/// Adds `node` fed by `source`'s first output.
fn add_after(graph: &mut Graph, source: NodeId, node: Box<dyn Node>) -> NodeId {
    let id = graph.add_node(node);
    graph.connect(source.output(0), id.input(0)).unwrap();
    id
}

fn licence(graph: &Graph, node: NodeId) -> Option<Licence> {
    graph.licence(node.output(0))
}

#[test]
fn a_node_that_drops_the_metadata_still_passes_the_licence_on() {
    let mut graph = Graph::new();
    let source = graph.add_node(script([vec![Change::Reset(licensed_bars(
        &[1.0, 2.0],
        NO_REDISTRIBUTION,
    ))]]));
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
fn a_reset_sets_the_inherited_licence_to_the_inputs() {
    let mut graph = Graph::new();
    let source = graph.add_node(script([
        vec![Change::Reset(licensed_bars(&[1.0], NO_EXPORT))],
        vec![Change::Reset(bars(&[1.0]))],
    ]));
    let scaled = add_after(&mut graph, source, Box::new(Scale(2.0)));
    graph.step(NOW).unwrap();
    assert_eq!(licence(&graph, scaled), Some(NO_EXPORT), "licensed");
    graph.wake(source);
    graph.step(NOW).unwrap();
    assert_eq!(
        licence(&graph, scaled),
        Some(Licence::default()),
        "after a reset of unlicensed bars"
    );
}

#[test]
fn without_a_reset_the_inherited_licence_only_forbids_more() {
    let mut graph = Graph::new();
    let source = graph.add_node(script([
        vec![Change::Reset(bars(&[1.0]))],
        vec![Change::Reset(licensed_bars(&[1.0], NO_EXPORT))],
        vec![Change::Reset(licensed_bars(&[1.0], NO_REDISTRIBUTION))],
        vec![Change::Reset(bars(&[1.0]))],
    ]));
    let ignore = add_after(&mut graph, source, Box::new(Ignore));
    let both = NO_EXPORT.and(NO_REDISTRIBUTION);
    let expected = [
        ("unlicensed", Licence::default()),
        ("no export", NO_EXPORT),
        ("then no redistribution", both),
        ("then unlicensed", both),
    ];
    for (case, expected) in expected {
        graph.wake(source);
        graph.step(NOW).unwrap();
        assert_eq!(licence(&graph, ignore), Some(expected), "{case}");
    }
}

#[test]
fn any_licensed_input_forbids_the_output() {
    let mut graph = Graph::new();
    let free = graph.add_node(script([vec![Change::Reset(bars(&[1.0]))]]));
    let licensed = graph.add_node(script([vec![Change::Reset(licensed_bars(
        &[1.0],
        NO_EXPORT,
    ))]]));
    let join = graph.add_node(Box::new(Join));
    graph.connect(free.output(0), join.input(0)).unwrap();
    graph.connect(licensed.output(0), join.input(1)).unwrap();
    graph.step(NOW).unwrap();
    assert_eq!(licence(&graph, join), Some(NO_EXPORT));
}

#[test]
fn an_output_without_a_dataset_has_no_licence() {
    let mut graph = Graph::new();
    let source = graph.add_node(script([]));
    assert_eq!(licence(&graph, source), None, "before a step");
    graph.step(NOW).unwrap();
    assert_eq!(licence(&graph, source), None, "no reset sent");
    assert_eq!(graph.licence(source.output(1)), None, "no such port");
}
