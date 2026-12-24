//! Orders the user places by hand, which reach a broker through a node of the host's (ADR 0105).
//!
//! Only the app calls these, through [`Host`]. No plugin, command, palette plan or message of the
//! developer channel leads here, and a test looks for calls from elsewhere in this crate.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use achart_core::{Node, NodeDescription, NodeError, NodeId, Owner, Timestamp};
use achart_host::{
    HAND_ORDER_WAIT, HAND_ORDERS_KIND, HandOrderAct, HandOrderRow, HandOrdersNode,
    HandOrdersOutbox, NewOrder,
};

use super::Host;

mod error;
mod ports;

pub use error::HandOrderError;

pub use ports::BrokerPorts;
use ports::{feeding_node, hand_input, host_node, times};

/// The most new orders and replacements that may wait for one broker.
const MAX_WAITING: usize = 64;
/// How many requests that no longer wait the host remembers.
const MAX_REMEMBERED: usize = 256;
/// How long the host waits before it wakes a broker again that a request waits for, in nanoseconds.
const WAKE_AGAIN_AFTER: i64 = 1_000_000_000;

/// What the user asks of a broker by hand, for [`Host::order_by_hand`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum HandOrder {
    /// Place a new order.
    Place(NewOrder),
    /// Place an order in place of one that rests. The broker makes the change in one step where it
    /// can.
    Replace {
        /// The resting order, which was placed by hand.
        order: OrderName,
        /// The order that takes its place. Its quantity is what may still fill.
        with: NewOrder,
    },
    /// Cancel a resting order.
    Cancel(OrderName),
}

/// The name of an order at its broker, as `open_orders` lists it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OrderName {
    /// Whether it came from the strategy's orders, and not from those placed by hand.
    pub strategy: bool,
    /// When it was placed.
    pub time: Timestamp,
    /// Its id, which tells apart the orders of one time.
    pub id: i64,
}

/// A request made with [`Host::order_by_hand`], to ask what became of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HandOrderRequest(u64);

/// What became of a request, from [`Host::hand_order_state`], and what the app can tell the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum HandOrderState {
    /// It waits for the next step, or for a broker that starts over. The broker hasn't seen it, and
    /// [`Host::withdraw_hand_order`] can take it back.
    Waiting,
    /// It went out under this name, and the broker hasn't said anything about it yet. For a cancel,
    /// the name is that of the order to cancel.
    Sent(OrderName),
    /// The broker has said something about it, which may be a refusal: its
    /// [`hand_fills`](BrokerPorts::hand_fills) say what. A cancel is answered once its order no longer
    /// rests.
    Answered(OrderName),
    /// It went out, and the broker started over before it said anything. Nobody knows whether the
    /// broker took it, so say that there is no answer, and never that it is cancelled. The host
    /// doesn't send it again. If the name turns up at the broker later, the state is
    /// [`Answered`](Self::Answered).
    Unknown(OrderName),
    /// It didn't go out, for this reason, and never will. The broker hasn't seen it.
    NotSent(HandOrderError),
    /// The app took it back while it waited. The broker never saw it.
    Withdrawn,
    /// A cancel that wasn't needed any more: its order ended before the cancel could go out. The
    /// broker's fills say how it ended.
    AlreadyEnded(OrderName),
}

/// What the host keeps of the requests, and what it shares with its nodes.
pub(super) struct HandOrders {
    outboxes: Outboxes,
    requests: BTreeMap<HandOrderRequest, Request>,
    next: u64,
    /// When the host last woke each broker that a request waits for.
    woken: BTreeMap<NodeId, Timestamp>,
    /// The wall clock, in nanoseconds since 1970.
    clock: Rc<dyn Fn() -> i64>,
}

/// The outbox of each of the host's nodes, by the node. An edit that builds a node again gives the new
/// instance the same one.
#[derive(Clone, Default)]
pub(super) struct Outboxes(Rc<RefCell<BTreeMap<NodeId, HandOrdersOutbox>>>);

