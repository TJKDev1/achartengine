//! What the host checks of an order by hand, when the app asks for it and again before it goes out
//! (ADR 0105).

use std::cmp::Ordering;
use std::collections::BTreeSet;

use achart_core::{Column, Dataset, Graph, NodeId, Timestamp};
use achart_host::NewOrder;

use super::ports::{flag, number, open_row, times};
use super::{
    BrokerPorts, HandOrder, HandOrderError, HandOrderRequest, HandOrderState, HandOrders,
    OrderName, Request,
};

/// What the user asks of `broker`.
#[derive(Clone, Copy, Debug)]
pub(super) struct Asked<'a> {
    pub(super) broker: NodeId,
    /// Its own request. Only those before it count.
    pub(super) request: HandOrderRequest,
    pub(super) order: HandOrder,
    /// For a cancel, what [`HandOrders::line_of`] gave when the user asked.
    pub(super) line: &'a [OrderName],
    pub(super) stops: Stops,
    /// Whether a panel requested it.
    pub(super) by_panel: bool,
}

/// What to do about a stop that an order would take away (ADR 0105, "Asking").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::host) enum Stops {
    /// Refuse the order, since nobody has asked the user yet.
    Keep,
    /// Take it away: the user chose Remove when the app asked.
    Remove,
}

/// What goes out for a request.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Goes {
    /// This order.
    Order(NewOrder),
    /// A cancel of `order`, which goes to each of `line`.
    Cancels {
        /// The order the user named.
        order: OrderName,
        /// That one and those that may rest in its place, without any that has ended for sure.
        line: Vec<OrderName>,
    },
}

impl HandOrders {
    /// Checks everything the host can say about what the user asks without knowing the market, and
    /// returns what goes out for it: for a cancel, the orders of its line that may rest.
    ///
    /// A new order is a stop only if it says so with `closes`, since only then does it protect the
    /// position for sure. An old one counts as a stop as soon as it might protect it.
    pub(super) fn check(
        &self,
        graph: &Graph,
        ports: &BrokerPorts,
        asked: Asked<'_>,
    ) -> Result<Goes, HandOrderError> {
        let open = ports.open(graph)?;
        let position = Position {
            held: ports.held(graph),
            on_their_way: self.on_their_way(asked.broker, asked.request, open),
        };
        match asked.order {
            HandOrder::Place(new) => check_new(new).map(|()| Goes::Order(new)),
            HandOrder::Close => {
                let held = ports.position(graph)?;
                position.closing_order(held).map(Goes::Order)
            }
            HandOrder::Replace { order, with } => {
                check_new(with)?;
                if order.strategy {
                    return Err(HandOrderError::StrategyOrder);
                }
                let row = open_row(open, order)?.ok_or(HandOrderError::UnknownOrder)?;
                let old = Resting::in_row(open, row);
                let asks_first = asked.stops == Stops::Keep && position.is_protected_by(old);
                // Where the user drags a stop in the app's own code, they see where it goes. What a
                // panel says about a price may be anything.
                let is_far = asked.by_panel && !Resting::from(with).is_as_near_as(old);
                if asks_first && (is_far || !position.is_as_protected_by(with, old)) {
                    return Err(HandOrderError::ReplacesStop);
                }
                Ok(Goes::Order(with))
            }
            HandOrder::Cancel(order) => {
                let waiting = self.waiting_replacements(asked.broker, asked.request, asked.line);
                let mut replacements = waiting.map(|(_, with)| Resting::from(with));
                let has_stop = replacements.any(|with| position.is_protected_by(with));
                if has_stop && asked.stops == Stops::Keep {
                    return Err(HandOrderError::CancelsStop);
                }
                let line = self.cancelled_with(asked, open, &position, order)?;
                Ok(Goes::Cancels { order, line })
            }
        }
    }

