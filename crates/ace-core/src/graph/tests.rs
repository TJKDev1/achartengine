use super::{ConnectError, Graph, Node, NodeError, NodeId, RunError};
use crate::column::{Column, ColumnType, ColumnValues, Timestamp};
use crate::dataset::Dataset;
use crate::schema::{ColumnSpec, Schema, SchemaMismatch};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

/// `t` and `close`, keyed by `t`: what every test node writes.
fn bars_output() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("t", ColumnType::Timestamp),
            ColumnSpec::new("close", ColumnType::F64),
        ],
        key: Some(ColumnType::Timestamp),
    }
}

/// What every test node with an input reads: `close`, with a time key of any name.
fn needs_close() -> Schema {
    Schema {
        columns: vec![ColumnSpec::new("close", ColumnType::F64)],
        key: Some(ColumnType::Timestamp),
    }
}

fn bars(closes: &[f64]) -> Dataset {
    let times = (1..).take(closes.len()).map(Timestamp).collect();
    Dataset::new(
        vec![
            Column::new("t", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(closes.to_vec())),
        ],
        Some("t"),
    )
    .unwrap()
}

fn close_values(dataset: Option<&Dataset>) -> Vec<f64> {
    match dataset.and_then(|d| d.column("close")).map(|c| &c.values) {
        Some(ColumnValues::F64(values)) => values.clone(),
        other => panic!("expected a close column, got {other:?}"),
    }
}

fn close_slice(dataset: &Dataset) -> Result<&[f64], NodeError> {
    match dataset.column("close").map(|c| &c.values) {
        Some(ColumnValues::F64(values)) => Ok(values),
        _ => Err(NodeError {
            message: "no close column".to_owned(),
        }),
    }
}

/// A source of bars with fixed closes.
#[derive(Debug)]
struct Source(Vec<f64>);

impl Node for Source {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn run(&mut self, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
        Ok(vec![bars(&self.0)])
    }
}

/// Multiplies each close by a factor.
#[derive(Debug)]
struct Scale(f64);

impl Node for Scale {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn run(&mut self, inputs: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
        let [input] = inputs else {
            panic!("Scale has one input, got {}", inputs.len());
        };
        let scaled: Vec<f64> = close_slice(input)?.iter().map(|c| c * self.0).collect();
        Ok(vec![bars(&scaled)])
    }
}

/// Subtracts input 1's closes from input 0's, so the order of the inputs shows.
#[derive(Debug)]
struct Difference;

impl Node for Difference {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close(), needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn run(&mut self, inputs: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
        let [left, right] = inputs else {
            panic!("Difference has two inputs, got {}", inputs.len());
        };
        let left = close_slice(left)?;
        let right = close_slice(right)?;
        let difference: Vec<f64> = left.iter().zip(right).map(|(l, r)| l - r).collect();
        Ok(vec![bars(&difference)])
    }
}

/// A node with one input that returns whatever it was given.
#[derive(Debug)]
struct Returns(Result<Vec<Dataset>, NodeError>);

impl Node for Returns {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn run(&mut self, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
        self.0.clone()
    }
}

/// Returns closes unchanged on its first run and fails on every run after.
#[derive(Debug, Default)]
struct FailsAfterFirstRun {
    has_run: bool,
}

impl Node for FailsAfterFirstRun {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }
    fn run(&mut self, inputs: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
        if self.has_run {
            return Err(NodeError {
                message: "failed after its first run".to_owned(),
            });
        }
        self.has_run = true;
        Ok(inputs.iter().map(|&input| input.clone()).collect())
    }
}

/// Only used to test `connect`, never run. Reads closes but declares an output with only `t`, which no other test node accepts.
#[derive(Debug)]
struct TimesOnly;

impl Node for TimesOnly {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: vec![ColumnSpec::new("t", ColumnType::Timestamp)],
            key: Some(ColumnType::Timestamp),
        }]
    }
    fn run(&mut self, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
        Ok(Vec::new())
    }
}