struct Request {
    /// `None` once the graph that held the broker is gone.
    broker: Option<NodeId>,
    order: HandOrder,
    state: HandOrderState,
    /// The wall clock's time when the app asked.
    asked: i64,
    /// The time of the first step after that, which dates the order.
    first_step: Option<Timestamp>,
}

impl HandOrders {
    pub(super) fn new(clock: Rc<dyn Fn() -> i64>) -> Self {
        Self {
            outboxes: Outboxes::default(),
            requests: BTreeMap::new(),
            next: 0,
            woken: BTreeMap::new(),
            clock,
        }
    }

    pub(super) fn outboxes(&self) -> &Outboxes {
        &self.outboxes
    }

    /// Lets go of the nodes when another graph takes the place of theirs, whose nodes may have the
    /// same ids. Nothing that waited is sent.
    pub(super) fn forget_graph(&mut self) {
        self.outboxes.0.borrow_mut().clear();
        self.woken.clear();
        for request in self.requests.values_mut() {
            request.broker = None;
            match request.state {
                HandOrderState::Waiting => {
                    request.state = HandOrderState::NotSent(HandOrderError::BrokerGone);
                }
                HandOrderState::Sent(name) => request.state = HandOrderState::Unknown(name),
                HandOrderState::Answered(_)
                | HandOrderState::Unknown(_)
                | HandOrderState::NotSent(_)
                | HandOrderState::Withdrawn
                | HandOrderState::AlreadyEnded(_) => {}
            }
        }
    }

    /// Drops the oldest requests that no longer wait, those the broker may still answer last.
    fn forget_oldest(&mut self) {
        let done = |request: &Request| !matches!(request.state, HandOrderState::Waiting);
        let mut kept: Vec<(bool, HandOrderRequest)> = self
            .requests
            .iter()
            .filter(|(_, request)| done(request))
            .map(|(&id, request)| (request.awaits_answer(), id))
            .collect();
        kept.sort_unstable();
        let surplus = kept.len().saturating_sub(MAX_REMEMBERED);
        for (_, id) in kept.into_iter().take(surplus) {
            self.requests.remove(&id);
        }
    }

    /// The brokers with a request that waits, or that the broker may still answer.
    fn brokers(&self) -> BTreeSet<NodeId> {
        self.requests
            .values()
            .filter(|request| request.state == HandOrderState::Waiting || request.awaits_answer())
            .filter_map(|request| request.broker)
            .collect()
    }
}

impl Request {
    /// Whether it went out and the broker hasn't said anything about it.
    fn awaits_answer(&self) -> bool {
        matches!(
            self.state,
            HandOrderState::Sent(_) | HandOrderState::Unknown(_)
        )
    }

    /// Whether it waited too long at step time `now` and wall-clock time `wall`. A cancel never does:
    /// one that is lost is as bad as an order that comes late (ADR 0105, "Waiting for a broker that
    /// starts over").
    fn is_late(&self, now: Timestamp, wall: i64) -> bool {
        let steps = self
            .first_step
            .map_or(0, |first| now.0.saturating_sub(first.0));
        // The wall clock goes on while the machine sleeps, when no step runs.
        let waited = steps.max(wall.saturating_sub(self.asked));
        let limit = i64::try_from(HAND_ORDER_WAIT).unwrap_or(i64::MAX);
        !matches!(self.order, HandOrder::Cancel(_)) && waited > limit
    }
}

impl Outboxes {
    /// Builds the host's node `node` from `description`, whose kind is [`HAND_ORDERS_KIND`].
    pub(super) fn build(
        &self,
        node: NodeId,
        description: &NodeDescription,
    ) -> Result<Box<dyn Node>, NodeError> {
        if *description != node_description() {
            return Err(NodeError {
                message: "the node for orders placed by hand has no settings".into(),
            });
        }
        let outbox = self.0.borrow_mut().entry(node).or_default().clone();
        Ok(Box::new(HandOrdersNode::on_paper(outbox)))
    }

