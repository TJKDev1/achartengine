use achart_core::{ColumnValues, Dataset, Graph, Node, NodeDescription, NodeId, Schema, Timestamp};
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

use super::{
    HAND_ORDER_WAIT, HAND_ORDERS_KIND, HandOrderAct, HandOrderRow, HandOrdersNode,
    HandOrdersOutbox, NewOrder, dataset, hand_orders_schema,
};

const ORDER: NewOrder = NewOrder {
    quantity: 0.5,
    limit: Some(100.0),
    stop: None,
    until: Some(Timestamp(900)),
    closes: true,
    stop_loss: None,
    take_profit: Some(120.0),
};

fn place(time: i64, replaces: Option<i64>) -> HandOrderRow {
    HandOrderRow {
        time: Timestamp(time),
        id: 0,
        does: HandOrderAct::Place {
            order: ORDER,
            replaces: replaces.map(Timestamp),
        },
    }
}

/// A graph with the node alone, before its first step.
fn alone() -> (Graph, NodeId, HandOrdersOutbox) {
    let outbox = HandOrdersOutbox::default();
    let mut graph = Graph::new();
    let node = graph.add_node(
        Box::new(HandOrdersNode::on_paper(outbox.clone())),
        NodeDescription {
            kind: HAND_ORDERS_KIND.into(),
            settings: Vec::new(),
            settings_version: 0,
        },
    );
    (graph, node, outbox)
}

fn times(dataset: &Dataset) -> Vec<i64> {
    let Some(ColumnValues::Timestamp(times)) = dataset.key().map(|key| &key.values) else {
        panic!("a time key: {dataset:?}");
    };
    times.iter().map(|time| time.0).collect()
}

/// The value of `name` in each row, `None` where it is missing.
fn cells(dataset: &Dataset, name: &str) -> Vec<Option<f64>> {
    let column = dataset.column(name).unwrap();
    (0..dataset.row_count())
        .map(|row| {
            column.is_valid(row).then(|| match &column.values {
                ColumnValues::F64(values) => values[row],
                #[expect(clippy::cast_precision_loss, reason = "small numbers")]
                ColumnValues::Timestamp(values) => values[row].0 as f64,
                #[expect(clippy::cast_precision_loss, reason = "small numbers")]
                ColumnValues::I64(values) => values[row] as f64,
                ColumnValues::Bool(values) => f64::from(u8::from(values[row])),
                ColumnValues::Str(_) => panic!("{name}: a str"),
            })
        })
        .collect()
}

#[test]
fn a_row_has_the_columns_of_what_it_does() {
    let cancel = HandOrderRow {
        time: Timestamp(12),
        id: 7,
        does: HandOrderAct::Cancel {
            placed: Timestamp(5),
            strategy: true,
        },
    };
    let rows = dataset(&[place(10, None), place(11, Some(10)), cancel]).unwrap();
    let schema = hand_orders_schema();
    assert_eq!(rows.schema().columns, schema.columns);
    assert_eq!(times(&rows), [10, 11, 12]);
    let expected = [
        ("id", [Some(0.0), Some(0.0), Some(7.0)]),
        ("quantity", [Some(0.5), Some(0.5), None]),
        ("limit", [Some(100.0), Some(100.0), None]),
        ("stop", [None; 3]),
        ("until", [Some(900.0), Some(900.0), None]),
        ("cancels", [None, None, Some(5.0)]),
        ("closes", [Some(1.0), Some(1.0), Some(0.0)]),
        ("replaces", [None, Some(10.0), None]),
        ("stop_loss", [None; 3]),
        ("take_profit", [Some(120.0), Some(120.0), None]),
        ("strategy", [Some(0.0), Some(0.0), Some(1.0)]),
    ];
    for (name, values) in expected {
        assert_eq!(cells(&rows, name), values, "{name}");
    }
}

#[test]
fn the_node_starts_empty_and_appends_each_row_once() {
    let (mut graph, node, outbox) = alone();
    assert_eq!(outbox.started(), None);
    graph.step(Timestamp(100)).unwrap();
    assert_eq!(outbox.started(), Some(Timestamp(100)));
    let sent = |graph: &Graph| times(graph.output(node.output(0)).unwrap());
    assert_eq!(sent(&graph), [0; 0]);
    outbox.push(place(101, None));
    outbox.push(place(102, None));
    graph.wake(node);
    graph.step(Timestamp(103)).unwrap();
    assert_eq!(sent(&graph), [101, 102]);
    graph.wake(node);
    graph.step(Timestamp(104)).unwrap();
    assert_eq!(sent(&graph), [101, 102], "nothing more to send");
}

#[test]
fn a_node_that_starts_over_drops_its_rows() {
    let (mut graph, node, outbox) = alone();
    outbox.push(place(1, None));
    graph.step(Timestamp(1)).unwrap();
    graph.wake(node);
    graph.step(Timestamp(2)).unwrap();
    assert_eq!(times(graph.output(node.output(0)).unwrap()), [0; 0]);
}

#[test]
fn a_node_is_a_journaled_source_with_the_tag_for_paper() {
    let node = HandOrdersNode::on_paper(HandOrdersOutbox::default());
    assert!(node.inputs().is_empty());
    assert!(node.journaled());
    assert_eq!(node.live_window(), HAND_ORDER_WAIT);
    let [output] = &node.outputs()[..] else {
        panic!("one output");
    };
    assert_eq!(output.tags, ["orders-by-hand"]);
    assert!(output.satisfies(&hand_orders_schema()).is_ok());
    let live = Schema {
        tags: vec!["orders-by-hand-live".into()],
        ..hand_orders_schema()
    };
    assert!(output.satisfies(&live).is_err(), "it can't feed a live one");
}

#[test]
fn the_kind_is_no_plugins_id() {
    assert!(!achart_abi::manifest::valid_id(HAND_ORDERS_KIND));
}

#[test]
fn a_replay_shows_the_rows_and_sends_none() {
    let (mut graph, node, outbox) = alone();
    graph.step(Timestamp(100)).unwrap();
    outbox.push(place(101, None));
    graph.wake(node);
    graph.step(Timestamp(101)).unwrap();
    let journal = graph.take_journal();
    let replayed_outbox = HandOrdersOutbox::default();
    let mut replayed = Graph::with_seed(journal.seed);
    let mut factory = |_: &NodeDescription| {
        let node: Box<dyn Node> = Box::new(HandOrdersNode::on_paper(replayed_outbox.clone()));
        Ok(node)
    };
    for step in &journal.steps {
        replayed.replay(step, &mut factory).unwrap();
    }
    assert_eq!(
        replayed.output(node.output(0)),
        graph.output(node.output(0))
    );
    assert_eq!(replayed_outbox.started(), None, "the node was never called");
}

#[test]
fn the_schema_is_the_one_a_broker_reads() {
    assert_eq!(hand_orders_schema(), achart_trading::hand_orders_schema());
}

#[test]
fn an_order_can_rest_as_long_as_a_broker_knows() {
    assert_eq!(NewOrder::UNTIL_CANCELLED, achart_trading::UNTIL_CANCELLED);
}
