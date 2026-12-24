//! What panels request in the user's name, on its way to a broker, and what they hear of it
//! (ADR 0105, "Asking").
//!
//! The app connects a panel to a broker. What the panel then requests waits here until the app
//! takes it, which is also what carries it out, so no request goes out that the app hasn't heard
//! of. A request that would take away a stop goes to the app as a question for the user instead.
//!
//! Only the app calls these, as with the orders it places itself. A test looks for calls from
//! elsewhere in this crate.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::mem;
use std::rc::Rc;

use achart_abi::orders::{OrderNews, OrderRequest, not_sent};
use achart_core::{Graph, NodeDescription, NodeId};
use achart_draw::Rect;
use achart_host::{Grants, HAND_ORDER_WAIT, OrderReply, RefusedOrders, RequestedOrder};

use super::Host;
use super::hand_orders::{HandOrder, HandOrderError, HandOrderRequest, HandOrderState, Stops};

/// How many requests may wait for the app to take them, and how many questions may be open.
const MAX_WAITING: usize = 64;

/// What a panel requested, from [`Host::take_panel_orders`], and what the host did with it.
#[derive(Clone, Debug, PartialEq)]
pub struct PanelOrder {
    /// The panel's node.
    pub panel: NodeId,
    /// The id of the panel's plugin.
    pub plugin: String,
    /// The broker the panel is connected to.
    pub broker: NodeId,
    /// What it requested.
    pub request: OrderRequest,
    /// Where the plugin says the control is that the user pressed, in the panel's pixels. It may
    /// lie anywhere, so draw nothing by it, and go by
    /// [`Windows::panel_anchor`](crate::Windows::panel_anchor).
    pub anchor: Option<Rect>,
    /// What the host did with it.
    pub outcome: PanelOrderOutcome,
    /// Whether an earlier order by hand went out to this broker, and nobody knows what became of
    /// it ([`Host::has_unknown_hand_order`]). Say so beside a close: what the broker says it holds
    /// may be about to change.
    pub after_unknown: bool,
}

/// What the host did with a [`PanelOrder`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelOrderOutcome {
    /// It asked the broker, in the user's name. The next step sends it, and
    /// [`Host::hand_order_state`] says what becomes of it.
    Requested(HandOrderRequest),
    /// Nothing yet. It would cancel a stop, or replace one by an order that protects the position
    /// less, so the app asks the user, and gives the answer to [`Host::settle_stop`].
    AsksAboutStop(StopQuestion),
    /// It asked nothing of the broker, for this reason.
    NotSent(HandOrderError),
}

/// A question about a stop that a panel's request raised, for [`Host::settle_stop`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StopQuestion(u64);

/// How the question about a stop ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopAnswer {
    /// The user chose Remove.
    Remove,
    /// The user kept the stop.
    Keep,
    /// The question closed by itself, as when nobody answered or the stop has changed or ended.
    Closed,
}

/// Why a panel isn't connected to a broker, from [`Host::connect_panel_to_broker`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PanelConnectError {
    /// The node isn't a panel the graph holds.
    NotAPanel,
    /// The user hasn't granted the panel's plugin the `orders` permission.
    NoPermission,
    /// The broker can't get orders by hand.
    Broker(HandOrderError),
}

impl fmt::Display for PanelConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAPanel => f.write_str("the node isn't a panel of the graph"),
            Self::NoPermission => f.write_str("the plugin wasn't granted the orders permission"),
            Self::Broker(error) => write!(f, "the broker can't get the panel's orders: {error}"),
        }
    }
}

impl std::error::Error for PanelConnectError {}

/// A panel's connection to a broker, which the panel's instance holds.
#[derive(Clone, Debug)]
pub(super) struct Connection {
    /// Its own, so a request made with one connection never goes out by another.
    pub(super) number: u64,
    broker: NodeId,
    /// The broker as it was. After an edit, the node may trade another account or market.
    described: Rc<NodeDescription>,
}

impl Connection {
    /// Whether the broker is as it was.
    pub(super) fn holds(&self, graph: &Graph) -> bool {
        graph.description(self.broker) == Some(&*self.described)
    }

    /// Why what was requested with it isn't sent, now that it ended.
    fn ended(&self, graph: &Graph) -> HandOrderError {
        if self.holds(graph) {
            HandOrderError::Disconnected
        } else {
            HandOrderError::BrokerChanged
        }
    }
}