    fn of(&self, node: NodeId) -> Option<HandOrdersOutbox> {
        self.0.borrow().get(&node).cloned()
    }
}

fn node_description() -> NodeDescription {
    NodeDescription {
        kind: HAND_ORDERS_KIND.into(),
        settings: Vec::new(),
        settings_version: 0,
    }
}

impl Host {
    /// Adds the host's node through which `broker`, on paper, gets the orders the user places by hand,
    /// and connects it. Returns the node, or the one the broker has already.
    /// [`order_by_hand`](Self::order_by_hand) shows it in use.
    ///
    /// Call it in the undo group in which the app adds the broker, so one undo takes back both, and
    /// once for a broker of a workspace saved before this existed. The broker owns the node, so
    /// removing or restoring one takes the other along. If another node owns the broker, that one owns
    /// this node too.
    ///
    /// Connecting the node makes the broker start over, as every edit of its wires does. No order by
    /// hand from before that reaches it again, since a broker never gets a reset's rows. A broker that
    /// keeps its account in the store goes on from there. One that keeps none, such as a backtest's,
    /// then no longer knows of them.
    ///
    /// # Errors
    ///
    /// [`HandOrderError::NoSuchBroker`], [`HandOrderError::TakesNone`] and [`HandOrderError::Live`] if
    /// the node takes no orders by hand on paper, [`HandOrderError::InputTaken`] if something else
    /// feeds its input, [`HandOrderError::OtherColumns`] if the input asks for a column the host
    /// doesn't write, and [`HandOrderError::FeedsOthers`] if the broker's node feeds more than it.
    /// The graph is then as it was.
    pub fn connect_hand_orders(&mut self, broker: NodeId) -> Result<NodeId, HandOrderError> {
        let input = hand_input(&self.graph, broker)?;
        match feeding_node(&self.graph, input) {
            Err(HandOrderError::NotConnected) => {}
            connected => return connected,
        }
        let owner = match self.graph.owner(broker) {
            Some(owner @ Owner::Node(_)) => owner,
            Some(Owner::Chart(_) | Owner::Window(_)) | None => Owner::Node(broker),
        };
        self.graph.begin_group();
        self.with_factory(|graph, factory| {
            let added = graph
                .add_described_owned(node_description(), owner, factory)
                .ok()
                .filter(|node| graph.connect(node.output(0), input).is_ok());
            if added.is_some() {
                graph.end_group();
            } else {
                let _taken_back = graph.abandon_group(factory);
            }
            // The owner is there and the input is free, so only the columns can be the reason.
            added.ok_or(HandOrderError::OtherColumns)
        })
    }

