//! What the host checks of an order by hand, when the app asks for it and again before it goes out
//! (ADR 0105).

use std::iter;

use achart_core::{Dataset, Graph, NodeId};
use achart_host::NewOrder;

use super::ports::{flag, number, open_row};
use super::{
    BrokerPorts, HandOrder, HandOrderError, HandOrderRequest, HandOrderState, HandOrders, OrderName,
};

/// What the user asks of `broker`.
#[derive(Clone, Copy, Debug)]
pub(super) struct Asked<'a> {
    pub(super) broker: NodeId,
    /// Its own request. Only those before it count.
    pub(super) request: HandOrderRequest,
    pub(super) order: HandOrder,
    /// What [`HandOrders::moved_to`] gave when the user asked.
    pub(super) moved_to: &'a [OrderName],
}

impl HandOrders {
    /// Checks everything the host can say about what the user asks without knowing the market, and
    /// returns the orders a cancel goes to: its own, and those that may have taken its place.
    ///
    /// A new order is a stop only if it says so with `closes`, since only then does it protect the
    /// position for sure. An old one counts as a stop as soon as it might protect it.
    pub(super) fn check(
        &self,
        graph: &Graph,
        ports: &BrokerPorts,
        asked: Asked<'_>,
    ) -> Result<Vec<OrderName>, HandOrderError> {
        let open = ports.open(graph)?;
        let position = Position {
            held: ports.held(graph),
            on_their_way: self.on_their_way(asked.broker, asked.request),
        };
        match asked.order {
            HandOrder::Place(new) => check_new(new).map(|()| Vec::new()),
            HandOrder::Replace { order, with } => {
                check_new(with)?;
                if order.strategy {
                    return Err(HandOrderError::StrategyOrder);
                }
                let row = open_row(open, order)?.ok_or(HandOrderError::UnknownOrder)?;
                let stays_a_stop = with.closes && with.stop.is_some();
                if position.is_protected_by(Resting::in_row(open, row)) && !stays_a_stop {
                    return Err(HandOrderError::ReplacesStop);
                }
                Ok(Vec::new())
            }
            HandOrder::Cancel(order) => {
                let waiting = self.waiting_replacements(asked.broker, order);
                let earlier = waiting.filter(|(id, _)| *id < asked.request);
                let mut replacements = earlier.map(|(_, with)| Resting::from(with));
                if replacements.any(|with| position.is_protected_by(with)) {
                    return Err(HandOrderError::CancelsStop);
                }
                self.cancelled_with(asked, open, &position, order)
            }
        }
    }

    /// The orders a cancel of `order` goes to, without any that has ended for sure.
    fn cancelled_with(
        &self,
        asked: Asked<'_>,
        open: &Dataset,
        position: &Position,
        order: OrderName,
    ) -> Result<Vec<OrderName>, HandOrderError> {
        let mut names = Vec::new();
        for name in iter::once(order).chain(asked.moved_to.iter().copied()) {
            if let Some(row) = open_row(open, name)? {
                if position.is_protected_by(Resting::in_row(open, row)) {
                    return Err(HandOrderError::CancelsStop);
                }
                names.push(name);
                continue;
            }
            let Some((new, is_unknown)) = self.unanswered(asked.broker, name) else {
                continue;
            };
            let is_stop = position.is_protected_by(new.into());
            // Of an unknown order that isn't listed nobody can say that it was cancelled, and a
            // stop that may rest after all has to stay.
            let stays = is_unknown && (is_stop || name == order);
            if is_stop && !is_unknown {
                return Err(HandOrderError::CancelsStop);
            }
            if !stays {
                names.push(name);
            }
        }
        if names.is_empty() {
            return Err(HandOrderError::UnknownOrder);
        }
        Ok(names)
    }

    /// The names of what went out to `broker` to take the place of `order`, while the broker hasn't
    /// answered. Whether `order` or one of these rests is open.
    pub(super) fn moved_to(&self, broker: NodeId, order: OrderName) -> Vec<OrderName> {
        let to = self.requests.values().filter(|request| {
            request.broker == Some(broker)
                && matches!(request.order, HandOrder::Replace { order: old, .. } if old == order)
        });
        to.filter_map(|request| match request.state {
            HandOrderState::Sent(name) | HandOrderState::Unknown(name) => Some(name),
            HandOrderState::Waiting
            | HandOrderState::Answered(_)
            | HandOrderState::NotSent(_)
            | HandOrderState::Withdrawn
            | HandOrderState::AlreadyEnded(_) => None,
        })
        .collect()
    }

