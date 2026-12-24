//! A broker's ports for orders placed by hand, and what the host can check of an order with them.

use achart_abi::tags::{LIVE_ORDERS_BY_HAND, ORDERS_BY_HAND};
use achart_core::{
    ColumnValues, Dataset, Edge, Graph, InputPort, NodeId, OutputPort, Schema, Timestamp,
};
use achart_host::{HAND_ORDERS_KIND, NewOrder};

use super::{HandOrder, HandOrderError, OrderName};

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

/// The host's node that feeds `input` and nothing else.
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
    // The node has no inputs, so these are the wires out of it.
    if graph.connections(node) != [into] {
        return Err(HandOrderError::FeedsOthers);
    }
    Ok(node)
}

/// The host's node that feeds `broker` its orders by hand, and nothing else.
pub(super) fn host_node(graph: &Graph, broker: NodeId) -> Result<NodeId, HandOrderError> {
    feeding_node(graph, hand_input(graph, broker)?)
}

/// A broker's outputs that concern orders placed by hand (ADR 0105), from
/// [`Host::broker_ports`](crate::Host::broker_ports).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BrokerPorts {
    /// Its answers to the strategy's orders, also to a cancel by hand of one of them.
    pub fills: OutputPort,
    /// Its answers to the orders by hand: a row for each piece of news, with the order's time in
    /// `order` and its id. `quantity` is what filled and `remaining` what is left, so a row with 0 in
    /// both says that the order ended without filling more, as one that was refused.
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
        let mut answers = with(&["order", "id", "remaining"]);
        let mut open_orders = with(&["strategy", "id", "remaining", "stop"]);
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

    /// Checks everything the host can say about `order` without knowing the market. The position the
    /// broker gives counts only if `is_position_known`.
    ///
    /// A new order is a stop only if it says so with `closes`, since only then does it protect the
    /// position for sure. An old one counts as a stop as soon as it might protect it.
    pub(super) fn check(
        &self,
        graph: &Graph,
        order: HandOrder,
        is_position_known: bool,
    ) -> Result<(), HandOrderError> {
        match order {
            HandOrder::Place(new) => check_new(new),
            HandOrder::Replace { order, with } => {
                check_new(with)?;
                if order.strategy {
                    return Err(HandOrderError::StrategyOrder);
                }
                let stays_a_stop = with.closes && with.stop.is_some();
                if self.is_stop(graph, order, is_position_known)? && !stays_a_stop {
                    return Err(HandOrderError::ReplacesStop);
                }
                Ok(())
            }
            HandOrder::Cancel(order) if self.is_stop(graph, order, is_position_known)? => {
                Err(HandOrderError::CancelsStop)
            }
            HandOrder::Cancel(_) => Ok(()),
        }
    }

    /// Whether the resting order `name` protects the position, or may do so: it has a stop price and
    /// would make the position smaller, whether or not the broker marks it as closing. If the position
    /// isn't known, every order with a stop price counts, and so does what the host can't read.
    fn is_stop(
        &self,
        graph: &Graph,
        name: OrderName,
        is_position_known: bool,
    ) -> Result<bool, HandOrderError> {
        let open = graph
            .output(self.open_orders)
            .ok_or(HandOrderError::NotReady)?;
        let row = open_row(open, name)?.ok_or(HandOrderError::UnknownOrder)?;
        let Some(stop) = open.column("stop") else {
            return Ok(true);
        };
        if !stop.is_valid(row) {
            return Ok(false);
        }
        if flag(open, "closes", row) != Some(false) {
            return Ok(true);
        }
        let position = self
            .positions
            .filter(|_| is_position_known)
            .and_then(|port| graph.output(port))
            .and_then(|rows| number(rows, "position", rows.row_count().checked_sub(1)?));
        Ok(match (position, number(open, "remaining", row)) {
            (Some(position), Some(size)) if position.is_finite() && size.is_finite() => {
                position * size < 0.0
            }
            _ => true,
        })
    }

    /// Whether the broker has said something about `order`, which went out under `name`. A cancel is
    /// answered once its order no longer rests.
    pub(super) fn has_answered(&self, graph: &Graph, order: HandOrder, name: OrderName) -> bool {
        let rests = graph
            .output(self.open_orders)
            .and_then(|open| Some(open_row(open, name).ok()?.is_some()));
        if matches!(order, HandOrder::Cancel(_)) {
            return rests == Some(false);
        }
        let mentioned = graph
            .output(self.hand_fills)
            .and_then(|rows| rows_named(rows, "order", (name.time, name.id)))
            .is_some_and(|mut rows| rows.next().is_some());
        rests == Some(true) || mentioned
    }
}

/// Checks the numbers of `order`: each is finite, it has a size, and its stop and target are on the
/// right side of its own prices.
pub(super) fn check_new(order: NewOrder) -> Result<(), HandOrderError> {
    let NewOrder {
        quantity,
        limit,
        stop,
        closes,
        stop_loss,
        take_profit,
        ..
    } = order;
    let prices = [limit, stop, stop_loss, take_profit];
    if !quantity.is_finite() || !prices.iter().flatten().all(|price| price.is_finite()) {
        return Err(HandOrderError::NotANumber);
    }
    if quantity == 0.0 {
        return Err(HandOrderError::NoSize);
    }
    if closes && stop_loss.is_some() {
        return Err(HandOrderError::StopLossOnClosing);
    }
    if closes && take_profit.is_some() && stop.is_none() {
        return Err(HandOrderError::TargetOnClosing);
    }
    let own = [limit, stop];
    let above = |price: f64| own.iter().flatten().all(|&own| price > own);
    let below = |price: f64| own.iter().flatten().all(|&own| price < own);
    // What a buy bought is sold at a gain above its price. The target beside a stop is that of the
    // position the stop closes: a stop that sells has it above.
    let gains_above = (quantity > 0.0) != closes;
    let is_right = |price: Option<f64>, wants_above: bool| {
        price.is_none_or(|price| {
            if wants_above {
                above(price)
            } else {
                below(price)
            }
        })
    };
    if is_right(take_profit, gains_above) && is_right(stop_loss, !gains_above) {
        Ok(())
    } else {
        Err(HandOrderError::WrongSide)
    }
}

/// The row of `open` with the resting order `name`, or `None` if none has it.
///
/// # Errors
///
/// [`HandOrderError::NotReady`] if the rows can't be read, so that nobody takes the order for ended.
pub(super) fn open_row(open: &Dataset, name: OrderName) -> Result<Option<usize>, HandOrderError> {
    let rows = rows_named(open, "time", (name.time, name.id)).ok_or(HandOrderError::NotReady)?;
    for row in rows {
        match flag(open, "strategy", row) {
            Some(strategy) if strategy == name.strategy => return Ok(Some(row)),
            Some(_) => {}
            None => return Err(HandOrderError::NotReady),
        }
    }
    Ok(None)
}

/// The rows of `rows` about the order of `time` and `id`, whose time is in the column `time_column`.
/// `None` if the columns can't be read.
fn rows_named<'a>(
    rows: &'a Dataset,
    time_column: &str,
    (time, id): (Timestamp, i64),
) -> Option<impl Iterator<Item = usize> + 'a> {
    let placed = times(rows, time_column)?;
    let ColumnValues::I64(ids) = &rows.column("id")?.values else {
        return None;
    };
    let same = placed.iter().zip(ids).enumerate();
    Some(same.filter_map(move |(row, (&at, &own))| (at == time && own == id).then_some(row)))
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
