//! Orders the user places by hand, which reach a broker through a node of the host's (ADR 0105).
//!
//! Only the app calls these, through [`Host`]. No plugin, command, palette plan or message of the
//! developer channel leads here, and a test looks for calls from elsewhere in this crate.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

pub use achart_abi::orders::OrderName;
use achart_core::{
    Graph, Node, NodeDescription, NodeError, NodeId, OutputVersion, Owner, Timestamp,
};
use achart_host::{
    HAND_ORDER_WAIT, HAND_ORDERS_KIND, HandOrderAct, HandOrderRow, HandOrdersNode,
    HandOrdersOutbox, NewOrder, hand_orders_schema,
};

use super::Host;

mod check;
mod error;
mod origin;
mod ports;

pub use error::HandOrderError;

use check::{Asked, Goes};
pub(in crate::host) use check::{StopFacts, Stops};
pub(in crate::host) use origin::Origin;
pub use ports::BrokerPorts;
use ports::{feeding_node, hand_input, times};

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
    /// Cancel a resting order, so that nothing rests in its place either. If a replacement has gone
    /// out and the broker hasn't answered yet, this cancels both, whichever of the two it names,
    /// and so on through a line of replacements. One that still waits is withdrawn. A replacement
    /// that is a stop stays if its answer was lost and the cancel names another order.
    Cancel(OrderName),
    /// Close the whole position at the market.
    ///
    /// The host takes the side and the size from what the broker holds when the order goes out, not
    /// from when the user asked. So it refuses this while another order may still make the position
    /// larger or turn it around. It sells what a stop or a target claims too, and once nothing is
    /// held the broker ends every closing order that rests, with the reason `flat` in its answers.
    /// Those are the orders of [`open_orders`](BrokerPorts::open_orders) with `closes` set, so an
    /// app that asks the user first can name them.
    ///
    /// A panel's order that waits holds it up like one of the app's. Name the order that is in the
    /// way when this fails with [`HandOrderError::PositionUnsure`].
    ///
    /// An order whose outcome is [`Unknown`](HandOrderState::Unknown) doesn't hold it up, and the
    /// broker never sells more than it holds. Tell the user of one, though:
    /// [`Host::has_unknown_hand_order`] says whether there is any.
    ///
    /// The broker may still hold something after it has answered, as when a strategy bought in the
    /// same step, or an entry that rested filled before the close did. So read its
    /// [`positions`](BrokerPorts::positions) before you say that the position is closed.
    Close,
}

/// A request made with [`Host::order_by_hand`], to ask what became of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HandOrderRequest(u64);

/// What became of a request, from [`Host::hand_order_state`], and what the app can tell the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum HandOrderState {
    /// It waits for the next step, or for a broker that starts over or hasn't read its account. The
    /// broker hasn't seen it, and [`Host::withdraw_hand_order`] can take it back.
    Waiting,
    /// It went out under this name, and the broker hasn't answered yet. For a cancel, the name is that
    /// of the order to cancel.
    Sent(OrderName),
    /// The broker lists it in [`open_orders`](BrokerPorts::open_orders), or says in its
    /// [`hand_fills`](BrokerPorts::hand_fills) that nothing is left of it, as for a refusal. A cancel
    /// is answered once nothing it went to rests, and the broker has answered its order and every
    /// replacement of it. Until then one of them can still turn up.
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
    /// What each broker's `open_orders` and `hand_fills` were when the host last read them.
    heard: BTreeMap<NodeId, [Option<OutputVersion>; 2]>,
    /// The wall clock, in nanoseconds since 1970.
    clock: Rc<dyn Fn() -> i64>,
    /// A clock in nanoseconds that never goes back.
    steady: Rc<dyn Fn() -> u64>,
}

/// The outbox of each of the host's nodes, by the node. An edit that builds a node again gives the
/// new instance the same one.
#[derive(Clone, Default)]
pub(super) struct Outboxes(Rc<RefCell<BTreeMap<NodeId, HandOrdersOutbox>>>);

struct Request {
    /// `None` once the graph that held the broker is gone.
    broker: Option<NodeId>,
    order: HandOrder,
    state: HandOrderState,
    /// The broker as it was when the app asked.
    origin: Origin,
    /// For a cancel, every order it concerns ([`HandOrders::line_of`]).
    line: Vec<OrderName>,
    /// For a cancel that went out, the orders it went to.
    cancels: Vec<OrderName>,
    /// For a close that went out, the order that closes.
    closes_with: Option<NewOrder>,
    stops: Stops,
    /// Whether a panel requested it.
    by_panel: bool,
    asked: AskedAt,
    /// For one that takes a stop away as the user said, that stop as it was then.
    facts: Option<StopFacts>,
    /// The time of the first step after that, which dates the order.
    first_step: Option<Timestamp>,
}