#[test]
fn a_chain_runs_and_caches_every_output() {
    let mut graph = Graph::new();
    let source = graph.add_node(Box::new(Source(vec![1.0, 2.0, 3.0])));
    let double = graph.add_node(Box::new(Scale(2.0)));
    let tenfold = graph.add_node(Box::new(Scale(10.0)));
    graph.connect(source.output(0), double.input(0)).unwrap();
    graph.connect(double.output(0), tenfold.input(0)).unwrap();

    assert_eq!(
        graph.output(tenfold.output(0)),
        None,
        "nothing before a run"
    );
    graph.run().unwrap();
    assert_eq!(
        close_values(graph.output(double.output(0))),
        [2.0, 4.0, 6.0],
        "middle node"
    );
    assert_eq!(
        close_values(graph.output(tenfold.output(0))),
        [20.0, 40.0, 60.0],
        "last node"
    );
    assert_eq!(graph.output(tenfold.output(1)), None, "no such port");
}

#[test]
fn nodes_run_after_their_inputs_whatever_order_they_were_added_in() {
    let mut graph = Graph::new();
    let double = graph.add_node(Box::new(Scale(2.0)));
    let source = graph.add_node(Box::new(Source(vec![1.0])));
    graph.connect(source.output(0), double.input(0)).unwrap();

    assert_eq!(graph.order(), [source, double], "source first");
    graph.run().unwrap();
    assert_eq!(
        close_values(graph.output(double.output(0))),
        [2.0],
        "doubled"
    );
}

#[test]
fn inputs_arrive_in_port_order() {
    let mut graph = Graph::new();
    let source = graph.add_node(Box::new(Source(vec![1.0, 2.0])));
    let triple = graph.add_node(Box::new(Scale(3.0)));
    let difference = graph.add_node(Box::new(Difference));
    graph.connect(source.output(0), triple.input(0)).unwrap();
    // Connect port 1 first, to show that the port number decides, not the connection order.
    graph
        .connect(source.output(0), difference.input(1))
        .unwrap();
    graph
        .connect(triple.output(0), difference.input(0))
        .unwrap();

    graph.run().unwrap();
    assert_eq!(
        close_values(graph.output(difference.output(0))),
        [2.0, 4.0],
        "tripled minus original"
    );
}

#[test]
fn ready_nodes_run_in_the_order_they_were_added() {
    let mut graph = Graph::new();
    let first = graph.add_node(Box::new(Source(vec![1.0])));
    let second = graph.add_node(Box::new(Source(vec![1.0])));
    let fed_by_second = graph.add_node(Box::new(Scale(1.0)));
    let fed_by_first = graph.add_node(Box::new(Scale(1.0)));
    graph
        .connect(second.output(0), fed_by_second.input(0))
        .unwrap();
    graph
        .connect(first.output(0), fed_by_first.input(0))
        .unwrap();

    assert_eq!(
        graph.order(),
        [first, second, fed_by_second, fed_by_first],
        "both sources are ready at the start, then both scales"
    );
}

#[test]
fn ports_that_dont_exist_are_refused() {
    let mut graph = Graph::new();
    let source = graph.add_node(Box::new(Source(vec![1.0])));
    let second = graph.add_node(Box::new(Scale(1.0)));
    let missing = NodeId(9);

    let cases = [
        (
            missing.output(0),
            second.input(0),
            ConnectError::NoSuchOutput {
                output: missing.output(0),
            },
        ),
        (
            source.output(1),
            second.input(0),
            ConnectError::NoSuchOutput {
                output: source.output(1),
            },
        ),
        (
            source.output(0),
            missing.input(0),
            ConnectError::NoSuchInput {
                input: missing.input(0),
            },
        ),
        (
            source.output(0),
            second.input(1),
            ConnectError::NoSuchInput {
                input: second.input(1),
            },
        ),
    ];
    for (from, to, error) in cases {
        assert_eq!(graph.connect(from, to), Err(error.clone()), "{error}");
    }
}