/// What the host keeps of the panels' requests.
#[derive(Debug, Default)]
pub(super) struct PanelRequests {
    /// The number of the next connection. It only goes up, also when a panel is disconnected or
    /// another workspace opens.
    next_connection: u64,
    next_question: u64,
    /// What the app hasn't taken yet, with the wall clock's time when it came.
    arrived: VecDeque<(Asked, i64)>,
    followed: Vec<Followed>,
    questions: BTreeMap<StopQuestion, Asked>,
    /// Questions that came up after the app took the request, for its next take.
    late_questions: Vec<PanelOrder>,
}

/// A panel's request, and where it hears of it.
#[derive(Debug)]
struct Asked {
    panel: NodeId,
    plugin: String,
    connection: Connection,
    request: OrderRequest,
    anchor: Option<Rect>,
    reply: OrderReply,
}

/// A request the host has made of the broker for a panel.
#[derive(Debug)]
struct Followed {
    asked: Asked,
    order: HandOrderRequest,
    /// What the panel has heard of it.
    told: HandOrderState,
}

impl Asked {
    /// What the app hears of it.
    fn order(&self, outcome: PanelOrderOutcome, after_unknown: bool) -> PanelOrder {
        PanelOrder {
            panel: self.panel,
            plugin: self.plugin.clone(),
            broker: self.connection.broker,
            request: self.request,
            anchor: self.anchor,
            outcome,
            after_unknown,
        }
    }

    fn not_sent(&self, error: HandOrderError) {
        self.reply.tell(OrderNews::NotSent(word_for(error).into()));
    }
}

impl PanelRequests {
    /// Goes on with another graph, whose nodes may have the ids of the old one's.
    pub(super) fn start_graph(&mut self) {
        self.arrived.clear();
        self.followed.clear();
        self.questions.clear();
        self.late_questions.clear();
    }

    /// Takes in what the panel `panel` of the plugin `plugin` requested with `connection`.
    pub(super) fn arrive(
        &mut self,
        (panel, plugin): (NodeId, &str),
        connection: &Connection,
        requested: Vec<RequestedOrder>,
        now: i64,
    ) {
        for requested in requested {
            let asked = Asked {
                panel,
                plugin: plugin.to_owned(),
                connection: connection.clone(),
                request: requested.request,
                anchor: requested.anchor,
                reply: requested.reply,
            };
            if self.arrived.len() < MAX_WAITING {
                self.arrived.push_back((asked, now));
            } else {
                asked.not_sent(HandOrderError::TooManyWaiting);
            }
        }
    }

    /// Opens the question whether `asked` may take the stop away.
    fn ask(&mut self, asked: Asked) -> PanelOrderOutcome {
        if self.questions.len() >= MAX_WAITING {
            asked.not_sent(HandOrderError::TooManyWaiting);
            return PanelOrderOutcome::NotSent(HandOrderError::TooManyWaiting);
        }
        let question = StopQuestion(self.next_question);
        self.next_question += 1;
        asked.reply.tell(OrderNews::Asking);
        self.questions.insert(question, asked);
        PanelOrderOutcome::AsksAboutStop(question)
    }
}