/// Who asks for an order in the user's name.
#[derive(Clone, Copy, Debug)]
pub(super) enum RequestedBy {
    /// The app, now.
    App,
    /// A panel, at `asked`.
    Panel { asked: AskedAt },
}

impl RequestedBy {
    /// Whether a panel asks, and when the user did.
    fn panel_and_time(self, hand_orders: &HandOrders) -> (bool, AskedAt) {
        match self {
            Self::App => (false, hand_orders.now()),
            Self::Panel { asked } => (true, asked),
        }
    }
}

/// When the user asked for an order, by both clocks.
#[derive(Clone, Copy, Debug)]
pub(super) struct AskedAt {
    /// The wall clock's time. It goes on while the machine sleeps, and someone can set it back.
    wall: i64,
    /// The time of a clock that never goes back, and may stand still while the machine sleeps.
    steady: u64,
}

impl HandOrders {
    pub(super) fn new(clock: Rc<dyn Fn() -> i64>, steady: Rc<dyn Fn() -> u64>) -> Self {
        Self {
            outboxes: Outboxes::default(),
            requests: BTreeMap::new(),
            next: 0,
            woken: BTreeMap::new(),
            heard: BTreeMap::new(),
            clock,
            steady,
        }
    }

    /// Reads the time that never goes back from `steady`.
    pub(super) fn set_steady_clock(&mut self, steady: Rc<dyn Fn() -> u64>) {
        self.steady = steady;
    }

    pub(super) fn outboxes(&self) -> &Outboxes {
        &self.outboxes
    }

