//! A broker's ports for orders placed by hand, and what the host can check of an order with them.

use achart_abi::tags::{LIVE_ORDERS_BY_HAND, ORDERS_BY_HAND};
use achart_core::{
    ColumnValues, Dataset, Edge, Graph, InputPort, NodeId, OutputPort, Schema, Timestamp,
};
use achart_host::{HAND_ORDERS_KIND, NewOrder};

use super::{HandOrder, HandOrderError, HandOrderState, OrderName, Request};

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

/// The ports through which the host deals with a broker, checked anew each time.
pub(super) struct Book {
    /// The host's node that feeds the broker.
    pub(super) node: NodeId,
    fills: OutputPort,
    hand_fills: OutputPort,
    pub(super) open_orders: OutputPort,
    positions: Option<OutputPort>,
}

impl Book {
    pub(super) fn of(graph: &Graph, broker: NodeId) -> Result<Self, HandOrderError> {
        let node = feeding_node(graph, hand_input(graph, broker)?)?;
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
                node,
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
            .ok_or(HandOrderError::UnknownOrder)?;
        let row = row_named(open, "time", Some(name.strategy), (name.time, name.id))
            .ok_or(HandOrderError::UnknownOrder)?;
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

    /// Notes whether the broker has said something about `request`.
    pub(super) fn note_answer(&self, graph: &Graph, request: &mut Request) {
        let (HandOrderState::Sent(name) | HandOrderState::Unanswered(name)) = request.state else {
            return;
        };
        let Some(open) = graph.output(self.open_orders) else {
            return;
        };
        let rests = row_named(open, "time", Some(name.strategy), (name.time, name.id)).is_some();
        let answered = if matches!(request.order, HandOrder::Cancel(_)) {
            !rests
        } else {
            let answers = if name.strategy {
                self.fills
            } else {
                self.hand_fills
            };
            let mentioned = graph
                .output(answers)
                .and_then(|rows| row_named(rows, "order", None, (name.time, name.id)));
            rests || mentioned.is_some()
        };
        if answered {
            request.answered = true;
            request.state = HandOrderState::Sent(name);
        }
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

/// The row of `rows` about the order of `time` and `id`, whose time is in column `time_column`, and
/// which came from the strategy's input or not if `strategy` says.
fn row_named(
    rows: &Dataset,
    time_column: &str,
    strategy: Option<bool>,
    (time, id): (Timestamp, i64),
) -> Option<usize> {
    let placed = times(rows, time_column)?;
    let ColumnValues::I64(ids) = &rows.column("id")?.values else {
        return None;
    };
    let same_input =
        |row| strategy.is_none_or(|strategy| flag(rows, "strategy", row) == Some(strategy));
    placed
        .iter()
        .zip(ids)
        .enumerate()
        // The latest rows are the likeliest.
        .rev()
        .find(|&(row, (&at, &own))| at == time && own == id && same_input(row))
        .map(|(row, _)| row)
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