    /// Checks what the user asks as [`check`](Self::check) does, and returns what it does with a
    /// stop. Without a stop to take away, a yes makes no difference.
    pub(super) fn stops_taken(
        &self,
        graph: &Graph,
        ports: &BrokerPorts,
        asked: Asked<'_>,
    ) -> Result<Stops, HandOrderError> {
        let without_a_yes = Asked {
            stops: Stops::Keep,
            ..asked
        };
        match self.check(graph, ports, without_a_yes) {
            Err(HandOrderError::CancelsStop | HandOrderError::ReplacesStop) => {
                self.check(graph, ports, asked).map(|_| asked.stops)
            }
            checked => checked.map(|_| Stops::Keep),
        }
    }

    /// What a question about the stop that `order` would take away is about, as it is now. For
    /// that, `order` is the one of `request`, which doesn't count itself.
    ///
    /// # Errors
    ///
    /// Why `broker` says nothing about it, [`HandOrderError::NotReady`] while it hasn't run, and
    /// [`HandOrderError::UnknownOrder`] once the stop has ended.
    pub(in crate::host) fn stop_facts(
        &self,
        graph: &Graph,
        broker: NodeId,
        order: HandOrder,
        request: HandOrderRequest,
    ) -> Result<StopFacts, HandOrderError> {
        let ports = BrokerPorts::of(graph, broker)?;
        let open = ports.open(graph)?;
        let resting = |name| Ok(open_row(open, name)?.map(|row| Resting::in_row(open, row)));
        let (stop, is_change) = match order {
            HandOrder::Cancel(name) => (name, false),
            HandOrder::Replace { order, .. } => (order, true),
            HandOrder::Place(_) | HandOrder::Close => return Err(HandOrderError::UnknownOrder),
        };
        let names = self.line_of(broker, stop, open)?;
        // A change of one of them that waits, or a yes that takes one away.
        let changes = self.requests.iter().filter(|&(&id, other)| {
            let names_one = match other.order {
                HandOrder::Replace { order, .. } => names.contains(&order),
                HandOrder::Cancel(order) => other.stops == Stops::Remove && names.contains(&order),
                HandOrder::Place(_) | HandOrder::Close => false,
            };
            id != request && other.waits_for(broker) && names_one
        });
        let changes = changes.map(|(&id, _)| id).collect();
        let line = names.into_iter().map(|name| Ok((name, resting(name)?)));
        let line: Vec<(_, Option<Resting>)> = line.collect::<Result<_, HandOrderError>>()?;
        let held = ports.held(graph);
        let mut needed = None;
        if is_change {
            let old = line.first().and_then(|&(_, old)| old);
            let old = old.ok_or(HandOrderError::UnknownOrder)?;
            let position = Position {
                held,
                on_their_way: self.on_their_way(broker, request, open),
            };
            needed = old.size.map(|size| position.needs(size).to_bits());
        }
        let line = line
            .into_iter()
            .map(|(name, old)| (name, old.map(Listed::from)));
        Ok(StopFacts {
            line: line.collect(),
            changes,
            side: held.and_then(|held| held.partial_cmp(&0.0)),
            needed,
        })
    }

    /// The orders of the asked line a cancel of `order` goes to, without any that has ended for
    /// sure.
    fn cancelled_with(
        &self,
        asked: Asked<'_>,
        open: &Dataset,
        position: &Position,
        order: OrderName,
    ) -> Result<Vec<OrderName>, HandOrderError> {
        let mut names = Vec::new();
        let mut may_have_moved = false;
        let is_stop = |order| position.is_protected_by(order);
        let stays = |order| asked.stops == Stops::Keep && is_stop(order);
        // The user who chose Remove was asked about the order they named.
        let asked_about = match open_row(open, order)? {
            Some(row) => Some(Resting::in_row(open, row)),
            None => (self.unanswered(asked.broker, order)).map(|(new, _)| new.into()),
        };
        let names_a_stop = asked_about.is_some_and(is_stop);
        for &name in asked.line {
            if let Some(row) = open_row(open, name)? {
                if stays(Resting::in_row(open, row)) {
                    return Err(HandOrderError::CancelsStop);
                }
                names.push(name);
                continue;
            }
            // It isn't listed, so only what the host sent says what it is.
            let Some((new, is_unknown)) = self.unanswered(asked.broker, name) else {
                continue;
            };
            if is_unknown && name != order && !names_a_stop && is_stop(new.into()) {
                // The user named another order of the line, so a stop that may rest stays.
                may_have_moved = true;
            } else if stays(new.into()) {
                return Err(HandOrderError::CancelsStop);
            } else {
                names.push(name);
            }
        }
        if names.is_empty() && may_have_moved {
            // Nobody knows how the order ended, so the cancel goes out, and stays without an
            // answer until the broker has said what became of the stop.
            names.push(order);
        }
        if names.is_empty() {
            return Err(HandOrderError::UnknownOrder);
        }
        Ok(names)
    }