    /// Goes on with another graph, whose nodes were built with `outboxes`. They may have the ids of
    /// the old graph's nodes, so nothing that waited is sent.
    pub(super) fn start_graph(&mut self, outboxes: Outboxes) {
        self.outboxes = outboxes;
        self.woken.clear();
        self.heard.clear();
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

    /// Whether `broker` gets orders by hand through the host's node.
    pub(super) fn reach(&self, graph: &Graph, broker: NodeId) -> Result<(), HandOrderError> {
        BrokerPorts::of(graph, broker)?;
        self.node_of(graph, broker).map(|_| ())
    }

    /// The time, for an order that the user asks for now.
    pub(super) fn now(&self) -> AskedAt {
        AskedAt {
            wall: (self.clock)(),
            steady: (self.steady)(),
        }
    }

    /// The cancel `order` that waits for `broker` already, and does the same with a stop. One that
    /// takes a stop away has limits of its own, so it is never the same as a plain one.
    fn waiting_cancel(
        &self,
        broker: NodeId,
        order: HandOrder,
        stops: Stops,
    ) -> Option<HandOrderRequest> {
        let mut requests = self.requests.iter();
        let same = requests
            .find(|(_, own)| own.waits_for(broker) && own.order == order && own.stops == stops);
        same.map(|(&id, _)| id)
    }

    /// How many orders wait for `broker` that the panels requested, or the app.
    fn count_waiting(&self, broker: NodeId, by_panel: bool) -> usize {
        let waiting = self.requests.values().filter(|own| own.waits_for(broker));
        waiting.filter(|own| own.by_panel == by_panel).count()
    }

    /// Notes that the user said yes to the request `id` once more, at `asked`, and about the stop
    /// as it is now.
    fn say_yes_again(&mut self, graph: &Graph, id: HandOrderRequest, asked: AskedAt) {
        if let Some(request) = self.requests.get_mut(&id) {
            (request.asked, request.first_step) = (asked, None);
        }
        self.bind_to_stop(graph, id);
    }

    /// Lets `request`, to which the user just said yes, go out only while the stop it takes away is
    /// as it is now.
    fn bind_to_stop(&mut self, graph: &Graph, id: HandOrderRequest) {
        let Some(request) = self.requests.get(&id) else {
            return;
        };
        let Some(broker) = request.broker else {
            return;
        };
        match self.stop_facts(graph, broker, request.order, id) {
            Ok(facts) => {
                if let Some(request) = self.requests.get_mut(&id) {
                    request.facts = Some(facts);
                }
            }
            // It could be read a moment ago, so this doesn't happen. Never send it unbound.
            Err(error) => self.end_waiting(id, error),
        }
    }

    /// The request that is made next.
    pub(super) fn next_request(&self) -> HandOrderRequest {
        HandOrderRequest(self.next)
    }

    /// Ends `request` for the reason `why` if it still waits for its broker.
    pub(super) fn end_waiting(&mut self, request: HandOrderRequest, why: HandOrderError) {
        if let Some(request) = self.requests.get_mut(&request)
            && request.state == HandOrderState::Waiting
        {
            request.state = HandOrderState::NotSent(why);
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

    /// The outbox of the host's node that feeds `broker`, and the node.
    fn node_of(
        &self,
        graph: &Graph,
        broker: NodeId,
    ) -> Result<(NodeId, HandOrdersOutbox), HandOrderError> {
        let node = feeding_node(graph, hand_input(graph, broker)?)?;
        // One without an outbox isn't the host's, whatever its kind says.
        let outbox = self.outboxes.of(node).ok_or(HandOrderError::InputTaken)?;
        Ok((node, outbox))
    }

    /// Reads what `broker` says about the requests that have no answer yet, if it has said
    /// something since the last time.
    fn hear(&mut self, graph: &Graph, broker: NodeId) {
        let Ok(ports) = BrokerPorts::of(graph, broker) else {
            return;
        };
        let versions = ports.versions(graph);
        if self.heard.insert(broker, versions) == Some(versions) {
            return;
        }
        // Another account's list says nothing about an order of the old one.
        let is_same = |request: &Request| graph.description(broker) == Some(&request.origin.broker);
        let mut open: Vec<&mut Request> = (self.requests.values_mut())
            .filter(|request| request.broker == Some(broker) && request.awaits_answer())
            .collect();
        let names = open.iter().flat_map(|request| request.names()).collect();
        let news = ports.news(graph, &names);
        // Orders that went out and have no answer, so they may still turn up in the list. The
        // cancels of them come later in the map.
        let mut silent = BTreeSet::new();
        for request in &mut open {
            let (HandOrderState::Sent(name) | HandOrderState::Unknown(name)) = request.state else {
                continue;
            };
            let is_answered = if !is_same(request) {
                false
            } else if matches!(request.order, HandOrder::Cancel(_)) {
                let resting = news.resting.as_ref();
                let rests =
                    |all: &BTreeSet<_>| request.cancels.iter().any(|name| all.contains(name));
                let is_open = request.line.iter().any(|name| silent.contains(name));
                !is_open && resting.is_some_and(|all| !rests(all))
            } else {
                news.answers(name)
            };
            if is_answered {
                request.state = HandOrderState::Answered(name);
            } else if !matches!(request.order, HandOrder::Cancel(_)) {
                silent.insert(name);
            }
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

    /// The names it went out under, and for a cancel those of the orders it went to.
    fn names(&self) -> impl Iterator<Item = OrderName> + use<> {
        let own = match self.state {
            HandOrderState::Sent(name) | HandOrderState::Unknown(name) => Some(name),
            HandOrderState::Waiting
            | HandOrderState::Answered(_)
            | HandOrderState::NotSent(_)
            | HandOrderState::Withdrawn
            | HandOrderState::AlreadyEnded(_) => None,
        };
        own.into_iter().chain(self.cancels.clone())
    }

    /// Whether it waits to go out to `broker`.
    fn waits_for(&self, broker: NodeId) -> bool {
        self.broker == Some(broker) && self.state == HandOrderState::Waiting
    }

    /// Whether `now` is another broker than the one the user meant. For a new order the broker has
    /// to be as it was, with everything its required inputs come from. A cancel names an order of
    /// an account, which only the broker's own settings can change.
    fn is_for_another(&self, now: Option<&Origin>) -> bool {
        match self.order {
            HandOrder::Place(_) | HandOrder::Replace { .. } | HandOrder::Close => {
                now != Some(&self.origin)
            }
            HandOrder::Cancel(_) => now.is_none_or(|now| now.broker != self.origin.broker),
        }
    }

    /// Whether it waited too long at step time `step` and by the clocks at `now`. A cancel
    /// never does: one that is lost is as bad as an order that comes late (ADR 0105, "Waiting for a
    /// broker that starts over"). One that takes a stop away does, since the user said yes to what
    /// they saw then.
    fn is_late(&self, step: Timestamp, now: AskedAt) -> bool {
        let steps = self
            .first_step
            .map_or(0, |first| step.0.saturating_sub(first.0));
        let is_late = steps > LONGEST_WAIT || is_too_old(self.asked, now);
        let may_wait = matches!(self.order, HandOrder::Cancel(_)) && self.stops == Stops::Keep;
        is_late && !may_wait
    }
}

/// [`HAND_ORDER_WAIT`] as a time.
const LONGEST_WAIT: i64 = HAND_ORDER_WAIT.cast_signed();

/// Whether an order the user asked for at `asked` is too old to go out at `now`: when either clock
/// says so. The wall clock counts a sleep, and the other one goes on when that is set back. One
/// from the future by the wall clock is too old as well, since it may have been set back in a
/// sleep.
pub(super) fn is_too_old(asked: AskedAt, now: AskedAt) -> bool {
    now.wall < asked.wall
        || now.wall.saturating_sub(asked.wall) > LONGEST_WAIT
        || now.steady.saturating_sub(asked.steady) > HAND_ORDER_WAIT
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
    /// Adds the host's node through which `broker`, on paper, gets the orders the user places by
    /// hand, and connects it. Returns the node, or the one the broker has already.
    /// [`order_by_hand`](Self::order_by_hand) shows it in use.
    ///
    /// Call it in the undo group in which the app adds the broker, so one undo takes back both, and
    /// once for a broker of a workspace saved before this existed. The broker owns the node, so
    /// removing or restoring one takes the other along. If another node owns the broker, that one
    /// owns this node too.
    ///
    /// Connecting the node makes the broker start over, as every edit of its wires does. No order
    /// by hand from before that reaches it again, since a broker never gets a reset's rows. A
    /// broker that keeps its account in the store goes on from there. One that keeps none, such as
    /// a backtest's, then no longer knows of them.
    ///
    /// # Errors
    ///
    /// [`HandOrderError::NoSuchBroker`], [`HandOrderError::TakesNone`] and [`HandOrderError::Live`]
    /// if the node takes no orders by hand on paper, [`HandOrderError::InputTaken`] if something
    /// else feeds its input, [`HandOrderError::OtherColumns`] if the input asks for a column the
    /// host doesn't write, and [`HandOrderError::FeedsOthers`] if the broker's node feeds more than
    /// it. The graph is then as it was.
    pub fn connect_hand_orders(&mut self, broker: NodeId) -> Result<NodeId, HandOrderError> {
        let input = hand_input(&self.graph, broker)?;
        match self.hand_orders.node_of(&self.graph, broker) {
            Err(HandOrderError::NotConnected) => {}
            connected => return connected.map(|(node, _)| node),
        }
        // Checked before anything is added, since nothing can be taken back with an undo limit of
        // 0.
        let inputs = self.graph.inputs(broker).unwrap_or_default();
        let needed = inputs.get(input.port);
        if needed.is_none_or(|needed| hand_orders_schema().satisfies(needed).is_err()) {
            return Err(HandOrderError::OtherColumns);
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
            // The owner is there, the input is free and the columns fit, so this doesn't happen.
            added.ok_or(HandOrderError::OtherColumns)
        })
    }

    /// Asks `broker` for what `order` says, in the user's name, and returns the request, whose
    /// state [`hand_order_state`](Self::hand_order_state) gives.
    ///
    /// The next [`step`](Self::step) sends it. It waits if an edit makes the broker start over in
    /// that step, since the order would be lost. A new order or a replacement waits at most 10
    /// seconds, and then isn't sent at all, nor if the broker or its prices were changed meanwhile.
    /// A cancel waits until it can go. The app has to step for that, as it does anyway.
    ///
    /// Only the app may call this, for something the user just did. On paper the host shows no
    /// screen, so the app shows what was done. The host doesn't know the market or the broker's
    /// bars: the broker still refuses what doesn't fit, such as a size below the smallest order or
    /// an order past its last bar, and says so in its [`hand_fills`](BrokerPorts::hand_fills).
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
    /// fn add_broker(
    ///     host: &mut Host,
    ///     bars: NodeId,
    ///     yours: YourDefaults<'_>,
    /// ) -> Result<NodeId, Box<dyn std::error::Error>> {
    ///     host.graph_mut().begin_group_with_label("Paper account");
    ///     let broker = host.add_node("broker.paper", Vec::new(), yours)?;
    ///     host.graph_mut().connect(bars.output(0), broker.input(0))?;
    ///     host.connect_hand_orders(broker)?;
    ///     host.graph_mut().end_group();
    ///     Ok(broker)
    /// }
    ///
    /// /// Buys one unit at the market. The broker has to have run, which takes a step or two.
    /// fn buy(
    ///     host: &mut Host,
    ///     broker: NodeId,
    /// ) -> Result<HandOrderRequest, Box<dyn std::error::Error>> {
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
    ///             let ColumnValues::I64(ids) = &answers.column("id")?.values else {
    ///                 return None;
    ///             };
    ///             // The order's stop and target have its time too, and ids of their own.
    ///             let is_it = |(&time, &id)| (time, id) == (name.time, name.id);
    ///             let row = orders.iter().zip(ids).rposition(is_it)?;
    ///             let ColumnValues::F64(filled) = &answers.column("quantity")?.values else {
    ///                 return None;
    ///             };
    ///             let ColumnValues::F64(left) = &answers.column("remaining")?.values else {
    ///                 return None;
    ///             };
    ///             let reason = answers.column("reason").filter(|reason| reason.is_valid(row));
    ///             let reason = match reason.map(|reason| &reason.values) {
    ///                 Some(ColumnValues::Str(words)) => words.get(row)?,
    ///                 _ => "ended",
    ///             };
    ///             match (*filled.get(row)?, *left.get(row)?) {
    ///                 // Refused, cancelled or expired, maybe after a part has filled. The app
    ///                 // has text of its own for each word, such as "no-cash".
    ///                 (0.0, 0.0) => format!("Over: {reason}"),
    ///                 (0.0, _) => "Resting".into(),
    ///                 (quantity, _) => format!("Filled {quantity}"),
    ///             }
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
    /// request waits, the order has no name yet, and
    /// [`withdraw_hand_order`](Self::withdraw_hand_order) takes it back. If it was to replace an
    /// order, that one still rests, so the app cancels it by its name. Once the request went out,
    /// [`HandOrder::Cancel`] reaches the order by its own name, and the order it replaces too while
    /// the broker hasn't answered. If the broker has refused the replacement, only the old order
    /// is left to cancel:
    ///
    /// ```no_run
    /// use achart_core::NodeId;
    /// use achart_desktop::{
    ///     HandOrder, HandOrderError, HandOrderRequest, HandOrderState, Host, OrderName,
    /// };
    ///
    /// enum Cancelled {
    ///     /// On its way. The state of this request says when it is done.
    ///     Asked(HandOrderRequest),
    ///     /// Nothing rests: it never went out, or it has ended.
    ///     NothingRests,
    ///     /// It may rest, so don't tell the user that it is cancelled. Either the broker's answer
    ///     /// was lost, or the host has forgotten the request.
    ///     NoAnswer,
    /// }
    ///
    /// /// Cancels what `order` asked for, and the order `replaces` if it was to replace one.
    /// ///
    /// /// `order` has to be the latest request about the order: after a change, the request for
    /// /// the change. An earlier one knows nothing of the order that rests now.
    /// fn cancel(
    ///     host: &mut Host,
    ///     broker: NodeId,
    ///     order: HandOrderRequest,
    ///     replaces: Option<OrderName>,
    /// ) -> Result<Cancelled, HandOrderError> {
    ///     host.withdraw_hand_order(order);
    ///     let state = host.hand_order_state(order);
    ///     let own = match state {
    ///         Some(
    ///             HandOrderState::Sent(name)
    ///             | HandOrderState::Answered(name)
    ///             | HandOrderState::Unknown(name),
    ///         ) => Some(name),
    ///         Some(_) => None,
    ///         None => return Ok(Cancelled::NoAnswer),
    ///     };
    ///     for name in own.into_iter().chain(replaces) {
    ///         match host.order_by_hand(broker, HandOrder::Cancel(name)) {
    ///             Err(HandOrderError::UnknownOrder) => {}
    ///             asked => return asked.map(Cancelled::Asked),
    ///         }
    ///     }
    ///     Ok(match state {
    ///         Some(HandOrderState::Unknown(_)) => Cancelled::NoAnswer,
    ///         _ => Cancelled::NothingRests,
    ///     })
    /// }
    /// # let _ = cancel;
    /// ```
    ///
    /// The host remembers only the latest requests, and an order can rest for longer than that. So
    /// the app keeps the name of each order it wants to cancel later, or takes it from
    /// [`open_orders`](BrokerPorts::open_orders), which lists all that rest.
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
    ///   [`HandOrderError::FeedsOthers`], [`HandOrderError::NotReady`] until the broker has run,
    ///   and [`HandOrderError::TooManyWaiting`].
    /// - The numbers: [`HandOrderError::NotANumber`], [`HandOrderError::NoSize`],
    ///   [`HandOrderError::WrongSide`], [`HandOrderError::StopLossOnClosing`] and
    ///   [`HandOrderError::TargetOnClosing`].
    /// - The order to replace or cancel: [`HandOrderError::UnknownOrder`] if it has ended or never
    ///   was, and [`HandOrderError::StrategyOrder`] to replace a strategy's.
    /// - A close: [`HandOrderError::NothingHeld`], [`HandOrderError::PositionUnsure`] and
    ///   [`HandOrderError::PositionNotTold`].
    /// - A stop: this neither cancels one nor replaces it by an order that protects the position
    ///   less, as one that is smaller or ends sooner ([`HandOrderError::CancelsStop`],
    ///   [`HandOrderError::ReplacesStop`]), since the user has to be asked first. After that,
    ///   [`remove_stop`](Self::remove_stop) cancels it. An order counts
    ///   as one if it has a stop price and closes, or trades against the position or an order that
    ///   may fill first: an earlier one that waits or has no answer yet, or a listed one at the
    ///   market. A cancel right after a replacement is refused if either order is a stop.
    pub fn order_by_hand(
        &mut self,
        broker: NodeId,
        order: HandOrder,
    ) -> Result<HandOrderRequest, HandOrderError> {
        self.request_by_hand(broker, order, Stops::Keep, RequestedBy::App)
    }

    /// Cancels the order `stop` at `broker` although it is a stop, which
    /// [`HandOrder::Cancel`] refuses. If it isn't one, this does the same as that, and no stop that
    /// may have taken its place goes with it.
    ///
    /// Only call this after the user chose Remove in a question that the app's own code drew, and
    /// never because a plugin says so. The host knows nothing of that question, so check right
    /// before that the stop is still as the question said. From then on the host sees to it: if the
    /// stop changes before the request goes out, it ends with [`HandOrderError::QuestionOver`]. For
    /// a panel's request, [`remove_asked_stop`](Self::remove_asked_stop) does both. A panel can
    /// choose where the question appears, so none of these rules may be left out (ADR 0105,
    /// "Cancelling, changing and closing"):
    ///
    /// - The question says that the position is left without a stop. One shows at a time.
    /// - Before it opens, the app ends what the user holds down with
    ///   [`end_presses`](Self::end_presses), and takes a [`press_mark`](Self::press_mark).
    /// - A press on Remove counts only if [`press_counts`](Self::press_counts) says so for that
    ///   mark, and if it starts and ends on the button, which is never where the pointer was. From
    ///   the keyboard it is ⌘ or Ctrl with Enter.
    /// - Keep has the focus, and is what Enter and Escape do.
    /// - It closes after a minute, and once the stop has changed or ended.
    ///
    /// If the broker can't take it within 10 seconds, it ends with [`HandOrderError::TooLate`],
    /// since the user said yes to what they saw. After either, look into
    /// [`open_orders`](BrokerPorts::open_orders) before you say that the stop is still there. If
    /// the order is no stop when you call this, the request is a plain cancel, and waits for as
    /// long as it takes.
    ///
    /// [`carry_out_panel_orders`](Self::carry_out_panel_orders) has an example.
    ///
    /// # Errors
    ///
    /// Those of [`order_by_hand`](Self::order_by_hand) for a cancel.
    pub fn remove_stop(
        &mut self,
        broker: NodeId,
        stop: OrderName,
    ) -> Result<HandOrderRequest, HandOrderError> {
        let cancel = HandOrder::Cancel(stop);
        self.request_by_hand(broker, cancel, Stops::Remove, RequestedBy::App)
    }

    /// Asks `broker` for `order` as [`order_by_hand`](Self::order_by_hand) says, in the name of the
    /// user who asked `by` the app or a panel, and does with a stop what `stops` says. The orders
    /// of the panels and those of the app don't take each other's places.
    pub(super) fn request_by_hand(
        &mut self,
        broker: NodeId,
        order: HandOrder,
        stops: Stops,
        by: RequestedBy,
    ) -> Result<HandOrderRequest, HandOrderError> {
        let (by_panel, asked) = by.panel_and_time(&self.hand_orders);
        let ports = BrokerPorts::of(&self.graph, broker)?;
        let hand_orders = &mut self.hand_orders;
        hand_orders.node_of(&self.graph, broker)?;
        let next = HandOrderRequest(hand_orders.next);
        let open = ports.open(&self.graph)?;
        let line = match order {
            HandOrder::Cancel(name) => hand_orders.line_of(broker, name, open)?,
            HandOrder::Place(_) | HandOrder::Replace { .. } | HandOrder::Close => Vec::new(),
        };
        let asks = Asked {
            broker,
            request: next,
            order,
            line: &line,
            stops,
            by_panel,
        };
        let stops = hand_orders.stops_taken(&self.graph, &ports, asks)?;
        // Only a cancel has a line.
        let replacements = hand_orders.waiting_replacements(broker, next, &line);
        let withdrawn: Vec<HandOrderRequest> = replacements.map(|(id, _)| id).collect();
        for id in withdrawn {
            self.withdraw_hand_order(id);
        }
        let origin = Origin::of(&self.graph, broker).ok_or(HandOrderError::NoSuchBroker)?;
        let hand_orders = &mut self.hand_orders;
        if matches!(order, HandOrder::Cancel(_)) {
            if let Some(same) = hand_orders.waiting_cancel(broker, order, stops) {
                if stops == Stops::Remove {
                    hand_orders.say_yes_again(&self.graph, same, asked);
                }
                return Ok(same);
            }
        } else if hand_orders.count_waiting(broker, by_panel) >= MAX_WAITING {
            return Err(HandOrderError::TooManyWaiting);
        }
        hand_orders.next += 1;
        hand_orders.requests.insert(
            next,
            Request {
                broker: Some(broker),
                order,
                state: HandOrderState::Waiting,
                origin,
                line,
                cancels: Vec::new(),
                closes_with: None,
                stops,
                by_panel,
                asked,
                facts: None,
                first_step: None,
            },
        );
        if stops == Stops::Remove {
            hand_orders.bind_to_stop(&self.graph, next);
        }
        Ok(next)
    }

    /// Takes back `request` if it still [waits](HandOrderState::Waiting), and returns whether it
    /// did. One that went out has a name, so [`HandOrder::Cancel`] reaches it, as
    /// [`order_by_hand`](Self::order_by_hand) shows.
    ///
    /// Of a replacement this takes back only the change, and the old order goes on resting.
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

    /// What became of `request`. `None` if the host has forgotten it: it remembers every request
    /// that waits, and the latest 256 others. Those a broker may still answer are forgotten last.
    #[must_use]
    pub fn hand_order_state(&self, request: HandOrderRequest) -> Option<HandOrderState> {
        Some(self.hand_orders.requests.get(&request)?.state)
    }

    /// Whether an order by hand went out to `broker` as it is set up now, and nobody knows what
    /// became of it ([`HandOrderState::Unknown`]). What the broker says it holds may then be about
    /// to change, so say so where the user closes a position. A cancel changes nothing that is
    /// held and doesn't count.
    ///
    /// It stays `true` until the broker mentions the order or the host forgets the request, as
    /// [`hand_order_state`](Self::hand_order_state) says.
    #[must_use]
    pub fn has_unknown_hand_order(&self, broker: NodeId) -> bool {
        let now = self.graph.description(broker);
        self.hand_orders.requests.values().any(|request| {
            request.broker == Some(broker)
                && matches!(request.state, HandOrderState::Unknown(_))
                && !matches!(request.order, HandOrder::Cancel(_))
                && now == Some(&request.origin.broker)
        })
    }

    /// The ports of `broker` for orders placed by hand, to read its answers and the orders that
    /// rest. The broker needs no node of the host's for this.
    ///
    /// # Errors
    ///
    /// [`HandOrderError::NoSuchBroker`], [`HandOrderError::TakesNone`] and [`HandOrderError::Live`]
    /// if the node takes no orders by hand on paper.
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
            self.hand_orders.hear(&self.graph, broker);
            // A broker that failed in this step starts over.
            self.note_unanswered(broker);
        }
    }

    /// Forgets the oldest requests that no longer wait. The panels have to have heard of them.
    pub(super) fn forget_hand_orders(&mut self) {
        self.hand_orders.forget_oldest();
    }

    /// Marks what went out to `broker` as unknown if it starts over before it has said anything.
    /// The rows come with a reset then, which its gate never passes.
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
            .and_then(|ports| Ok((ports, self.hand_orders.node_of(&self.graph, broker)?)));
        let waits = self.still_waiting(broker, now, ready.as_ref().err().copied());
        let Ok((ports, (node, outbox))) = ready else {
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
        // What goes out now can be answered by an output that stays as it is.
        self.hand_orders.heard.remove(&broker);
        let written = self.graph.output(node.output(0));
        let last = written.and_then(|rows| Some(*times(rows, "time")?.last()?));
        let mut last = last.max(outbox.started());
        for id in waits {
            let Some(goes) = self.may_still_go(broker, id, &ports) else {
                continue;
            };
            if let Some(request) = self.hand_orders.requests.get_mut(&id) {
                let (rows, name) = rows_of(request, &goes, now, last);
                for row in rows {
                    last = Some(row.time);
                    outbox.push(row);
                }
                request.state = HandOrderState::Sent(name);
                match goes {
                    Goes::Cancels { line, .. } => request.cancels = line,
                    Goes::Order(order) => request.closes_with = Some(order),
                }
            }
        }
        self.graph.wake(node);
    }

    /// Checks the waiting request `id` once more, since the broker may have changed since the app
    /// asked, and returns what [`HandOrders::check`] does if it goes out now. One that never will
    /// gets its last state. While the broker's orders can't be read, nothing is known, so it goes
    /// on waiting.
    fn may_still_go(
        &mut self,
        broker: NodeId,
        id: HandOrderRequest,
        ports: &BrokerPorts,
    ) -> Option<Goes> {
        let hand_orders = &mut self.hand_orders;
        let request = hand_orders.requests.get(&id)?;
        let order = request.order;
        let asked = Asked {
            broker,
            request: id,
            order,
            line: &request.line,
            stops: request.stops,
            by_panel: request.by_panel,
        };
        let is_as_asked = request.facts.as_ref().map_or(Ok(()), |facts| {
            let now = hand_orders.stop_facts(&self.graph, broker, order, id);
            match now {
                // The check says how one that has ended is reported.
                Err(HandOrderError::UnknownOrder) => Ok(()),
                Ok(now) if now == *facts => Ok(()),
                Ok(_) => Err(HandOrderError::QuestionOver),
                Err(error) => Err(error),
            }
        });
        let checked = is_as_asked.and_then(|()| hand_orders.check(&self.graph, ports, asked));
        let ended = match (checked, order) {
            (Ok(goes), _) => return Some(goes),
            (Err(HandOrderError::NotReady), _) => return None,
            (Err(HandOrderError::UnknownOrder), HandOrder::Cancel(name)) => {
                HandOrderState::AlreadyEnded(name)
            }
            (Err(error), _) => HandOrderState::NotSent(error),
        };
        hand_orders.requests.get_mut(&id)?.state = ended;
        None
    }

    /// The requests that still wait for `broker` in the step at `now`, oldest first. Ends the
    /// others: all of them if `problem` keeps the broker from getting orders at all, those that
    /// were meant for the broker as it was before an edit, and those that waited too long.
    fn still_waiting(
        &mut self,
        broker: NodeId,
        now: Timestamp,
        problem: Option<HandOrderError>,
    ) -> Vec<HandOrderRequest> {
        let clocks = self.hand_orders.now();
        let mut origin = None;
        let mut waits = Vec::new();
        for (&id, request) in &mut self.hand_orders.requests {
            if !request.waits_for(broker) {
                continue;
            }
            let origin = origin.get_or_insert_with(|| Origin::of(&self.graph, broker));
            request.first_step.get_or_insert(now);
            let ended = match problem {
                Some(HandOrderError::NoSuchBroker) => HandOrderError::BrokerGone,
                Some(problem) => problem,
                None if request.is_for_another(origin.as_ref()) => HandOrderError::BrokerChanged,
                None if request.is_late(now, clocks) => HandOrderError::TooLate,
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
    /// step after that. A broker whose last update failed does nothing until something wakes it.
    /// One that can't run, as while it has no bars, is woken again only now and then.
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

/// The rows for what `goes` out for `request`, dated after `last`, and the name of the order it is
/// about. A cancel has a row for each order it goes to.
///
/// An order has the time of the first step after the user asked for it. If the clock went back, it
/// is dated just after the row before it. A cancel uses up no name, so its row has the time of the
/// step.
fn rows_of(
    request: &Request,
    goes: &Goes,
    now: Timestamp,
    last: Option<Timestamp>,
) -> (Vec<HandOrderRow>, OrderName) {
    let after_last = last.map_or(i64::MIN, |last| last.0.saturating_add(1));
    let dated = |time: Timestamp| Timestamp(time.0.max(after_last));
    match goes {
        Goes::Order(order) => {
            let replaces = match request.order {
                HandOrder::Replace { order: old, .. } => Some(old),
                HandOrder::Place(_) | HandOrder::Cancel(_) | HandOrder::Close => None,
            };
            let time = dated(request.first_step.unwrap_or(now));
            let id = replaces.map_or(0, |old| old.id);
            let name = OrderName {
                strategy: false,
                time,
                id,
            };
            let does = HandOrderAct::Place {
                order: *order,
                replaces: replaces.map(|old| old.time),
            };
            (vec![HandOrderRow { time, id, does }], name)
        }
        Goes::Cancels { order, line } => {
            let times = (dated(now).0..).map(Timestamp);
            let row = |(time, name): (Timestamp, &OrderName)| HandOrderRow {
                time,
                id: name.id,
                does: HandOrderAct::Cancel {
                    placed: name.time,
                    strategy: name.strategy,
                },
            };
            (times.zip(line).map(row).collect(), *order)
        }
    }
}

#[cfg(test)]
mod strategy_switch_tests;
#[cfg(test)]
pub(super) mod tests;