    /// Asks `broker` for what `order` says, in the user's name, and returns the request, whose state
    /// [`hand_order_state`](Self::hand_order_state) gives.
    ///
    /// The next [`step`](Self::step) sends it. It waits if an edit makes the broker start over in that
    /// step, since the order would be lost. A new order or a replacement waits at most 10 seconds, and
    /// then isn't sent at all. A cancel waits until it can go. The app has to step for that, as it does
    /// anyway.
    ///
    /// Only the app may call this, for something the user just did. On paper the host shows no screen,
    /// so the app shows what was done. The host doesn't know the market or the broker's bars: the broker
    /// still refuses what doesn't fit, such as a size below the smallest order or an order past its last
    /// bar, and says so in its [`hand_fills`](BrokerPorts::hand_fills).
    ///
    /// # From the broker to the answer
    ///
    /// ```no_run
    /// use achart_core::{ColumnValues, Graph, NodeId, Timestamp};
    /// use achart_desktop::{
    ///     HandOrder, HandOrderRequest, HandOrderState, Host, NewOrder, YourDefaults,
    /// };
    ///
    /// /// Adds a broker that reads `bars` and takes orders by hand. One undo takes back all of it.
    /// fn add_broker(host: &mut Host, bars: NodeId) -> Result<NodeId, Box<dyn std::error::Error>> {
    ///     host.graph_mut().begin_group_with_label("Paper account");
    ///     let broker = host.add_node("broker.paper", Vec::new(), YourDefaults::none())?;
    ///     host.graph_mut().connect(bars.output(0), broker.input(0))?;
    ///     host.connect_hand_orders(broker)?;
    ///     host.graph_mut().end_group();
    ///     Ok(broker)
    /// }
    ///
    /// /// Buys one unit at the market. The broker has to have run, which takes a step or two.
    /// fn buy(host: &mut Host, broker: NodeId) -> Result<HandOrderRequest, Box<dyn std::error::Error>> {
    ///     Ok(host.order_by_hand(broker, HandOrder::Place(NewOrder::market(1.0)))?)
    /// }
    ///
    /// /// What to tell the user after each step.
    /// fn news(host: &Host, broker: NodeId, request: HandOrderRequest) -> Option<String> {
    ///     Some(match host.hand_order_state(request)? {
    ///         HandOrderState::Waiting | HandOrderState::Sent(_) => "On its way".into(),
    ///         HandOrderState::Answered(name) => {
    ///             let ports = host.broker_ports(broker).ok()?;
    ///             let answers = host.graph().output(ports.hand_fills)?;
    ///             let ColumnValues::Timestamp(orders) = &answers.column("order")?.values else {
    ///                 return None;
    ///             };
    ///             let row = orders.iter().rposition(|&time| time == name.time)?;
    ///             let ColumnValues::F64(filled) = &answers.column("quantity")?.values else {
    ///                 return None;
    ///             };
    ///             // Nothing filled and nothing left to fill: the broker refused it.
    ///             format!("Filled {}", filled.get(row)?)
    ///         }
    ///         HandOrderState::Unknown(_) => "No answer from the broker".into(),
    ///         HandOrderState::NotSent(reason) => format!("Not sent: {reason}"),
    ///         _ => return None,
    ///     })
    /// }
    /// # let _ = (add_broker, buy, news);
    /// ```
    ///
    /// # To cancel an order whose request the app holds
    ///
    /// Rows go out only inside `step`, so nothing changes between two calls of the app's. While the
    /// request waits, the order has no name yet, and [`withdraw_hand_order`](Self::withdraw_hand_order)
    /// takes it back. Once it went out, [`HandOrder::Cancel`] reaches it by its name:
    ///
    /// ```no_run
    /// use achart_core::NodeId;
    /// use achart_desktop::{HandOrder, HandOrderError, HandOrderRequest, HandOrderState, Host};
    ///
    /// fn cancel(
    ///     host: &mut Host,
    ///     broker: NodeId,
    ///     order: HandOrderRequest,
    /// ) -> Result<(), HandOrderError> {
    ///     if host.withdraw_hand_order(order) {
    ///         return Ok(());
    ///     }
    ///     if let Some(HandOrderState::Sent(name) | HandOrderState::Answered(name)) =
    ///         host.hand_order_state(order)
    ///     {
    ///         let _cancel = host.order_by_hand(broker, HandOrder::Cancel(name))?;
    ///     }
    ///     Ok(())
    /// }
    /// # let _ = cancel;
    /// ```
    ///
    /// For [`HandOrderState::Unknown`] nobody knows whether the order rests. If it turns up in
    /// [`open_orders`](BrokerPorts::open_orders), it is `Answered`, and the same cancel works.
    ///
    /// # Errors
    ///
    /// Why the order can't be placed as it is. Nothing is sent then.
    ///
    /// - The broker: [`HandOrderError::NoSuchBroker`], [`HandOrderError::TakesNone`],
    ///   [`HandOrderError::Live`], [`HandOrderError::NotConnected`] before
    ///   [`connect_hand_orders`](Self::connect_hand_orders), [`HandOrderError::InputTaken`],
    ///   [`HandOrderError::FeedsOthers`], [`HandOrderError::NotReady`] until the broker has run, and
    ///   [`HandOrderError::TooManyWaiting`].
    /// - The numbers: [`HandOrderError::NotANumber`], [`HandOrderError::NoSize`],
    ///   [`HandOrderError::WrongSide`], [`HandOrderError::StopLossOnClosing`] and
    ///   [`HandOrderError::TargetOnClosing`].
    /// - The order to replace or cancel: [`HandOrderError::UnknownOrder`] if it has ended or never was,
    ///   and [`HandOrderError::StrategyOrder`] to replace a strategy's.
    /// - A stop: for now it can neither be cancelled by hand nor replaced by an order that isn't one
    ///   ([`HandOrderError::CancelsStop`], [`HandOrderError::ReplacesStop`]), since the host has to ask
    ///   the user first and can't yet (#1019). While an earlier order waits or has no answer, every
    ///   order with a stop price counts as a stop, since the position isn't known.
    pub fn order_by_hand(
        &mut self,
        broker: NodeId,
        order: HandOrder,
    ) -> Result<HandOrderRequest, HandOrderError> {
        let ports = BrokerPorts::of(&self.graph, broker)?;
        host_node(&self.graph, broker)?;
        if self.graph.output(ports.open_orders).is_none() {
            return Err(HandOrderError::NotReady);
        }
        let next = HandOrderRequest(self.hand_orders.next);
        ports.check(&self.graph, order, self.is_position_known(broker, next))?;
        let waiting = |request: &&Request| {
            request.broker == Some(broker) && request.state == HandOrderState::Waiting
        };
        let requests = &self.hand_orders.requests;
        if matches!(order, HandOrder::Cancel(_)) {
            let mut same = requests.iter().filter(|(_, request)| waiting(request));
            if let Some((&request, _)) = same.find(|(_, request)| request.order == order) {
                return Ok(request);
            }
        } else if requests.values().filter(waiting).count() >= MAX_WAITING {
            return Err(HandOrderError::TooManyWaiting);
        }
        self.hand_orders.next += 1;
        let asked = (self.hand_orders.clock)();
        self.hand_orders.requests.insert(
            next,
            Request {
                broker: Some(broker),
                order,
                state: HandOrderState::Waiting,
                asked,
                first_step: None,
            },
        );
        Ok(next)
    }