    /// The orders at `broker` that a cancel of `order` concerns, `order` first: every order that
    /// may rest in its place, or in whose place it may rest. A user who cancels one means that
    /// none of them rests.
    ///
    /// These are linked by replacements that went out and have no answer. Each leaves open
    /// whether the old order rests or the new one, however many follow each other and however
    /// many replace the same order.
    ///
    /// # Errors
    ///
    /// [`HandOrderError::UnknownOrder`] if `open` lists none of them and none has just gone out, so
    /// there is nothing the user could see to cancel.
    pub(super) fn line_of(
        &self,
        broker: NodeId,
        order: OrderName,
        open: &Dataset,
    ) -> Result<Vec<OrderName>, HandOrderError> {
        let links: Vec<[OrderName; 2]> = (self.requests.values())
            .filter(|request| request.broker == Some(broker))
            .filter_map(|request| match (request.order, request.state) {
                (
                    HandOrder::Replace { order: old, .. },
                    HandOrderState::Sent(new) | HandOrderState::Unknown(new),
                ) => Some([old, new]),
                _ => None,
            })
            .collect();
        let mut line = Vec::new();
        let mut seen = BTreeSet::from([order]);
        let mut to_look_at = vec![order];
        while let Some(name) = to_look_at.pop() {
            line.push(name);
            for link in links.iter().filter(|link| link.contains(&name)) {
                let others = link.iter().copied();
                to_look_at.extend(others.filter(|&other| seen.insert(other)));
            }
        }
        for &name in &line {
            let is_sent = matches!(self.unanswered(broker, name), Some((_, false)));
            if is_sent || open_row(open, name)?.is_some() {
                return Ok(line);
            }
        }
        Err(HandOrderError::UnknownOrder)
    }

