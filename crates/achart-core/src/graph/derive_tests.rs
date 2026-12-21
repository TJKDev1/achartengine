//! Tests of output schemas derived from the inputs (#70).

use super::replay_tests::describe;
use super::tests::{bars_output, needs_close};
use super::{
    ConnectError, Connection, Context, Graph, Input, Node, NodeError, NodeId, RunError, SavedGraph,
    SavedHistory, SavedNode, Unconnected,
};
use crate::change::Change;
use crate::column::{Column, ColumnType, ColumnValues, Timestamp};
use crate::dataset::Dataset;
use crate::description::NodeDescription;
use crate::schema::{ColumnSpec, Schema, SchemaMismatch};
use crate::{InputPort, OutputPort};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// `t`, `close` and `volume`, keyed by `t`.
fn volume_bars() -> Dataset {
    Dataset::new(
        vec![
            Column::new("t", ColumnValues::Timestamp(vec![Timestamp(1)])),
            Column::new("close", ColumnValues::F64(vec![10.0])),
            Column::new("volume", ColumnValues::F64(vec![5.0])),
        ],
        Some("t"),
    )
    .unwrap()
}

/// `t` and `close`, keyed by `t`.
fn close_bars() -> Dataset {
    Dataset::new(
        vec![
            Column::new("t", ColumnValues::Timestamp(vec![Timestamp(1)])),
            Column::new("close", ColumnValues::F64(vec![10.0])),
        ],
        Some("t"),
    )
    .unwrap()
}

/// What a [`Reader`] reads: `close` and `volume`, with a time key.
fn needs_volume() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("close", ColumnType::F64),
            ColumnSpec::new("volume", ColumnType::F64),
        ],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

/// A source that resets to its dataset once, and declares the dataset's schema.
#[derive(Debug)]
struct Source(Dataset);

impl Node for Source {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![self.0.schema()]
    }
    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let changes = if context.starting_over() {
            vec![Change::Reset(self.0.clone())]
        } else {
            Vec::new()
        };
        Ok(vec![changes])
    }
}

/// How a [`Pass`] derives its output schemas.
#[derive(Clone, Copy, Debug)]
enum Derive {
    /// The schema of what feeds its input, as a pass-through should.
    Input,
    /// Its input's schema, with the `orders` tag added.
    AddTag,
    /// Its input's schema twice, though it has one output.
    TwoOutputs,
    /// A schema without the `close` its declared output promises.
    WithoutClose,
}

/// Passes its input on unchanged, and derives its output schema as `derive` says. Its declared
/// output has `t` and `close`. With `drop_volume` it sends its input without the `volume`
/// column, breaking the schema it derives.
#[derive(Debug)]
struct Pass {
    derive: Derive,
    drop_volume: bool,
}

impl Pass {
    fn boxed(derive: Derive) -> Box<dyn Node> {
        Box::new(Self {
            derive,
            drop_volume: false,
        })
    }

    fn sent(&self, dataset: &Dataset) -> Dataset {
        if !self.drop_volume {
            return dataset.clone();
        }
        let columns = dataset
            .columns()
            .iter()
            .filter(|column| column.name != "volume")
            .cloned()
            .collect();
        Dataset::new(columns, Some("t")).unwrap()
    }
}

impl Node for Pass {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn outputs_for(&self, inputs: &[Schema]) -> Vec<Schema> {
        let input = inputs.first().cloned().unwrap_or_default();
        match self.derive {
            Derive::Input => vec![input],
            Derive::AddTag => vec![Schema {
                tags: vec!["orders".to_owned()],
                ..input
            }],
            Derive::TwoOutputs => vec![input.clone(), input],
            Derive::WithoutClose => vec![Schema {
                columns: vec![ColumnSpec::new("volume", ColumnType::F64)],
                ..input
            }],
        }
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [input] = inputs else {
            panic!("Pass has one input, got {}", inputs.len());
        };
        let changes = input.changes.iter().map(|change| match change {
            Change::Reset(rows) => Change::Reset(self.sent(rows)),
            other @ (Change::Append(_) | Change::UpdateLast(_) | Change::Revise { .. }) => {
                other.clone()
            }
        });
        Ok(vec![changes.collect()])
    }
}

/// Reads `close` and `volume`, and has no outputs.
#[derive(Debug)]
struct Reader;

impl Node for Reader {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_volume()]
    }
    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(Vec::new())
    }
}