#[test]
fn taken_and_mismatched_inputs_are_refused() {
    let mut graph = Graph::new();
    let source = graph.add_node(Box::new(Source(vec![1.0])));
    let first = graph.add_node(Box::new(Scale(1.0)));
    let second = graph.add_node(Box::new(Scale(1.0)));
    let times_only = graph.add_node(Box::new(TimesOnly));
    graph.connect(source.output(0), first.input(0)).unwrap();

    let cases = [
        (
            source.output(0),
            first.input(0),
            ConnectError::InputTaken {
                input: first.input(0),
            },
        ),
        (
            times_only.output(0),
            second.input(0),
            ConnectError::Mismatch {
                from: times_only.output(0),
                to: second.input(0),
                mismatch: SchemaMismatch::MissingColumn {
                    column: "close".to_owned(),
                },
            },
        ),
    ];
    for (from, to, error) in cases {
        assert_eq!(graph.connect(from, to), Err(error.clone()), "{error}");
    }
    assert_eq!(
        graph.run(),
        Err(RunError::InputNotConnected {
            input: second.input(0)
        }),
        "refused connections leave the input unconnected"
    );
}

#[test]
fn cycles_are_refused() {
    let mut graph = Graph::new();
    let a = graph.add_node(Box::new(Scale(1.0)));
    let b = graph.add_node(Box::new(Scale(1.0)));
    let c = graph.add_node(Box::new(Scale(1.0)));
    graph.connect(a.output(0), b.input(0)).unwrap();
    graph.connect(b.output(0), c.input(0)).unwrap();

    let cases = [
        (a, "a node into itself"),
        (c, "the end of a chain into its start"),
    ];
    for (from, case) in cases {
        assert_eq!(
            graph.connect(from.output(0), a.input(0)),
            Err(ConnectError::Cycle {
                from: from.output(0),
                to: a.input(0),
            }),
            "{case}"
        );
    }
}

#[test]
fn connect_reports_the_first_failed_check() {
    let mut graph = Graph::new();
    let source = graph.add_node(Box::new(Source(vec![1.0])));
    let scale = graph.add_node(Box::new(Scale(1.0)));
    let times_only = graph.add_node(Box::new(TimesOnly));
    graph.connect(source.output(0), scale.input(0)).unwrap();

    assert!(
        matches!(
            graph.connect(times_only.output(0), scale.input(0)),
            Err(ConnectError::InputTaken { .. })
        ),
        "a taken input before a mismatch"
    );

    assert!(
        matches!(
            graph.connect(times_only.output(0), times_only.input(0)),
            Err(ConnectError::Mismatch { .. })
        ),
        "a mismatch before a cycle"
    );
}

#[test]
fn an_unconnected_input_stops_the_run_before_anything_runs() {
    let mut graph = Graph::new();
    let source = graph.add_node(Box::new(Source(vec![1.0])));
    let scale = graph.add_node(Box::new(Scale(1.0)));

    assert_eq!(
        graph.run(),
        Err(RunError::InputNotConnected {
            input: scale.input(0)
        }),
        "scale has no input"
    );
    assert_eq!(
        graph.output(source.output(0)),
        None,
        "the source didn't run"
    );
}

#[test]
fn bad_node_results_stop_the_run() {
    let failure = NodeError {
        message: "period must be positive".to_owned(),
    };
    let times_only = Dataset::new(
        vec![Column::new(
            "t",
            ColumnValues::Timestamp(vec![Timestamp(1)]),
        )],
        Some("t"),
    )
    .unwrap();
    // Node 1 is the `Returns` node added below.
    let cases = [
        (
            Err(failure.clone()),
            RunError::Node {
                node: NodeId(1),
                error: failure,
            },
        ),
        (
            Ok(Vec::new()),
            RunError::WrongOutputCount {
                node: NodeId(1),
                expected: 1,
                found: 0,
            },
        ),
        (
            Ok(vec![times_only]),
            RunError::OutputMismatch {
                output: NodeId(1).output(0),
                mismatch: SchemaMismatch::MissingColumn {
                    column: "close".to_owned(),
                },
            },
        ),
    ];
    for (result, error) in cases {
        let mut graph = Graph::new();
        let source = graph.add_node(Box::new(Source(vec![1.0])));
        let returns = graph.add_node(Box::new(Returns(result)));
        let after = graph.add_node(Box::new(Scale(1.0)));
        graph.connect(source.output(0), returns.input(0)).unwrap();
        graph.connect(returns.output(0), after.input(0)).unwrap();

        assert_eq!(graph.run(), Err(error.clone()), "{error}");
        assert_eq!(
            close_values(graph.output(source.output(0))),
            [1.0],
            "{error}: the source ran"
        );
        assert_eq!(graph.output(returns.output(0)), None, "{error}: not cached");
        assert_eq!(graph.output(after.output(0)), None, "{error}: didn't run");
    }
}