    /// The requests that wait to replace `order` at `broker`, each with the new order.
    pub(super) fn waiting_replacements(
        &self,
        broker: NodeId,
        order: OrderName,
    ) -> impl Iterator<Item = (HandOrderRequest, NewOrder)> + '_ {
        self.requests
            .iter()
            .filter(move |(_, request)| request.waits_for(broker))
            .filter_map(move |(&id, request)| match request.order {
                HandOrder::Replace { order: old, with } if old == order => Some((id, with)),
                HandOrder::Place(_) | HandOrder::Replace { .. } | HandOrder::Cancel(_) => None,
            })
    }

    /// The new order that went out to `broker` as `name` and has no answer yet, and whether nobody
    /// knows what became of it.
    fn unanswered(&self, broker: NodeId, name: OrderName) -> Option<(NewOrder, bool)> {
        self.requests.values().find_map(|request| {
            let new = request.order.new_order()?;
            let is_unknown = match request.state {
                HandOrderState::Sent(own) if own == name => false,
                HandOrderState::Unknown(own) if own == name => true,
                HandOrderState::Sent(_)
                | HandOrderState::Unknown(_)
                | HandOrderState::Waiting
                | HandOrderState::Answered(_)
                | HandOrderState::NotSent(_)
                | HandOrderState::Withdrawn
                | HandOrderState::AlreadyEnded(_) => return None,
            };
            (request.broker == Some(broker)).then_some((new, is_unknown))
        })
    }

    /// Whether the order that went out to `broker` as `name` has no answer.
    pub(super) fn is_unanswered(&self, broker: NodeId, name: OrderName) -> bool {
        self.unanswered(broker, name).is_some()
    }

    /// The sizes of the orders for `broker` that were asked for before `request` and may still fill
    /// before it gets there: those that wait, and those that went out and have no answer.
    ///
    /// One whose answer was lost doesn't count. The broker has run since, so its position has
    /// whatever it took, and otherwise one lost answer would hold up every later cancel.
    fn on_their_way(&self, broker: NodeId, request: HandOrderRequest) -> Vec<f64> {
        let earlier = self.requests.range(..request).map(|(_, earlier)| earlier);
        earlier
            .filter(|earlier| {
                earlier.broker == Some(broker)
                    && matches!(
                        earlier.state,
                        HandOrderState::Waiting | HandOrderState::Sent(_)
                    )
            })
            .filter_map(|earlier| Some(earlier.order.new_order()?.quantity))
            .collect()
    }
}

impl HandOrder {
    /// The order it places, if it places one.
    fn new_order(&self) -> Option<NewOrder> {
        match *self {
            Self::Place(new) | Self::Replace { with: new, .. } => Some(new),
            Self::Cancel(_) => None,
        }
    }
}

/// What the account holds, as far as the host knows.
pub(super) struct Position {
    /// What the broker says. `None` if it doesn't.
    pub(super) held: Option<f64>,
    /// The sizes of the orders that may change it before the next one gets there.
    pub(super) on_their_way: Vec<f64>,
}

/// What of a resting order says whether it protects a position.
#[derive(Clone, Copy, Debug)]
pub(super) struct Resting {
    /// What is left of it, or `None` if that can't be read.
    pub(super) size: Option<f64>,
    pub(super) has_stop: bool,
    /// `None` if that can't be read.
    pub(super) closes: Option<bool>,
}

impl Resting {
    /// The order in `row` of a broker's `open_orders`.
    fn in_row(open: &Dataset, row: usize) -> Self {
        let stop = open.column("stop");
        Self {
            size: number(open, "remaining", row),
            has_stop: stop.is_none_or(|stop| stop.is_valid(row)),
            closes: flag(open, "closes", row),
        }
    }
}

impl From<NewOrder> for Resting {
    fn from(new: NewOrder) -> Self {
        Self {
            size: Some(new.quantity),
            has_stop: new.stop.is_some(),
            closes: Some(new.closes),
        }
    }
}

impl Position {
    /// Whether `order` protects the position, or may do so: it has a stop price, and it is marked
    /// as closing or trades against what is held or on its way. So does an order the host can't
    /// read, and every one with a stop price if the broker doesn't say what it holds.
    pub(super) fn is_protected_by(&self, order: Resting) -> bool {
        if !order.has_stop {
            return false;
        }
        let (Some(false), Some(size), Some(held)) = (order.closes, order.size, self.held) else {
            return true;
        };
        let is_against = |other: f64| {
            // Not by their product, which can round to 0.
            let same_side = (size >= 0.0 && other >= 0.0) || (size <= 0.0 && other <= 0.0);
            !same_side || !other.is_finite()
        };
        is_against(held) || self.on_their_way.iter().copied().any(is_against)
    }
}

/// Checks the numbers of `order`: each is finite, it has a size, and its stop-loss and target are
/// on the right side of its own prices and of each other.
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
    // What a buy bought is sold at a gain above its price. The target beside a stop is that of the
    // position the stop closes: a stop that sells has it above.
    let gains_above = (quantity > 0.0) != closes;
    let gains_from = |from: f64, to: f64| if gains_above { from < to } else { from > to };
    let own = [limit, stop];
    let loses = |loss: f64| own.iter().flatten().all(|&own| gains_from(loss, own));
    let gains = |gain: f64| own.iter().flatten().all(|&own| gains_from(own, gain));
    let are_apart = |loss: f64| take_profit.is_none_or(|gain| gains_from(loss, gain));
    if stop_loss.is_none_or(|loss| loses(loss) && are_apart(loss)) && take_profit.is_none_or(gains)
    {
        Ok(())
    } else {
        Err(HandOrderError::WrongSide)
    }
}