    /// Takes back `request` if it still [waits](HandOrderState::Waiting), and returns whether it did.
    /// One that went out has a name, so [`HandOrder::Cancel`] reaches it, as
    /// [`order_by_hand`](Self::order_by_hand) shows.
    pub fn withdraw_hand_order(&mut self, request: HandOrderRequest) -> bool {
        let Some(request) = self.hand_orders.requests.get_mut(&request) else {
            return false;
        };
        let waits = request.state == HandOrderState::Waiting;
        if waits {
            request.state = HandOrderState::Withdrawn;
        }
        waits
    }

    /// What became of `request`. `None` if the host has forgotten it: it remembers every request that
    /// waits, and the latest 256 others. Those a broker may still answer are forgotten last.
    #[must_use]
    pub fn hand_order_state(&self, request: HandOrderRequest) -> Option<HandOrderState> {
        Some(self.hand_orders.requests.get(&request)?.state)
    }

    /// The ports of `broker` for orders placed by hand, to read its answers and the orders that rest.
    /// The broker needs no node of the host's for this.
    ///
    /// # Errors
    ///
    /// [`HandOrderError::NoSuchBroker`], [`HandOrderError::TakesNone`] and [`HandOrderError::Live`] if
    /// the node takes no orders by hand on paper.
    pub fn broker_ports(&self, broker: NodeId) -> Result<BrokerPorts, HandOrderError> {
        BrokerPorts::of(&self.graph, broker)
    }

