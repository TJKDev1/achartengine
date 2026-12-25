//! A broker's ports for orders placed by hand, and what it says on them.

use std::collections::{BTreeMap, BTreeSet};

use achart_abi::orders::{ANSWER_COLUMNS, OPEN_ORDERS_COLUMNS, ends_order};
use achart_abi::tags::{LIVE_ORDERS_BY_HAND, ORDERS_BY_HAND};
use achart_core::{
    ColumnValues, Dataset, Edge, Graph, InputPort, NodeId, OutputPort, OutputVersion, Schema,
    Timestamp,
};
use achart_host::HAND_ORDERS_KIND;

use super::{HandOrderError, OrderName};

/// The input of `broker` that takes orders by hand on paper.
pub(super) fn hand_input(graph: &Graph, broker: NodeId) -> Result<InputPort, HandOrderError> {
    let inputs = graph.inputs(broker).ok_or(HandOrderError::NoSuchBroker)?;
    let tagged = |tag: &str| {
        let has = |input: &Schema| input.tags.iter().any(|own| own == tag);
        inputs.iter().position(has)
    };
    if tagged(LIVE_ORDERS_BY_HAND).is_some() {
        return Err(HandOrderError::Live);
    }
    let port = tagged(ORDERS_BY_HAND).ok_or(HandOrderError::TakesNone)?;
    Ok(broker.input(port))
}

/// The host's node that feeds `input` and nothing else, apart from what a panel shows.
pub(super) fn feeding_node(graph: &Graph, input: InputPort) -> Result<NodeId, HandOrderError> {
    let into = graph
        .connections(input.node)
        .into_iter()
        .find(|wire| wire.to == input)
        .ok_or(HandOrderError::NotConnected)?;
    let node = into.from.node;
    let is_the_hosts = graph
        .description(node)
        .is_some_and(|description| description.kind == HAND_ORDERS_KIND);
    if !is_the_hosts || into.edge != Edge::Forward {
        return Err(HandOrderError::InputTaken);
    }
    // The node has no inputs, so these are the wires out of it. A panel that a view wire shows them
    // to is no broker.
    let mut wires = graph.connections(node);
    wires.retain(|wire| wire.edge.is_users());
    if wires != [into] {
        return Err(HandOrderError::FeedsOthers);
    }
    Ok(node)
}

/// A broker's outputs that concern orders placed by hand (ADR 0105), from
/// [`Host::broker_ports`](crate::Host::broker_ports).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BrokerPorts {
    /// Its answers to the strategy's orders, also to a cancel by hand of one of them.
    pub fills: OutputPort,
    /// Its answers to the orders by hand: a row for each piece of news, with the order's time in
    /// `order` and its id. `quantity` is what filled and `remaining` what is left, so a row with 0
    /// in both says that the order ended without filling more, as one that was refused.
    pub hand_fills: OutputPort,
    /// The orders that rest, each with the columns of an [`OrderName`].
    pub open_orders: OutputPort,
    /// What the account holds, if the broker says.
    pub positions: Option<OutputPort>,
}

impl BrokerPorts {
    pub(super) fn of(graph: &Graph, broker: NodeId) -> Result<Self, HandOrderError> {
        hand_input(graph, broker)?;
        let outputs = graph.outputs(broker).ok_or(HandOrderError::NoSuchBroker)?;
        let with = |columns: &'static [&'static str]| {
            let has = move |schema: &Schema, name: &str| {
                schema.columns.iter().any(|column| column.name == name)
            };
            outputs
                .iter()
                .enumerate()
                .filter(move |(_, schema)| columns.iter().all(|name| has(schema, name)))
                .map(|(port, _)| broker.output(port))
        };
        // The answers to the strategy's orders come first, then those to the orders by hand.
        let mut answers = with(&ANSWER_COLUMNS);
        let mut open_orders = with(&OPEN_ORDERS_COLUMNS);
        match (answers.next(), answers.next(), open_orders.next()) {
            (Some(fills), Some(hand_fills), Some(open_orders)) => Ok(Self {
                fills,
                hand_fills,
                open_orders,
                positions: with(&["position"]).next(),
            }),
            _ => Err(HandOrderError::TakesNone),
        }
    }

    /// The orders that rest at the broker, as it said last.
    ///
    /// # Errors
    ///
    /// [`HandOrderError::NotReady`] while it hasn't said.
    pub(super) fn open<'a>(&self, graph: &'a Graph) -> Result<&'a Dataset, HandOrderError> {
        graph
            .output(self.open_orders)
            .ok_or(HandOrderError::NotReady)
    }

    /// What the account holds, or `None` if the broker doesn't say.
    pub(super) fn held(&self, graph: &Graph) -> Option<f64> {
        self.position(graph).ok()
    }

    /// What the account holds, as the broker said last.
    ///
    /// # Errors
    ///
    /// [`HandOrderError::NotReady`] while it hasn't said, and [`HandOrderError::PositionNotTold`]
    /// if it never does or says no number.
    pub(super) fn position(&self, graph: &Graph) -> Result<f64, HandOrderError> {
        let port = self.positions.ok_or(HandOrderError::PositionNotTold)?;
        let rows = graph.output(port).ok_or(HandOrderError::NotReady)?;
        let last = rows.row_count().checked_sub(1);
        number(rows, "position", last.ok_or(HandOrderError::NotReady)?)
            .filter(|held| held.is_finite())
            .ok_or(HandOrderError::PositionNotTold)
    }

    /// Which `open_orders` and `hand_fills` these are now.
    pub(super) fn versions(&self, graph: &Graph) -> [Option<OutputVersion>; 2] {
        [self.open_orders, self.hand_fills].map(|port| graph.output_version(port))
    }

    /// Reads what the broker says about the orders in `names`, in one pass over its rows.
    pub(super) fn news(&self, graph: &Graph, names: &BTreeSet<OrderName>) -> News {
        let open = self.open(graph).and_then(|open| rows_of(open, names));
        let resting = open.ok().map(|rows| rows.into_keys().collect());
        let mut ended = BTreeSet::new();
        if let Some(rows) = graph.output(self.hand_fills) {
            for (row, (time, id)) in named(rows, "order").into_iter().flatten() {
                let strategy = false;
                let name = OrderName { strategy, time, id };
                if names.contains(&name) && ends_order(number(rows, "remaining", row)) {
                    ended.insert(name);
                }
            }
        }
        News { resting, ended }
    }
}

