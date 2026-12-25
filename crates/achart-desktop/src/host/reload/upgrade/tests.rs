use std::collections::BTreeSet;

use achart_core::{
    Change, ColumnSpec, ColumnType, Connection, Context, Graph, Input, MigrationError, Node,
    NodeDescription, NodeError, NodeFactory, NodeId, NodeMigration, SavedNode, Schema, Unconnected,
};

use super::Prepared;
use crate::host::tests::test_broker::add_viewer;

fn time() -> Schema {
    Schema {
        key: Some(ColumnType::Timestamp),
        columns: vec![ColumnSpec::new("time", ColumnType::Timestamp)],
        ..Schema::default()
    }
}

fn prices() -> Schema {
    let mut schema = time();
    schema
        .columns
        .push(ColumnSpec::new("price", ColumnType::F64));
    schema
}

#[derive(Debug)]
enum Fixture {
    Source(Vec<Schema>),
    Relay,
    ShiftedRelay,
    Sink(Schema),
}

impl Fixture {
    fn add(self, graph: &mut Graph) -> NodeId {
        let kind = match self {
            Self::Source(_) => "source",
            Self::Relay | Self::ShiftedRelay => "relay",
            Self::Sink(_) => "sink",
        };
        graph.add_node(
            Box::new(self),
            NodeDescription {
                kind: kind.into(),
                settings: Vec::new(),
                settings_version: 1,
            },
        )
    }
}

impl Node for Fixture {
    fn inputs(&self) -> Vec<Schema> {
        match self {
            Self::Source(_) => Vec::new(),
            Self::Relay | Self::ShiftedRelay => vec![time()],
            Self::Sink(required) => vec![required.clone()],
        }
    }

    fn outputs(&self) -> Vec<Schema> {
        match self {
            Self::Source(outputs) => outputs.clone(),
            Self::Relay => vec![time()],
            Self::ShiftedRelay => vec![Schema::default(), time()],
            Self::Sink(_) => Vec::new(),
        }
    }

    fn outputs_for(&self, inputs: &[Schema]) -> Vec<Schema> {
        match self {
            Self::Relay => inputs.to_vec(),
            Self::ShiftedRelay => {
                let mut outputs = vec![Schema::default()];
                outputs.extend_from_slice(inputs);
                outputs
            }
            Self::Source(_) | Self::Sink(_) => self.outputs(),
        }
    }

    fn update(
        &mut self,
        _: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![Vec::new(); self.outputs().len()])
    }
}

struct Upgrade(Vec<Schema>);

impl NodeFactory for Upgrade {
    fn build(&mut self, _: NodeId, _: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
        Ok(Box::new(Fixture::Source(self.0.clone())))
    }

    fn settings_version(&self, kind: &str) -> Option<u32> {
        (kind == "source").then_some(2)
    }
}

fn replace(graph: &Graph, id: NodeId) -> NodeMigration {
    let mut description = graph.description(id).unwrap().clone();
    description.settings_version = 2;
    NodeMigration {
        replace: vec![SavedNode { id, description }],
        ..NodeMigration::default()
    }
}

fn refused(graph: &mut Graph, source: NodeId, target: NodeId) -> Unconnected {
    let connection = Connection::forward(source.output(0), target.input(0));
    Unconnected {
        connection,
        error: graph.connect(connection.from, connection.to).unwrap_err(),
    }
}

#[test]
fn the_plan_moves_only_changed_outputs_and_tracks_saved_wires_by_their_old_port() {
    let mut graph = Graph::new();
    let source = Fixture::Source(vec![time(), Schema::default()]).add(&mut graph);
    let moved = Fixture::Sink(time()).add(&mut graph);
    let unchanged = Fixture::Sink(Schema::default()).add(&mut graph);
    let pending = Fixture::Sink(prices()).add(&mut graph);
    graph.connect(source.output(0), moved.input(0)).unwrap();
    graph.connect(source.output(1), unchanged.input(0)).unwrap();
    let saved = refused(&mut graph, source, pending);
    let original = saved.connection;

    let mut plan = replace(&graph, source);
    let mut factory = Upgrade(vec![Schema::default(), Schema::default(), prices()]);
    let ready = Prepared::build_nodes(&plan, &mut factory).unwrap();
    let restored = ready.plan_wires(&graph, &mut plan, &[saved]).unwrap();

    assert_eq!(restored, BTreeSet::from([original]));
    assert_eq!(
        plan.disconnect,
        [Connection::forward(source.output(0), moved.input(0))]
    );
    assert_eq!(
        plan.connect,
        [
            Connection::forward(source.output(2), moved.input(0)),
            Connection::forward(source.output(2), pending.input(0)),
        ]
    );
}

#[test]
fn a_view_wire_stays_out_of_the_plan_and_goes_if_its_output_moves() {
    let mut graph = Graph::new();
    let source = Fixture::Source(vec![time(), Schema::default()]).add(&mut graph);
    let ports = [source.output(0), source.output(1)];
    let panel = add_viewer(&mut graph, &ports);
    let users = Fixture::Sink(Schema::default()).add(&mut graph);
    graph.connect(ports[1], users.input(0)).unwrap();
    for (at, from) in ports.into_iter().enumerate() {
        graph.connect_view(from, panel.input(at)).unwrap();
    }

    let mut plan = replace(&graph, source);
    let mut factory = Upgrade(vec![Schema::default(), Schema::default(), time()]);
    let mut ready = Prepared::build_nodes(&plan, &mut factory).unwrap();
    ready.plan_wires(&graph, &mut plan, &[]).unwrap();
    assert_eq!((&plan.disconnect, &plan.connect), (&vec![], &vec![]));
    assert_eq!(ready.views_to_empty(&graph, &plan), [panel.input(0)]);
    graph.migrate_nodes(&plan, &mut ready, |_, _| None).unwrap();
    let stays = Connection::view(ports[1], panel.input(1));
    assert!(graph.connections(panel).contains(&stays));
}