impl Host {
    /// Connects the panel `panel` to `broker`, so that what the user presses in it can order there
    /// (ADR 0105), or to none. Returns whether that changed anything. The windows then have to draw
    /// again, since the panel may show whether it can order.
    ///
    /// Only the app calls this, for a choice the user made in the app's own controls and never
    /// because a plugin says so. A panel isn't connected at first. It has one broker at most, and
    /// one broker can have many panels.
    ///
    /// The connection is no edit of the graph: it makes no undo step, isn't saved with the
    /// workspace, and the panel doesn't start over. So the app remembers the user's choice itself,
    /// and calls this for each panel in
    /// [`before_step`](crate::MultiWindowApp::before_step). That costs next to nothing, and the
    /// broker the panel has already changes nothing: a press goes on, and what waits stays. The app
    /// has to call it that often, since a connection ends by itself
    ///
    /// - when the panel's instance is built again, as after an undo, a restart, a reload, or a
    ///   change of its settings or permissions;
    /// - when the broker is removed or its settings change, which may give it another account or
    ///   market. Check that it is still the one the user chose;
    /// - when another workspace opens.
    ///
    /// Disconnect every panel when the app locks, and a panel whose requests the user blocks. Once
    /// a panel is disconnected or connected to another broker, no order it requested goes out any
    /// more: not what waits for the app, nor a new order, a change or a close that still waits for
    /// the broker. A cancel the broker was asked for goes on, since the user wanted the order gone.
    /// Open questions about a stop are over.
    ///
    /// # Errors
    ///
    /// The [`PanelConnectError`] that says why it can't be connected. It is then connected to no
    /// broker.
    pub fn connect_panel_to_broker(
        &mut self,
        panel: NodeId,
        broker: Option<NodeId>,
    ) -> Result<bool, PanelConnectError> {
        let linked = self.links.get_mut(&panel);
        let hosted = linked
            .filter(|linked| linked.is_alive())
            .and_then(|linked| linked.panel.as_mut())
            .ok_or(PanelConnectError::NotAPanel)?;
        let has = hosted.connection();
        if let (Some(has), Some(broker)) = (has, broker)
            && has.broker == broker
            && has.holds(&self.graph)
        {
            return Ok(false);
        }
        let mut changed = hosted.connect(None);
        let mut connected = Ok(());
        if let Some(broker) = broker {
            let loaded = self.plugins.get(hosted.plugin());
            let may_order = loaded.is_some_and(|loaded| {
                let grants = Grants::new(&loaded.manifest, &loaded.approved);
                grants.orders().is_some()
            });
            connected = if may_order {
                let takes = self.hand_orders.reach(&self.graph, broker);
                takes.map_err(PanelConnectError::Broker)
            } else {
                Err(PanelConnectError::NoPermission)
            };
            if connected.is_ok()
                && let Some(described) = self.graph.description(broker)
            {
                let number = self.panel_requests.next_connection;
                self.panel_requests.next_connection += 1;
                changed |= hosted.connect(Some(Connection {
                    number,
                    broker,
                    described: Rc::new(described.clone()),
                }));
            }
        }
        // Last, so what the old connection had is over before the app does anything else.
        self.end_panel_connections();
        connected.map(|()| changed)
    }

    /// The broker the panel `panel` is connected to, if it is to one.
    #[must_use]
    pub fn panel_broker(&self, panel: NodeId) -> Option<NodeId> {
        let connection = self.hosted(panel)?.connection()?;
        connection.holds(&self.graph).then_some(connection.broker)
    }

    /// Carries out what the panels have requested since the last call, oldest first, and returns
    /// what the host did with each request. The next [`step`](Self::step) sends the orders.
    ///
    /// Call it in [`delivered`](crate::MultiWindowApp::delivered), which runs after each input and
    /// each step: no request goes out before the app has taken it, and a step can bring a question,
    /// if an order became a stop while its cancel waited. One that waits for longer than 10 seconds
    /// isn't sent, except a cancel. For each, show the user what was done and which panel asked,
    /// with a control that disconnects the panel. Each one belongs to a press of the user's, but the
    /// plugin alone chose what it says.
    ///
    /// The panel hears by itself what becomes of its request.
    #[must_use = "the app has to show what was done, and ask about a stop"]
    pub fn take_panel_orders(&mut self) -> Vec<PanelOrder> {
        self.end_panel_connections();
        let requests = &mut self.panel_requests;
        let mut orders = mem::take(&mut requests.late_questions);
        orders.retain(|order| match order.outcome {
            PanelOrderOutcome::AsksAboutStop(question) => {
                requests.questions.contains_key(&question)
            }
            PanelOrderOutcome::Requested(_) | PanelOrderOutcome::NotSent(_) => true,
        });
        while let Some((asked, came)) = self.panel_requests.arrived.pop_front() {
            orders.push(self.carry_out(asked, came));
        }
        orders
    }

    /// Takes how many requests for an order the host has refused the panel `panel` since the last
    /// call, and why the latest, or `None` if it refused none.
    /// [`take_panel_orders`](Self::take_panel_orders) has none of them.
    ///
    /// After [`OrderRefusal::WindowNotInFront`](achart_host::OrderRefusal::WindowNotInFront), ask
    /// [`presses_in`](Self::presses_in) whether presses count in the panel's window at all, and
    /// tell the user if none does.
    #[must_use]
    pub fn take_refused_panel_orders(&mut self, panel: NodeId) -> Option<RefusedOrders> {
        self.hosted(panel)?.take_refused_orders()
    }