/// What a broker says about some orders.
pub(super) struct News {
    /// Those that rest, or `None` if the list can't be read.
    pub(super) resting: Option<BTreeSet<OrderName>>,
    /// Those by hand of which nothing is left, as it says in [`BrokerPorts::hand_fills`].
    pub(super) ended: BTreeSet<OrderName>,
}

impl News {
    /// Whether the broker has answered the order by hand `name`: it lists it, or nothing is left of
    /// it. Between a row that says how much rests and the list, the order is still on its way.
    pub(super) fn answers(&self, name: OrderName) -> bool {
        let rests = self.resting.as_ref().is_some_and(|all| all.contains(&name));
        rests || self.ended.contains(&name)
    }
}

/// The row of `open` with the resting order `name`, or `None` if none has it.
///
/// # Errors
///
/// [`HandOrderError::NotReady`] if the rows can't be read, so that nobody takes the order for
/// ended.
pub(super) fn open_row(open: &Dataset, name: OrderName) -> Result<Option<usize>, HandOrderError> {
    Ok(rows_of(open, &BTreeSet::from([name]))?.remove(&name))
}

/// The row of each order in `names` that `open` lists. Errors as [`open_row`] does.
fn rows_of(
    open: &Dataset,
    names: &BTreeSet<OrderName>,
) -> Result<BTreeMap<OrderName, usize>, HandOrderError> {
    let mut found = BTreeMap::new();
    for (row, (time, id)) in named(open, "time").ok_or(HandOrderError::NotReady)? {
        let name = |strategy| OrderName { strategy, time, id };
        if ![false, true]
            .map(name)
            .iter()
            .any(|name| names.contains(name))
        {
            continue;
        }
        let strategy = flag(open, "strategy", row).ok_or(HandOrderError::NotReady)?;
        if names.contains(&name(strategy)) {
            found.insert(name(strategy), row);
        }
    }
    Ok(found)
}

/// Each row of `rows` with the time, from the column `time_column`, and the id of the order it is
/// about. `None` if the columns can't be read.
fn named<'a>(
    rows: &'a Dataset,
    time_column: &str,
) -> Option<impl Iterator<Item = (usize, (Timestamp, i64))> + 'a> {
    let placed = times(rows, time_column)?;
    let ColumnValues::I64(ids) = &rows.column("id")?.values else {
        return None;
    };
    Some(placed.iter().copied().zip(ids.iter().copied()).enumerate())
}

pub(super) fn times<'a>(rows: &'a Dataset, name: &str) -> Option<&'a [Timestamp]> {
    let ColumnValues::Timestamp(times) = &rows.column(name)?.values else {
        return None;
    };
    Some(times)
}

/// The column `name`, if it has a value in `row`.
fn valued<'a>(rows: &'a Dataset, name: &str, row: usize) -> Option<&'a ColumnValues> {
    let column = rows.column(name).filter(|column| column.is_valid(row))?;
    Some(&column.values)
}

pub(super) fn number(rows: &Dataset, name: &str, row: usize) -> Option<f64> {
    let ColumnValues::F64(values) = valued(rows, name, row)? else {
        return None;
    };
    values.get(row).copied()
}

pub(super) fn flag(rows: &Dataset, name: &str, row: usize) -> Option<bool> {
    let ColumnValues::Bool(values) = valued(rows, name, row)? else {
        return None;
    };
    values.get(row).copied()
}