    /// The requests before `request` that wait to replace one of `orders` at `broker`, each with
    /// the new order.
    pub(super) fn waiting_replacements<'a>(
        &'a self,
        broker: NodeId,
        request: HandOrderRequest,
        orders: &'a [OrderName],
    ) -> impl Iterator<Item = (HandOrderRequest, NewOrder)> + 'a {
        self.requests
            .range(..request)
            .filter(move |(_, request)| request.waits_for(broker))
            .filter_map(move |(&id, request)| match request.order {
                HandOrder::Replace { order, with } if orders.contains(&order) => Some((id, with)),
                HandOrder::Place(_)
                | HandOrder::Replace { .. }
                | HandOrder::Cancel(_)
                | HandOrder::Close => None,
            })
    }

    /// The new order that went out to `broker` as `name` and has no answer yet, and whether nobody
    /// knows what became of it.
    fn unanswered(&self, broker: NodeId, name: OrderName) -> Option<(NewOrder, bool)> {
        self.requests.values().find_map(|request| {
            let new = request.new_order()?;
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

    /// The orders for `broker` that may fill before `request` gets there: those by
    /// hand that were asked for before it and wait, or went out and have no answer, and the market
    /// orders that `open` lists, whoever placed them. A broker that has taken one of those fills
    /// it at the next price.
    ///
    /// One whose answer was lost doesn't count. The broker has run since, so its position has
    /// whatever it took, and otherwise one lost answer would hold up every later cancel.
    fn on_their_way(
        &self,
        broker: NodeId,
        request: HandOrderRequest,
        open: &Dataset,
    ) -> Vec<OnItsWay> {
        let earlier = self.requests.range(..request).map(|(_, earlier)| earlier);
        let by_hand = earlier
            .filter(|earlier| {
                earlier.broker == Some(broker)
                    && matches!(
                        earlier.state,
                        HandOrderState::Waiting | HandOrderState::Sent(_)
                    )
            })
            .filter_map(Request::size)
            .map(|size| OnItsWay {
                size,
                only_closes: false,
            });
        let has = |name, row| open.column(name).is_some_and(|column| column.is_valid(row));
        let at_the_market = (0..open.row_count())
            .filter(|&row| !has("limit", row) && !has("stop", row))
            .map(|row| OnItsWay {
                // One that can't be read counts on either side.
                size: number(open, "remaining", row).unwrap_or(f64::NAN),
                only_closes: flag(open, "closes", row) == Some(true),
            });
        by_hand.chain(at_the_market).collect()
    }
}

impl Request {
    /// The order it places, if it places one and that is known. The size of a close is known only
    /// once it goes out.
    fn new_order(&self) -> Option<NewOrder> {
        match self.order {
            HandOrder::Place(new) | HandOrder::Replace { with: new, .. } => Some(new),
            HandOrder::Close => self.closes_with,
            HandOrder::Cancel(_) => None,
        }
    }

    /// The size of the order it places, `None` if it places none. A close that hasn't gone out may
    /// trade either way, which is no number.
    fn size(&self) -> Option<f64> {
        match self.order {
            HandOrder::Cancel(_) => None,
            HandOrder::Place(_) | HandOrder::Replace { .. } | HandOrder::Close => {
                Some(self.new_order().map_or(f64::NAN, |new| new.quantity))
            }
        }
    }
}

/// What the account holds, as far as the host knows.
pub(super) struct Position {
    /// What the broker says. `None` if it doesn't.
    pub(super) held: Option<f64>,
    /// The orders that may change it before the next one gets there.
    pub(super) on_their_way: Vec<OnItsWay>,
}

/// An order that may fill before the next one gets to the broker.
#[derive(Clone, Copy, Debug)]
pub(super) struct OnItsWay {
    pub(super) size: f64,
    /// Whether the broker lists it as one that can only make the position smaller.
    pub(super) only_closes: bool,
}

/// What the user is asked about when an order would take a stop away. Once it differs, their answer
/// is about something else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::host) struct StopFacts {
    /// Every order that would go, with what the broker lists of it.
    line: Vec<(OrderName, Option<Listed>)>,
    /// The requests to change one of them, or to take one away, that wait for the broker.
    changes: Vec<HandOrderRequest>,
    /// Which side is held, if the broker says.
    side: Option<Ordering>,
    /// For a change of the stop, the bits of the size that protects the position as well as the
    /// stop does.
    needed: Option<u64>,
}

/// A [`Resting`] order with the bits of its numbers, so that one that isn't a number is equal to
/// itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Listed {
    numbers: [Option<u64>; 3],
    has_stop: bool,
    until: Option<Timestamp>,
    closes: Option<bool>,
}

impl From<Resting> for Listed {
    fn from(order: Resting) -> Self {
        Self {
            numbers: [order.size, order.stop, order.limit].map(|number| number.map(f64::to_bits)),
            has_stop: order.has_stop,
            until: order.until,
            closes: order.closes,
        }
    }
}

/// What of a resting order says whether it protects a position.
#[derive(Clone, Copy, Debug)]
pub(super) struct Resting {
    /// What is left of it, or `None` if that can't be read.
    pub(super) size: Option<f64>,
    /// Whether it has a stop price. One that can't be read counts.
    pub(super) has_stop: bool,
    pub(super) stop: Option<f64>,
    pub(super) limit: Option<f64>,
    /// The last bar it may fill in, `None` if it lives for one bar. The latest there is if the
    /// broker doesn't say.
    pub(super) until: Option<Timestamp>,
    /// `None` if that can't be read.
    pub(super) closes: Option<bool>,
}