    /// Hands the requests that can go to the host's nodes, right before a step at `now`.
    pub(super) fn send_hand_orders(&mut self, now: Timestamp) {
        for broker in self.hand_orders.brokers() {
            // Between two steps only an edit can make a broker start over.
            self.note_unanswered(broker);
            self.send_to(broker, now);
        }
    }

    /// Notes what the brokers said in the step that just ran.
    pub(super) fn note_hand_answers(&mut self) {
        for broker in self.hand_orders.brokers() {
            let ports = BrokerPorts::of(&self.graph, broker);
            let requests = self.hand_orders.requests.values_mut();
            for request in requests.filter(|request| request.broker == Some(broker)) {
                if let (Ok(ports), HandOrderState::Sent(name) | HandOrderState::Unknown(name)) =
                    (&ports, request.state)
                    && ports.has_answered(&self.graph, request.order, name)
                {
                    request.state = HandOrderState::Answered(name);
                }
            }
            // A broker that failed in this step starts over.
            self.note_unanswered(broker);
        }
        self.hand_orders.forget_oldest();
    }

    /// Marks what went out to `broker` as unknown if it starts over before it has said anything. The
    /// rows come with a reset then, which its gate never passes.
    fn note_unanswered(&mut self, broker: NodeId) {
        if self.graph.will_start_over(broker) == Some(false) {
            return;
        }
        for request in self.hand_orders.requests.values_mut() {
            if request.broker == Some(broker)
                && let HandOrderState::Sent(name) = request.state
            {
                request.state = HandOrderState::Unknown(name);
            }
        }
    }

    /// Sends what waits for `broker` in the step at `now`, if the broker can take it.
    fn send_to(&mut self, broker: NodeId, now: Timestamp) {
        let ready = BrokerPorts::of(&self.graph, broker)
            .and_then(|ports| Ok((ports, host_node(&self.graph, broker)?)));
        let waits = self.still_waiting(broker, now, ready.as_ref().err().copied());
        let Ok((ports, node)) = ready else {
            return;
        };
        if waits.is_empty() {
            self.hand_orders.woken.remove(&broker);
            return;
        }
        let runs_on = |node| self.graph.will_start_over(node) == Some(false);
        if !runs_on(broker) || !runs_on(node) {
            self.wake_waited_for(broker, node, now);
            return;
        }
        self.hand_orders.woken.remove(&broker);
        let Some(outbox) = self.hand_orders.outboxes.of(node) else {
            return;
        };
        let written = self.graph.output(node.output(0));
        let last = written.and_then(|rows| Some(*times(rows, "time")?.last()?));
        let mut last = last.max(outbox.started());
        for id in waits {
            if !self.may_still_go(broker, id, &ports) {
                continue;
            }
            if let Some(request) = self.hand_orders.requests.get_mut(&id) {
                let (row, name) = row_of(request, now, last);
                last = Some(row.time);
                outbox.push(row);
                request.state = HandOrderState::Sent(name);
            }
        }
        self.graph.wake(node);
    }

    /// Checks the waiting request `id` once more, since the broker may have changed since the app
    /// asked, and returns whether it goes out now. One that never will gets its last state. While the
    /// broker's orders can't be read, nothing is known, so it goes on waiting.
    fn may_still_go(&mut self, broker: NodeId, id: HandOrderRequest, ports: &BrokerPorts) -> bool {
        let is_position_known = self.is_position_known(broker, id);
        let Some(request) = self.hand_orders.requests.get_mut(&id) else {
            return false;
        };
        let checked = ports.check(&self.graph, request.order, is_position_known);
        request.state = match (checked, request.order) {
            (Ok(()), _) => return true,
            (Err(HandOrderError::NotReady), _) => return false,
            (Err(HandOrderError::UnknownOrder), HandOrder::Cancel(name)) => {
                HandOrderState::AlreadyEnded(name)
            }
            (Err(error), _) => HandOrderState::NotSent(error),
        };
        false
    }