    /// Settles `question` with what the user said, and returns the request if the host now asks the
    /// broker for what the panel wanted.
    ///
    /// Only call it with [`StopAnswer::Remove`] after the user chose that in a question the app's
    /// own code drew, by the rules in [`remove_stop`](Self::remove_stop). Where it is drawn comes
    /// from [`Windows::panel_anchor`](crate::Windows::panel_anchor). The panel hears that the stop
    /// was kept, or that nobody answered, and never where the question was.
    ///
    /// # Errors
    ///
    /// [`HandOrderError::QuestionOver`] if it isn't [open](Self::is_stop_question_open), and for
    /// [`StopAnswer::Remove`] those of [`order_by_hand`](Self::order_by_hand). The stop is then
    /// still there, unless it had ended before.
    pub fn settle_stop(
        &mut self,
        question: StopQuestion,
        answer: StopAnswer,
    ) -> Result<Option<HandOrderRequest>, HandOrderError> {
        self.end_panel_connections();
        let open = self.panel_requests.questions.remove(&question);
        let asked = open.ok_or(HandOrderError::QuestionOver)?;
        let word = match answer {
            StopAnswer::Remove => {
                return match self.request_for_panel(&asked, Stops::Remove) {
                    Ok(order) => {
                        self.follow(asked, order);
                        Ok(Some(order))
                    }
                    Err(error) => {
                        asked.not_sent(error);
                        Err(error)
                    }
                };
            }
            StopAnswer::Keep => not_sent::KEPT,
            StopAnswer::Closed => not_sent::NOT_ANSWERED,
        };
        asked.reply.tell(OrderNews::NotSent(word.into()));
        Ok(None)
    }

    /// Whether `question` still wants an answer. It is over once it is
    /// [settled](Self::settle_stop) or the panel's connection to the broker has ended, so take its
    /// screen away then.
    #[must_use]
    pub fn is_stop_question_open(&self, question: StopQuestion) -> bool {
        let asked = self.panel_requests.questions.get(&question);
        asked.is_some_and(|asked| self.is_connected(asked))
    }

    /// Asks the broker for what `asked` wants, which came at `came`.
    fn carry_out(&mut self, asked: Asked, came: i64) -> PanelOrder {
        let after_unknown = self.has_unknown_hand_order(asked.connection.broker);
        let waited = self.hand_orders.wall().saturating_sub(came);
        let is_late = waited > i64::try_from(HAND_ORDER_WAIT).unwrap_or(i64::MAX);
        let requested = if !self.is_connected(&asked) {
            Err(asked.connection.ended(&self.graph))
        } else if is_late && !matches!(asked.request, OrderRequest::Cancel(_)) {
            Err(HandOrderError::TooLate)
        } else {
            self.request_for_panel(&asked, Stops::Keep)
        };
        match requested {
            Ok(order) => {
                // It waits for the broker only for as long as if the app had taken it at once.
                self.hand_orders.asked_at(order, came);
                let taken = asked.order(PanelOrderOutcome::Requested(order), after_unknown);
                self.follow(asked, order);
                taken
            }
            Err(HandOrderError::CancelsStop | HandOrderError::ReplacesStop) => {
                self.ask_about_stop(asked, after_unknown)
            }
            Err(error) => {
                asked.not_sent(error);
                asked.order(PanelOrderOutcome::NotSent(error), after_unknown)
            }
        }
    }

    fn ask_about_stop(&mut self, asked: Asked, after_unknown: bool) -> PanelOrder {
        // The outcome is known only once the question is kept.
        let mut order = asked.order(
            PanelOrderOutcome::NotSent(HandOrderError::TooManyWaiting),
            after_unknown,
        );
        order.outcome = self.panel_requests.ask(asked);
        order
    }

    fn request_for_panel(
        &mut self,
        asked: &Asked,
        stops: Stops,
    ) -> Result<HandOrderRequest, HandOrderError> {
        let order = match asked.request {
            OrderRequest::Place(order) => HandOrder::Place(order),
            OrderRequest::Replace { order, with } => HandOrder::Replace { order, with },
            OrderRequest::Cancel(order) => HandOrder::Cancel(order),
            OrderRequest::Close => HandOrder::Close,
        };
        self.request_by_hand(asked.connection.broker, order, stops)
    }

    /// Tells the panel of `asked` from now on what becomes of `order`.
    fn follow(&mut self, asked: Asked, order: HandOrderRequest) {
        self.panel_requests.followed.push(Followed {
            asked,
            order,
            told: HandOrderState::Waiting,
        });
    }

    /// Whether the panel of `asked` still has the connection it had then.
    fn is_connected(&self, asked: &Asked) -> bool {
        let connection = self
            .hosted(asked.panel)
            .and_then(|hosted| hosted.connection());
        connection.is_some_and(|connection| {
            connection.number == asked.connection.number && connection.holds(&self.graph)
        })
    }