/// A [`Pass`] with a second input, of any schema, that a feedback edge can feed. Its output
/// derives from input 0 alone.
#[derive(Debug)]
struct Looped;

impl Node for Looped {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close(), Schema::default()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn outputs_for(&self, inputs: &[Schema]) -> Vec<Schema> {
        vec![inputs.first().cloned().unwrap_or_default()]
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [input, _] = inputs else {
            panic!("Looped has two inputs, got {}", inputs.len());
        };
        Ok(vec![input.changes.to_vec()])
    }
}

/// Builds the nodes these tests use from their kinds.
pub(super) fn build(description: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    Ok(match description.kind.as_str() {
        "volume" => Box::new(Source(volume_bars())),
        "close" => Box::new(Source(close_bars())),
        "pass" => Pass::boxed(Derive::Input),
        "reader" => Box::new(Reader),
        "looped" => Box::new(Looped),
        other => {
            return Err(NodeError {
                message: String::from(other),
            });
        }
    })
}

fn add(graph: &mut Graph, kind: &str) -> NodeId {
    graph.add_described(describe(kind), &mut build).unwrap()
}

/// `volume → pass → pass → reader`, wired.
struct Chain {
    graph: Graph,
    source: NodeId,
    first: NodeId,
    second: NodeId,
    reader: NodeId,
}

impl Chain {
    fn new() -> Self {
        let mut graph = Graph::new();
        let source = add(&mut graph, "volume");
        let first = add(&mut graph, "pass");
        let second = add(&mut graph, "pass");
        let reader = add(&mut graph, "reader");
        graph.connect(source.output(0), first.input(0)).unwrap();
        graph.connect(first.output(0), second.input(0)).unwrap();
        graph.connect(second.output(0), reader.input(0)).unwrap();
        Self {
            graph,
            source,
            first,
            second,
            reader,
        }
    }

    /// The last pass's connection into the reader.
    fn read_wire(&self) -> Connection {
        Connection::forward(self.second.output(0), self.reader.input(0))
    }

    /// What feeds the reader.
    fn reader_source(&self) -> Option<OutputPort> {
        source_of(&self.graph, self.reader.input(0))
    }
}

fn source_of(graph: &Graph, input: InputPort) -> Option<OutputPort> {
    super::wiring::connection_into(&graph.ports, input).map(|connection| connection.from)
}

#[test]
fn an_output_has_its_declared_schema_until_every_input_is_connected() {
    let mut graph = Graph::new();
    let source = add(&mut graph, "volume");
    let pass = add(&mut graph, "pass");
    assert_eq!(
        graph.output_schema(pass.output(0)),
        Some(&bars_output()),
        "unconnected"
    );
    graph.connect(source.output(0), pass.input(0)).unwrap();
    assert_eq!(
        graph.output_schema(pass.output(0)),
        Some(&volume_bars().schema()),
        "fed bars with a volume"
    );
    assert_eq!(graph.output_schema(pass.output(1)), None, "no such port");
}