    /// Whether the position `broker` gives still holds once it gets to `request`: no order asked for
    /// before that waits, or was sent and has no answer yet. A cancel doesn't change the position.
    fn is_position_known(&self, broker: NodeId, request: HandOrderRequest) -> bool {
        let starts_over = self.graph.will_start_over(broker) != Some(false);
        let earlier = self.hand_orders.requests.range(..request);
        !earlier
            .filter(|(_, earlier)| {
                earlier.broker == Some(broker) && !matches!(earlier.order, HandOrder::Cancel(_))
            })
            .any(|(_, earlier)| match earlier.state {
                HandOrderState::Waiting | HandOrderState::Sent(_) => true,
                // Once the broker has started over, it gives the position of its account again.
                HandOrderState::Unknown(_) => starts_over,
                HandOrderState::Answered(_)
                | HandOrderState::NotSent(_)
                | HandOrderState::Withdrawn
                | HandOrderState::AlreadyEnded(_) => false,
            })
    }

    /// The requests that still wait for `broker` in the step at `now`, oldest first. Ends the others:
    /// all of them if `problem` keeps the broker from getting orders at all, and those that waited too
    /// long.
    fn still_waiting(
        &mut self,
        broker: NodeId,
        now: Timestamp,
        problem: Option<HandOrderError>,
    ) -> Vec<HandOrderRequest> {
        let wall = (self.hand_orders.clock)();
        let mut waits = Vec::new();
        for (&id, request) in &mut self.hand_orders.requests {
            if request.broker != Some(broker) || request.state != HandOrderState::Waiting {
                continue;
            }
            request.first_step.get_or_insert(now);
            let ended = match problem {
                Some(HandOrderError::NoSuchBroker) => HandOrderError::BrokerGone,
                Some(problem) => problem,
                None if request.is_late(now, wall) => HandOrderError::TooLate,
                None => {
                    waits.push(id);
                    continue;
                }
            };
            request.state = HandOrderState::NotSent(ended);
        }
        waits
    }

    /// Wakes `broker` and the host's `node`, so that they start over and can take what waits in the
    /// step after that. A broker whose last update failed does nothing until something wakes it. One
    /// that can't run, as while it has no bars, is woken again only now and then.
    fn wake_waited_for(&mut self, broker: NodeId, node: NodeId, now: Timestamp) {
        let woken = self.hand_orders.woken.get(&broker);
        if woken.is_some_and(|at| now.0.saturating_sub(at.0) < WAKE_AGAIN_AFTER && now >= *at) {
            return;
        }
        self.hand_orders.woken.insert(broker, now);
        self.graph.wake(node);
        self.graph.wake(broker);
    }
}

/// The row that does what `request` asks, dated after `last`, and the name of the order it is about.
///
/// An order has the time of the first step after the user asked for it. If the clock went back, it is
/// dated just after the row before it. A cancel uses up no name, so its row has the time of the step.
fn row_of(request: &Request, now: Timestamp, last: Option<Timestamp>) -> (HandOrderRow, OrderName) {
    let after_last = last.map_or(i64::MIN, |last| last.0.saturating_add(1));
    let dated = |time: Timestamp| Timestamp(time.0.max(after_last));
    let placed = |id, order, replaces| {
        let time = dated(request.first_step.unwrap_or(now));
        let name = OrderName {
            strategy: false,
            time,
            id,
        };
        let does = HandOrderAct::Place { order, replaces };
        (HandOrderRow { time, id, does }, name)
    };
    match request.order {
        HandOrder::Place(order) => placed(0, order, None),
        HandOrder::Replace { order, with } => placed(order.id, with, Some(order.time)),
        HandOrder::Cancel(name) => {
            let does = HandOrderAct::Cancel {
                placed: name.time,
                strategy: name.strategy,
            };
            let row = HandOrderRow {
                time: dated(now),
                id: name.id,
                does,
            };
            (row, name)
        }
    }
}

#[cfg(test)]
mod tests;