    /// Ends the connections whose broker isn't what it was, and everything that was requested with
    /// a connection that has ended.
    pub(super) fn end_panel_connections(&mut self) {
        let mut live = BTreeSet::new();
        for linked in self.links.values_mut().filter(|linked| linked.is_alive()) {
            let Some(hosted) = &mut linked.panel else {
                continue;
            };
            match hosted.connection() {
                Some(connection) if connection.holds(&self.graph) => {
                    live.insert(connection.number);
                }
                Some(_) => {
                    hosted.connect(None);
                }
                None => {}
            }
        }
        let has_ended = |asked: &Asked| !live.contains(&asked.connection.number);
        let requests = &mut self.panel_requests;
        for followed in requests.followed.iter().filter(|one| has_ended(&one.asked)) {
            if !matches!(followed.asked.request, OrderRequest::Cancel(_)) {
                let why = followed.asked.connection.ended(&self.graph);
                self.hand_orders.end_waiting(followed.order, why);
            }
        }
        requests.questions.retain(|_, asked| {
            let is_over = has_ended(asked);
            if is_over {
                asked.not_sent(asked.connection.ended(&self.graph));
            }
            !is_over
        });
    }

    /// Tells the panels what became of their requests since the last call.
    pub(super) fn tell_panels(&mut self) {
        for mut followed in mem::take(&mut self.panel_requests.followed) {
            // Once the host has forgotten the request, nothing more comes of it.
            let Some(state) = self.hand_order_state(followed.order) else {
                continue;
            };
            if state == followed.told {
                self.panel_requests.followed.push(followed);
                continue;
            }
            let news = match state {
                HandOrderState::Waiting => continue,
                HandOrderState::Sent(name) => OrderNews::Sent(name),
                HandOrderState::Answered(name) => OrderNews::Answered(name),
                HandOrderState::Unknown(name) => OrderNews::Unknown(name),
                HandOrderState::AlreadyEnded(_) => OrderNews::AlreadyEnded,
                HandOrderState::Withdrawn => OrderNews::NotSent(not_sent::WITHDRAWN.into()),
                HandOrderState::NotSent(
                    HandOrderError::CancelsStop | HandOrderError::ReplacesStop,
                ) => {
                    // The order became a stop while the request waited for the broker.
                    if !self.is_connected(&followed.asked) {
                        let why = followed.asked.connection.ended(&self.graph);
                        followed.asked.not_sent(why);
                        continue;
                    }
                    let broker = followed.asked.connection.broker;
                    let after_unknown = self.has_unknown_hand_order(broker);
                    let order = self.ask_about_stop(followed.asked, after_unknown);
                    self.panel_requests.late_questions.push(order);
                    continue;
                }
                HandOrderState::NotSent(error) => OrderNews::NotSent(word_for(error).into()),
            };
            let is_last = news.is_last();
            followed.asked.reply.tell(news);
            let _woke = self.graph.wake(followed.asked.panel);
            followed.told = state;
            if !is_last {
                self.panel_requests.followed.push(followed);
            }
        }
    }
}

/// The word a panel hears for `error`.
fn word_for(error: HandOrderError) -> &'static str {
    match error {
        HandOrderError::Disconnected => not_sent::NOT_CONNECTED,
        HandOrderError::NoSuchBroker
        | HandOrderError::BrokerGone
        | HandOrderError::BrokerChanged => not_sent::BROKER_CHANGED,
        HandOrderError::TakesNone
        | HandOrderError::Live
        | HandOrderError::InputTaken
        | HandOrderError::OtherColumns
        | HandOrderError::NotConnected
        | HandOrderError::FeedsOthers
        | HandOrderError::NotReady => not_sent::NOT_READY,
        HandOrderError::NotANumber
        | HandOrderError::NoSize
        | HandOrderError::WrongSide
        | HandOrderError::StopLossOnClosing
        | HandOrderError::TargetOnClosing => not_sent::INVALID,
        HandOrderError::UnknownOrder => not_sent::NO_SUCH_ORDER,
        HandOrderError::StrategyOrder => not_sent::STRATEGY,
        HandOrderError::NothingHeld => not_sent::NOTHING_HELD,
        HandOrderError::PositionUnsure | HandOrderError::PositionNotTold => not_sent::UNSURE,
        HandOrderError::TooManyWaiting => not_sent::TOO_MANY,
        HandOrderError::TooLate => not_sent::LATE,
        // The host asks about a stop instead, and settles a question only once.
        HandOrderError::CancelsStop
        | HandOrderError::ReplacesStop
        | HandOrderError::QuestionOver => not_sent::NOT_ANSWERED,
    }
}

#[cfg(test)]
mod tests;