#[test]
fn a_node_without_inputs_derives_its_schemas_when_added() {
    #[derive(Debug)]
    struct Derives;
    impl Node for Derives {
        fn inputs(&self) -> Vec<Schema> {
            Vec::new()
        }
        fn outputs(&self) -> Vec<Schema> {
            vec![bars_output()]
        }
        fn outputs_for(&self, _: &[Schema]) -> Vec<Schema> {
            vec![volume_bars().schema()]
        }
        fn update(
            &mut self,
            _: &mut Context<'_>,
            _: &[Input<'_>],
        ) -> Result<Vec<Vec<Change>>, NodeError> {
            Ok(vec![Vec::new()])
        }
    }
    let mut graph = Graph::new();
    let node = graph.add_node(Box::new(Derives), describe("derives"));
    assert_eq!(
        graph.output_schema(node.output(0)),
        Some(&volume_bars().schema())
    );
}

#[test]
fn a_connection_can_rely_on_a_passed_through_column() {
    let mut graph = Graph::new();
    let source = add(&mut graph, "volume");
    let pass = add(&mut graph, "pass");
    let reader = add(&mut graph, "reader");
    assert_eq!(
        graph.connect(pass.output(0), reader.input(0)),
        Err(ConnectError::Mismatch {
            from: pass.output(0),
            to: reader.input(0),
            mismatch: SchemaMismatch::MissingColumn {
                column: "volume".to_owned()
            },
        }),
        "unfed, the pass promises only its declared columns"
    );
    graph.connect(source.output(0), pass.input(0)).unwrap();
    graph.connect(pass.output(0), reader.input(0)).unwrap();
    graph.step(Timestamp(1)).unwrap();
    assert_eq!(graph.take_dropped(), Vec::new(), "nothing was dropped");
}

#[test]
fn rewiring_upstream_drops_the_connections_that_no_longer_fit() {
    let mut chain = Chain::new();
    let graph = &mut chain.graph;
    graph.disconnect(chain.first.input(0)).unwrap();
    assert_eq!(
        graph.output_schema(chain.second.output(0)),
        Some(&bars_output()),
        "the change reaches the second pass"
    );
    assert_eq!(chain.reader_source(), None, "the reader lost its input");
    assert_eq!(
        source_of(&chain.graph, chain.second.input(0)),
        Some(chain.first.output(0)),
        "the second pass still takes the first's close"
    );
    assert_eq!(chain.graph.take_dropped(), vec![chain.read_wire()]);
    assert_eq!(
        chain.graph.take_dropped(),
        Vec::new(),
        "already handed over"
    );

    let close = add(&mut chain.graph, "close");
    chain
        .graph
        .connect(close.output(0), chain.first.input(0))
        .unwrap();
    assert_eq!(
        chain
            .graph
            .connect(chain.second.output(0), chain.reader.input(0)),
        Err(ConnectError::Mismatch {
            from: chain.second.output(0),
            to: chain.reader.input(0),
            mismatch: SchemaMismatch::MissingColumn {
                column: "volume".to_owned()
            },
        }),
        "a source without a volume gives none downstream"
    );
}

#[test]
fn an_undo_connects_the_dropped_connections_again() {
    let mut chain = Chain::new();
    chain.graph.disconnect(chain.first.input(0)).unwrap();
    assert!(chain.graph.undo(&mut build).unwrap().is_step());
    assert_eq!(chain.reader_source(), Some(chain.second.output(0)));
    assert_eq!(
        chain.graph.output_schema(chain.second.output(0)),
        Some(&volume_bars().schema())
    );
    assert!(chain.graph.redo(&mut build).unwrap().is_step());
    assert_eq!(chain.reader_source(), None, "the redo drops it again");
}

#[test]
fn a_dropped_connection_made_again_is_no_longer_reported() {
    let mut chain = Chain::new();
    chain.graph.disconnect(chain.first.input(0)).unwrap();
    assert!(chain.graph.undo(&mut build).unwrap().is_step());
    assert_eq!(
        chain.graph.take_dropped(),
        Vec::new(),
        "the undo connected the dropped wire again"
    );

    chain.graph.disconnect(chain.first.input(0)).unwrap();
    chain
        .graph
        .connect(chain.source.output(0), chain.first.input(0))
        .unwrap();
    let other_source = add(&mut chain.graph, "volume");
    let other_reader = add(&mut chain.graph, "reader");
    chain
        .graph
        .connect(other_source.output(0), other_reader.input(0))
        .unwrap();
    assert_eq!(
        chain.graph.take_dropped(),
        vec![chain.read_wire()],
        "another connection leaves the dropped wire listed"
    );
    chain.graph.disconnect(chain.first.input(0)).unwrap();
    chain
        .graph
        .connect(chain.source.output(0), chain.first.input(0))
        .unwrap();
    let Connection { from, to, .. } = chain.read_wire();
    chain.graph.connect(from, to).unwrap();
    assert_eq!(
        chain.graph.take_dropped(),
        Vec::new(),
        "the host connected the dropped wire again"
    );
}

#[test]
fn an_undo_of_a_connect_puts_back_what_it_dropped() {
    let mut chain = Chain::new();
    chain.graph.disconnect(chain.first.input(0)).unwrap();
    assert!(chain.graph.undo(&mut build).unwrap().is_step());
    // Swap the source for one without a volume by hand, as two edits.
    let close = add(&mut chain.graph, "close");
    chain.graph.disconnect(chain.first.input(0)).unwrap();
    chain
        .graph
        .connect(close.output(0), chain.first.input(0))
        .unwrap();
    assert!(
        chain.graph.undo(&mut build).unwrap().is_step(),
        "undoes the connect"
    );
    assert!(
        chain.graph.undo(&mut build).unwrap().is_step(),
        "undoes the disconnect"
    );
    assert_eq!(chain.reader_source(), Some(chain.second.output(0)));
    assert_eq!(
        source_of(&chain.graph, chain.first.input(0)),
        Some(chain.source.output(0))
    );
}

#[test]
fn removing_a_source_drops_what_relied_on_it_downstream() {
    let mut chain = Chain::new();
    assert!(chain.graph.remove(chain.source));
    assert_eq!(
        chain.graph.take_dropped(),
        vec![chain.read_wire()],
        "the removed node's own connection isn't listed"
    );
    assert!(chain.graph.undo(&mut build).unwrap().is_step());
    assert_eq!(chain.reader_source(), Some(chain.second.output(0)));
}

#[test]
fn replacing_a_source_rederives_downstream() {
    let mut chain = Chain::new();
    chain
        .graph
        .replace(chain.source, describe("close"), &mut build)
        .unwrap();
    assert_eq!(chain.reader_source(), None);
    assert_eq!(chain.graph.take_dropped(), vec![chain.read_wire()]);
    assert!(chain.graph.undo(&mut build).unwrap().is_step());
    assert_eq!(chain.reader_source(), Some(chain.second.output(0)));
}

#[test]
fn replacing_a_node_reports_the_connections_it_drops() {
    let mut chain = Chain::new();
    chain
        .graph
        .replace(chain.second, describe("close"), &mut build)
        .unwrap();
    assert_eq!(
        chain.graph.take_dropped(),
        vec![
            Connection::forward(chain.first.output(0), chain.second.input(0)),
            chain.read_wire()
        ],
        "a source has no input, and its bars have no volume"
    );
}

#[test]
fn a_replaced_pass_keeps_connections_that_rely_on_its_derived_schema() {
    let mut chain = Chain::new();
    chain
        .graph
        .replace(chain.second, describe("pass"), &mut build)
        .unwrap();
    assert_eq!(chain.graph.take_dropped(), Vec::new());
    assert_eq!(chain.reader_source(), Some(chain.second.output(0)));
}

#[test]
fn a_restart_keeps_the_derived_schemas() {
    let mut chain = Chain::new();
    chain.graph.restart(chain.first, &mut build).unwrap();
    assert_eq!(
        chain.graph.output_schema(chain.second.output(0)),
        Some(&volume_bars().schema())
    );
    assert_eq!(chain.reader_source(), Some(chain.second.output(0)));
    assert_eq!(chain.graph.take_dropped(), Vec::new());
}

#[test]
fn a_replay_drops_the_same_connections() {
    let mut chain = Chain::new();
    chain.graph.step(Timestamp(1)).unwrap();
    chain.graph.disconnect(chain.first.input(0)).unwrap();
    chain.graph.step(Timestamp(2)).unwrap();
    let mut replayed = Graph::new();
    for step in &chain.graph.journal().steps {
        replayed.replay(step, &mut build).unwrap();
    }
    assert_eq!(replayed.take_dropped(), chain.graph.take_dropped());
    assert_eq!(source_of(&replayed, chain.reader.input(0)), None);
}

#[test]
fn a_derived_schema_that_breaks_the_rules_gives_way_to_the_declared_one() {
    let cases = [
        (
            Derive::AddTag,
            volume_bars().schema(),
            "a tag the port doesn't declare is dropped, and the rest stands",
        ),
        (
            Derive::TwoOutputs,
            bars_output(),
            "two schemas for one output",
        ),
        (
            Derive::WithoutClose,
            bars_output(),
            "a schema without a declared column",
        ),
    ];
    for (derive, expected, case) in cases {
        let mut graph = Graph::new();
        let source = add(&mut graph, "volume");
        let pass = graph.add_node(Pass::boxed(derive), describe("pass"));
        graph.connect(source.output(0), pass.input(0)).unwrap();
        assert_eq!(
            graph.output_schema(pass.output(0)),
            Some(&expected),
            "{case}"
        );
    }
}

#[test]
fn a_tagged_port_keeps_its_tags_whatever_it_derives() {
    #[derive(Debug)]
    struct Tagged;
    impl Node for Tagged {
        fn inputs(&self) -> Vec<Schema> {
            vec![needs_close()]
        }
        fn outputs(&self) -> Vec<Schema> {
            vec![Schema {
                tags: vec!["orders".to_owned()],
                ..bars_output()
            }]
        }
        fn outputs_for(&self, inputs: &[Schema]) -> Vec<Schema> {
            inputs.to_vec()
        }
        fn update(
            &mut self,
            _: &mut Context<'_>,
            _: &[Input<'_>],
        ) -> Result<Vec<Vec<Change>>, NodeError> {
            Ok(vec![Vec::new()])
        }
    }
    let mut graph = Graph::new();
    let source = add(&mut graph, "volume");
    let tagged = graph.add_node(Box::new(Tagged), describe("tagged"));
    graph.connect(source.output(0), tagged.input(0)).unwrap();
    assert_eq!(
        graph.output_schema(tagged.output(0)),
        Some(&Schema {
            tags: vec!["orders".to_owned()],
            ..volume_bars().schema()
        })
    );
}

#[test]
fn a_reset_is_checked_against_the_derived_schema() {
    let mut graph = Graph::new();
    let source = add(&mut graph, "volume");
    let pass = graph.add_node(
        Box::new(Pass {
            derive: Derive::Input,
            drop_volume: true,
        }),
        describe("pass"),
    );
    graph.connect(source.output(0), pass.input(0)).unwrap();
    assert_eq!(
        graph.step(Timestamp(1)),
        Err(vec![RunError::OutputMismatch {
            output: pass.output(0),
            mismatch: SchemaMismatch::MissingColumn {
                column: "volume".to_owned()
            },
        }])
    );
}

#[test]
fn a_node_derives_its_declared_schemas_unless_it_says_otherwise() {
    let source = Source(volume_bars());
    assert_eq!(source.outputs_for(&[]), source.outputs());
}

/// A saved graph with `kinds` as nodes 0, 1, … and a connection from output 0 to input 0 for
/// each `(from, to)` in `wires`, in that order.
fn saved(kinds: &[&str], wires: &[(usize, usize)]) -> SavedGraph {
    SavedGraph {
        seed: 0,
        nodes: kinds
            .iter()
            .enumerate()
            .map(|(id, kind)| SavedNode {
                id: NodeId::from_index(id),
                description: describe(kind),
            })
            .collect(),
        connections: wires
            .iter()
            .map(|&(from, to)| {
                Connection::forward(
                    NodeId::from_index(from).output(0),
                    NodeId::from_index(to).input(0),
                )
            })
            .collect(),
        drawings: Vec::new(),
        windows: alloc::collections::BTreeSet::new(),
        charts: alloc::collections::BTreeMap::new(),
        owners: alloc::collections::BTreeMap::new(),
        layers: alloc::collections::BTreeMap::new(),
        series: Vec::new(),
        history: SavedHistory::default(),
    }
}

#[test]
fn a_load_connects_a_source_before_what_relies_on_its_derived_schema() {
    // The reader's connection is saved first, since the reader has the lowest id, but it fits
    // only once the pass is fed the volume.
    let file = saved(&["reader", "volume", "pass"], &[(2, 0), (1, 2)]);
    let loaded = Graph::load(&file, &mut build).unwrap();
    assert_eq!(loaded.unconnected, Vec::new(), "every connection fits");
    let mut graph = loaded.graph;
    assert_eq!(
        source_of(&graph, NodeId::from_index(0).input(0)),
        Some(NodeId::from_index(2).output(0)),
        "the reader reads the pass"
    );
    assert_eq!(graph.take_dropped(), Vec::new(), "nothing was dropped");
    graph.step(Timestamp(1)).unwrap();
}

#[test]
fn a_load_reports_a_connection_the_rebuilt_source_no_longer_derives_for() {
    // The source's plugin changed: it no longer gives a volume, so the pass doesn't pass one on.
    let mut without_volume = |description: &NodeDescription| -> Result<Box<dyn Node>, NodeError> {
        match description.kind.as_str() {
            "volume" => Ok(Box::new(Source(close_bars()))),
            _ => build(description),
        }
    };
    let file = saved(&["volume", "pass", "reader"], &[(0, 1), (1, 2)]);
    let loaded = Graph::load(&file, &mut without_volume).unwrap();
    let pass = NodeId::from_index(1);
    let reader = NodeId::from_index(2);
    assert_eq!(
        loaded.unconnected,
        vec![Unconnected {
            connection: Connection::forward(pass.output(0), reader.input(0)),
            error: ConnectError::Mismatch {
                from: pass.output(0),
                to: reader.input(0),
                mismatch: SchemaMismatch::MissingColumn {
                    column: "volume".to_owned()
                },
            },
        }],
        "the reader's connection is reported"
    );
    let mut graph = loaded.graph;
    assert_eq!(
        source_of(&graph, pass.input(0)),
        Some(NodeId::from_index(0).output(0)),
        "the pass is still fed"
    );
    assert_eq!(graph.take_dropped(), Vec::new(), "the list starts empty");
    graph.step(Timestamp(1)).unwrap();
    assert!(
        graph.output(pass.output(0)).is_some(),
        "the pass runs without the reader"
    );
}

#[test]
fn a_load_tries_connections_around_a_cycle_in_the_order_saved() {
    let file = saved(&["pass", "pass"], &[(0, 1), (1, 0)]);
    let loaded = Graph::load(&file, &mut build).unwrap();
    let (first, second) = (NodeId::from_index(0), NodeId::from_index(1));
    assert_eq!(
        source_of(&loaded.graph, second.input(0)),
        Some(first.output(0)),
        "the first connection is made"
    );
    assert_eq!(
        loaded.unconnected,
        vec![Unconnected {
            connection: Connection::forward(second.output(0), first.input(0)),
            error: ConnectError::Cycle {
                from: second.output(0),
                to: first.input(0),
            },
        }],
        "the second would close the cycle"
    );
}

#[test]
fn a_feedback_edge_hands_on_the_declared_schema() {
    // The pass derives a volume from its source, but a feedback edge from it promises only the
    // pass's declared columns, so a reader that needs the volume can't take it that way.
    let mut graph = Graph::new();
    let source = add(&mut graph, "volume");
    let pass = add(&mut graph, "pass");
    let reader = add(&mut graph, "reader");
    graph.connect(source.output(0), pass.input(0)).unwrap();
    assert_eq!(
        graph.connect_feedback(pass.output(0), reader.input(0)),
        Err(ConnectError::Mismatch {
            from: pass.output(0),
            to: reader.input(0),
            mismatch: SchemaMismatch::MissingColumn {
                column: "volume".to_owned()
            },
        })
    );
    graph.connect(pass.output(0), reader.input(0)).unwrap();
}

#[test]
fn what_a_feedback_edge_feeds_derives_from_the_declared_schema() {
    // `volume → first`, and `first` fed back into `second`.
    let mut graph = Graph::new();
    let source = add(&mut graph, "volume");
    let first = add(&mut graph, "pass");
    let second = add(&mut graph, "pass");
    graph.connect(source.output(0), first.input(0)).unwrap();
    graph
        .connect_feedback(first.output(0), second.input(0))
        .unwrap();
    assert_eq!(
        graph.output_schema(first.output(0)),
        Some(&volume_bars().schema()),
        "the first pass derives the volume"
    );
    assert_eq!(
        graph.output_schema(second.output(0)),
        Some(&bars_output()),
        "the second derives from the first's declared schema"
    );
    graph.disconnect(first.input(0)).unwrap();
    assert_eq!(
        graph.output_schema(second.output(0)),
        Some(&bars_output()),
        "a change upstream of the feedback edge's source doesn't reach its target"
    );
    assert_eq!(graph.take_dropped(), Vec::new(), "the feedback edge stays");
    assert_eq!(
        source_of(&graph, second.input(0)),
        Some(first.output(0)),
        "still fed back"
    );
    graph.step(Timestamp(1)).unwrap();
}

#[test]
fn a_load_makes_a_feedback_edge_before_what_relies_on_its_targets_derived_schema() {
    // `volume → looped → reader`, and `looped → pass`, with the pass fed back into the
    // looped node's input 1. The looped node derives the volume only once both its inputs are
    // connected, and the feedback edge needn't wait for the pass's inputs.
    let mut file = saved(
        &["reader", "volume", "looped", "pass"],
        &[(2, 0), (1, 2), (2, 3)],
    );
    let feedback = Connection::feedback(
        NodeId::from_index(3).output(0),
        NodeId::from_index(2).input(1),
    );
    file.connections.insert(2, feedback);
    let loaded = Graph::load(&file, &mut build).unwrap();
    assert_eq!(loaded.unconnected, Vec::new(), "every connection fits");
    assert_eq!(loaded.graph.save().connections, file.connections);
}