#[test]
fn a_moved_relay_output_gains_the_required_price_column_after_rewiring() {
    struct MoveRelay;

    impl NodeFactory for MoveRelay {
        fn build(&mut self, _: NodeId, _: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
            Ok(Box::new(Fixture::ShiftedRelay))
        }

        fn settings_version(&self, kind: &str) -> Option<u32> {
            (kind == "relay").then_some(2)
        }
    }

    let mut graph = Graph::new();
    let source = Fixture::Source(vec![prices()]).add(&mut graph);
    let relay = Fixture::Relay.add(&mut graph);
    let sink = Fixture::Sink(prices()).add(&mut graph);
    graph.connect(source.output(0), relay.input(0)).unwrap();
    graph.connect(relay.output(0), sink.input(0)).unwrap();

    let mut plan = replace(&graph, relay);
    let mut factory = MoveRelay;
    let mut ready = Prepared::build_nodes(&plan, &mut factory).unwrap();
    ready.plan_wires(&graph, &mut plan, &[]).unwrap();
    let moved = Connection::forward(relay.output(1), sink.input(0));
    assert_eq!(
        plan.disconnect,
        [Connection::forward(relay.output(0), sink.input(0))]
    );
    assert_eq!(plan.connect, [moved]);

    graph.migrate_nodes(&plan, &mut ready, |_, _| None).unwrap();
    assert_eq!(graph.connections(sink), [moved]);
}

#[test]
fn a_required_output_with_no_matching_kind_stops_planning() {
    let mut graph = Graph::new();
    let source = Fixture::Source(vec![time()]).add(&mut graph);
    let sink = Fixture::Sink(time()).add(&mut graph);
    let wire = Connection::forward(source.output(0), sink.input(0));
    graph.connect(wire.from, wire.to).unwrap();

    let mut plan = replace(&graph, source);
    let mut factory = Upgrade(vec![Schema::default()]);
    let ready = Prepared::build_nodes(&plan, &mut factory).unwrap();
    assert_eq!(
        ready.plan_wires(&graph, &mut plan, &[]),
        Err(MigrationError::Wire(wire))
    );
}

#[test]
fn pending_wires_need_both_endpoints_and_a_free_input() {
    let mut graph = Graph::new();
    let source = Fixture::Source(vec![time()]).add(&mut graph);
    let other = Fixture::Source(vec![prices()]).add(&mut graph);
    let occupied = Fixture::Sink(prices()).add(&mut graph);
    let free = Fixture::Sink(prices()).add(&mut graph);
    let shows = add_viewer(&mut graph, &[other.output(0)]);
    let missing = NodeId::from_index(99);
    let retries = [free, shows].map(|to| refused(&mut graph, source, to));
    let expected = retries.each_ref().map(|retry| retry.connection);
    let [retry, retry_shown] = retries;
    let pending = [
        refused(&mut graph, source, occupied),
        refused(&mut graph, source, missing),
        refused(&mut graph, missing, source),
        retry,
        retry_shown,
    ];
    // A view wire gives way, so the input counts as free.
    graph.connect_view(other.output(0), shows.input(0)).unwrap();
    graph.connect(other.output(0), occupied.input(0)).unwrap();

    let plan = replace(&graph, source);
    let mut factory = Upgrade(vec![prices()]);
    let ready = Prepared::build_nodes(&plan, &mut factory).unwrap();
    assert_eq!(
        ready.pending_wires(&graph, &pending),
        BTreeSet::from(expected)
    );
}

#[test]
fn derived_columns_reach_mismatches_down_forward_edges_only() {
    let mut graph = Graph::new();
    let source = Fixture::Source(vec![time()]).add(&mut graph);
    let relay = Fixture::Relay.add(&mut graph);
    let forward = Fixture::Relay.add(&mut graph);
    let feedback = Fixture::Relay.add(&mut graph);
    let first = Fixture::Sink(prices()).add(&mut graph);
    let second = Fixture::Sink(prices()).add(&mut graph);
    graph.connect(source.output(0), relay.input(0)).unwrap();
    graph.connect(relay.output(0), forward.input(0)).unwrap();
    graph
        .connect_feedback(relay.output(0), feedback.input(0))
        .unwrap();
    let pending = [
        refused(&mut graph, forward, first),
        refused(&mut graph, feedback, second),
    ];
    let expected = pending[0].connection;

    let mut plan = replace(&graph, source);
    let mut factory = Upgrade(vec![prices()]);
    let mut ready = Prepared::build_nodes(&plan, &mut factory).unwrap();
    let restored = ready.plan_wires(&graph, &mut plan, &pending).unwrap();
    assert_eq!(restored, BTreeSet::from([expected]));
    assert_eq!(plan.connect, [expected]);
    assert!(plan.disconnect.is_empty());

    graph.migrate_nodes(&plan, &mut ready, |_, _| None).unwrap();
    assert_eq!(graph.connections(first), [expected]);
    assert!(graph.connections(second).is_empty());
}

#[test]
fn staged_nodes_use_the_factory_versions_for_known_and_unknown_kinds() {
    let mut graph = Graph::new();
    let source = Fixture::Source(vec![time()]).add(&mut graph);
    let plan = replace(&graph, source);
    let mut factory = Upgrade(vec![prices()]);
    let ready = Prepared::build_nodes(&plan, &mut factory).unwrap();
    assert_eq!(ready.settings_version("source"), Some(2));
    assert_eq!(ready.settings_version("unknown"), None);
}