impl Resting {
    /// The order in `row` of a broker's `open_orders`.
    pub(super) fn in_row(open: &Dataset, row: usize) -> Self {
        let until = times(open, "until").and_then(|until| until.get(row).copied());
        let is_known = |column: &Column| column.is_valid(row);
        Self {
            size: number(open, "remaining", row),
            has_stop: open.column("stop").is_none_or(is_known),
            stop: number(open, "stop", row),
            limit: number(open, "limit", row),
            until: until
                .filter(|_| open.column("until").is_some_and(is_known))
                .or(Some(NewOrder::UNTIL_CANCELLED)),
            closes: flag(open, "closes", row),
        }
    }
}

impl Resting {
    /// Whether this stop, in place of the stop `old`, trades no later than that one would: its
    /// price is no further from the market, so not lower for one that sells and not higher for one
    /// that buys, and its limit is the same. `false` if a price can't be read.
    pub(super) fn is_as_near_as(self, old: Self) -> bool {
        let (Some(new_stop), Some(old_stop), Some(size)) = (self.stop, old.stop, old.size) else {
            return false;
        };
        let is_near = if size.is_sign_positive() {
            new_stop <= old_stop
        } else {
            new_stop >= old_stop
        };
        is_near && self.limit == old.limit
    }
}

impl From<NewOrder> for Resting {
    fn from(new: NewOrder) -> Self {
        Self {
            size: Some(new.quantity),
            has_stop: new.stop.is_some(),
            stop: new.stop,
            limit: new.limit,
            until: new.until,
            closes: Some(new.closes),
        }
    }
}

impl Position {
    /// The order that closes the whole position, `held`, at the market. The broker sees to the
    /// closing orders that rest, which claim the same, and cuts this one to what is left of it.
    ///
    /// # Errors
    ///
    /// [`HandOrderError::NothingHeld`], or [`HandOrderError::PositionUnsure`] if another order may
    /// make the position larger or turn it around before this one gets there.
    fn closing_order(&self, held: f64) -> Result<NewOrder, HandOrderError> {
        if !self.on_their_way.iter().all(|order| order.only_closes) {
            return Err(HandOrderError::PositionUnsure);
        }
        if held == 0.0 {
            return Err(HandOrderError::NothingHeld);
        }
        Ok(NewOrder {
            closes: true,
            ..NewOrder::market(-held)
        })
    }

    /// How much an order in place of a closing one of `size` has to close, to protect the position
    /// as well: as much, or all that is held if nothing can change that first.
    fn needs(&self, size: f64) -> f64 {
        let is_all = |held: f64| self.on_their_way.is_empty() && held != 0.0;
        let held = self.held.filter(|held| held.is_finite() && is_all(*held));
        held.map_or(size.abs(), |held| size.abs().min(held.abs()))
    }

    /// Whether `new` in place of the stop `old` protects the position as `old` did, wherever its
    /// price is: it closes as much, or all that is held, on the same side. It lives as long, and it
    /// has no limit that `old` hadn't, which might keep it from filling. One without a lifetime
    /// keeps that of the closing order it replaces.
    pub(super) fn is_as_protected_by(&self, new: NewOrder, old: Resting) -> bool {
        let Some(size) = old.size else {
            return false;
        };
        new.closes
            && new.stop.is_some()
            && (old.limit.is_some() || new.limit.is_none())
            && new.quantity.is_sign_positive() == size.is_sign_positive()
            && new.quantity.abs() >= self.needs(size)
            && (new.until >= old.until || (new.until.is_none() && old.closes == Some(true)))
    }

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
        is_against(held) || self.on_their_way.iter().any(|order| is_against(order.size))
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
    let gains_above = quantity.is_sign_positive() != closes;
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