#[test]
fn connect_error_messages() {
    let node = NodeId(2);
    let cases = [
        (
            ConnectError::NoSuchOutput {
                output: node.output(1),
            },
            "there is no output 1 of node 2",
        ),
        (
            ConnectError::NoSuchInput {
                input: node.input(0),
            },
            "there is no input 0 of node 2",
        ),
        (
            ConnectError::InputTaken {
                input: node.input(0),
            },
            "input 0 of node 2 is already connected",
        ),
        (
            ConnectError::Mismatch {
                from: NodeId(0).output(0),
                to: node.input(0),
                mismatch: SchemaMismatch::MissingColumn {
                    column: "close".to_owned(),
                },
            },
            "can't feed output 0 of node 0 into input 0 of node 2: \
             the output has no column named `close`",
        ),
        (
            ConnectError::Cycle {
                from: node.output(0),
                to: NodeId(0).input(0),
            },
            "feeding output 0 of node 2 into input 0 of node 0 would make a cycle",
        ),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message, "message for {error:?}");
    }
}

#[test]
fn run_error_messages() {
    let node = NodeId(2);
    let cases = [
        (
            RunError::InputNotConnected {
                input: node.input(1),
            },
            "input 1 of node 2 is not connected",
        ),
        (
            RunError::Node {
                node,
                error: NodeError {
                    message: "period must be positive".to_owned(),
                },
            },
            "node 2 failed: period must be positive",
        ),
        (
            RunError::WrongOutputCount {
                node,
                expected: 1,
                found: 2,
            },
            "node 2 returned 2 datasets for 1 output ports",
        ),
        (
            RunError::OutputMismatch {
                output: node.output(0),
                mismatch: SchemaMismatch::MissingColumn {
                    column: "close".to_owned(),
                },
            },
            "output 0 of node 2 doesn't match its declared schema: it has no column named \
             `close`",
        ),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message, "message for {error:?}");
    }
}

#[test]
fn a_failed_run_clears_the_outputs_it_didnt_recompute() {
    let mut graph = Graph::new();
    let source = graph.add_node(Box::new(Source(vec![1.0])));
    let flaky = graph.add_node(Box::new(FailsAfterFirstRun::default()));
    let after = graph.add_node(Box::new(Scale(2.0)));
    graph.connect(source.output(0), flaky.input(0)).unwrap();
    graph.connect(flaky.output(0), after.input(0)).unwrap();
    graph.run().unwrap();
    assert_eq!(
        close_values(graph.output(after.output(0))),
        [2.0],
        "first run"
    );

    assert!(
        matches!(graph.run(), Err(RunError::Node { node, .. }) if node == flaky),
        "second run fails"
    );
    assert_eq!(
        close_values(graph.output(source.output(0))),
        [1.0],
        "source reran"
    );
    assert_eq!(graph.output(flaky.output(0)), None, "failed node cleared");
    assert_eq!(graph.output(after.output(0)), None, "downstream cleared");
}

#[test]
fn disconnect_frees_the_input() {
    let mut graph = Graph::new();
    let first = graph.add_node(Box::new(Source(vec![1.0])));
    let second = graph.add_node(Box::new(Source(vec![5.0])));
    let scale = graph.add_node(Box::new(Scale(1.0)));
    graph.connect(first.output(0), scale.input(0)).unwrap();

    assert_eq!(
        graph.disconnect(scale.input(0)),
        Some(first.output(0)),
        "returns what fed it"
    );
    assert_eq!(graph.disconnect(scale.input(0)), None, "already free");
    assert_eq!(graph.disconnect(scale.input(1)), None, "no such port");
    assert_eq!(graph.disconnect(NodeId(9).input(0)), None, "no such node");
    graph.connect(second.output(0), scale.input(0)).unwrap();
    graph.run().unwrap();
    assert_eq!(
        close_values(graph.output(scale.output(0))),
        [5.0],
        "fed by second"
    );
}
