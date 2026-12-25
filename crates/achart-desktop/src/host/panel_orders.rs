//! What panels request in the user's name, on its way to a broker, and what they hear of it
//! (ADR 0105, "Asking").
//!
//! The user chooses a broker for a panel, and the app connects the two (`choice`). From then on a
//! request goes this way:
//!
//! 1. The user presses in the panel, and the plugin requests an order while it handles the press.
//!    `achart-host` lets one through for each press ([`Host::panel_input`]).
//! 2. It waits in [`PanelRequests`] until the app carries it out
//!    ([`Host::carry_out_panel_orders`]), so nothing goes out that the app hasn't heard of. If the
//!    app doesn't within 10 seconds, or the connection ends first, the request ends here.
//! 3. It becomes an order by hand like one of the app's own (`hand_orders`), and waits for the next
//!    step in which the broker can take it. If it would take a stop away, it becomes a question for
//!    the user first, and goes on with [`Host::remove_asked_stop`].
//! 4. [`Host::step`] sends it, and tells the panel with each step what became of it, until the last
//!    news.
//!
//! Only the app calls the functions that connect, carry out and answer, as with the orders it
//! places itself. A test looks for calls from elsewhere in this crate.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::mem;
use std::sync::atomic::{AtomicU64, Ordering};

use achart_abi::orders::{OrderName, OrderNews, OrderRequest, not_sent};
use achart_core::NodeId;
use achart_draw::Rect;
use achart_host::{LogLevel, OrderReply, RefusedOrders, RequestedOrder};

use super::Host;
use super::hand_orders::{
    AskedAt, HandOrder, HandOrderError, HandOrderRequest, HandOrderState, RequestedBy, StopFacts,
    Stops, is_too_old,
};

mod choice;

pub(super) use choice::Connection;
pub use choice::{BrokerChoice, PanelConnectError};

/// How many orders of one panel may wait for a broker, so that a panel can't take the places of the
/// others.
const MAX_OF_PANEL: usize = 8;
/// How many requests may wait for the app to take them, and how many questions may be open.
const MAX_WAITING: usize = 64;

/// What a panel requested, from [`Host::carry_out_panel_orders`], and what the host did with it.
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
    /// less, so the app asks the user, and gives the answer to [`Host::remove_asked_stop`] or
    /// [`Host::keep_asked_stop`]. It may be a question that is open already.
    AsksAboutStop(StopQuestion),
    /// It asked nothing of the broker, for this reason.
    NotSent(HandOrderError),
}

/// A question about a stop that a panel's request raised. [`Host::carry_out_panel_orders`] shows
/// how the app asks it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StopQuestion {
    host: HostNumber,
    number: u64,
}

/// Why a stop stays, for [`Host::keep_asked_stop`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopKept {
    /// The user chose Keep.
    ByUser,
    /// The question closed by itself, as when nobody answered.
    NotAnswered,
}

/// The number of a host, which no other in the process has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct HostNumber(u64);

impl Default for HostNumber {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// What the host keeps of the panels' requests.
#[derive(Debug, Default)]
pub(super) struct PanelRequests {
    host: HostNumber,
    /// The number of the next connection. It only goes up, also when a panel is disconnected or
    /// another workspace opens.
    next_connection: u64,
    next_question: u64,
    /// What the app hasn't carried out yet, with when it came.
    arrived: VecDeque<(Asked, AskedAt)>,
    followed: Vec<Followed>,
    questions: BTreeMap<StopQuestion, OpenQuestion>,
    /// Questions that came up after the app carried the request out, for its next call.
    late_questions: Vec<PanelOrder>,
    /// The connections whose panel's log says that the app doesn't take the requests.
    logged: BTreeSet<u64>,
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

/// A question about a stop that wants an answer.
#[derive(Debug)]
struct OpenQuestion {
    /// Those who asked for the same. The answer goes to all of them.
    asked: Vec<Asked>,
    request: OrderRequest,
    broker: NodeId,
    /// The stop as it was when the question opened. The user's answer is about that.
    facts: StopFacts,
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

    /// Whether it came at `came` and is too old to be sent at `now`. A cancel never is.
    fn is_late(&self, came: AskedAt, now: AskedAt) -> bool {
        !matches!(self.request, OrderRequest::Cancel(_)) && is_too_old(came, now)
    }

    fn not_sent(&self, error: HandOrderError) {
        self.reply.tell(OrderNews::NotSent(word_for(error).into()));
    }
}

impl PanelRequests {
    /// The number for another connection.
    fn number_connection(&mut self) -> u64 {
        let number = self.next_connection;
        self.next_connection += 1;
        number
    }

    /// Takes in what the panel `panel` of the plugin `plugin` requested with `connection`, and
    /// returns how many of the requests it refused because too many wait.
    #[must_use]
    pub(super) fn arrive(
        &mut self,
        (panel, plugin): (NodeId, &str),
        connection: &Connection,
        requested: Vec<RequestedOrder>,
        now: AskedAt,
    ) -> u64 {
        let mut refused = 0;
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
                refused += 1;
            }
        }
        refused
    }

    /// How many new orders, changes and closes of `panel` wait for a broker.
    fn waiting_of(&self, panel: NodeId) -> usize {
        let waits = |one: &&Followed| {
            one.asked.panel == panel
                && one.told == HandOrderState::Waiting
                && !matches!(one.asked.request, OrderRequest::Cancel(_))
        };
        self.followed.iter().filter(waits).count()
    }

    /// Opens the question whether `asked` may take the stop of `facts` away, or lets `asked` join
    /// the one that is open about the same.
    fn ask(&mut self, asked: Asked, facts: StopFacts) -> PanelOrderOutcome {
        let broker = asked.connection.broker;
        let is_same = |open: &OpenQuestion| {
            open.broker == broker && open.request == asked.request && open.facts == facts
        };
        // Another question that is about the same order, or that this panel asked for.
        let is_taken = self.questions.values().any(|open| {
            let of_panel = open.asked.iter().any(|other| other.panel == asked.panel);
            let of_order = open.broker == broker && names(open.request) == names(asked.request);
            !is_same(open) && (of_panel || of_order)
        });
        let same = self.questions.iter_mut().find(|(_, open)| is_same(open));
        if let (Some((&question, open)), false) = (same, is_taken) {
            asked.reply.tell(OrderNews::Asking);
            open.asked.push(asked);
            return PanelOrderOutcome::AsksAboutStop(question);
        }
        if is_taken || self.questions.len() >= MAX_WAITING {
            asked.not_sent(HandOrderError::TooManyWaiting);
            return PanelOrderOutcome::NotSent(HandOrderError::TooManyWaiting);
        }
        let question = StopQuestion {
            host: self.host,
            number: self.next_question,
        };
        self.next_question += 1;
        asked.reply.tell(OrderNews::Asking);
        let open = OpenQuestion {
            request: asked.request,
            broker,
            asked: vec![asked],
            facts,
        };
        self.questions.insert(question, open);
        PanelOrderOutcome::AsksAboutStop(question)
    }
}

/// The resting order that `request` is about.
fn names(request: OrderRequest) -> Option<OrderName> {
    match request {
        OrderRequest::Cancel(order) | OrderRequest::Replace { order, .. } => Some(order),
        OrderRequest::Place(_) | OrderRequest::Close => None,
    }
}

/// `request` as the app would ask for it.
fn by_hand(request: OrderRequest) -> HandOrder {
    match request {
        OrderRequest::Place(order) => HandOrder::Place(order),
        OrderRequest::Replace { order, with } => HandOrder::Replace { order, with },
        OrderRequest::Cancel(order) => HandOrder::Cancel(order),
        OrderRequest::Close => HandOrder::Close,
    }
}

impl Host {
    /// Carries out what the panels have requested since the last call, oldest first, and returns
    /// what the host did with each request. The next [`step`](Self::step) sends the orders.
    ///
    /// Call it in [`delivered`](crate::MultiWindowApp::delivered), which runs after each input and
    /// each step: no request goes out before this, and a step can bring a question, if an order
    /// became a stop while its cancel waited. For each, show the user what was done and which panel
    /// asked, with a control that disconnects the panel. Each one belongs to a press of the user's,
    /// but the plugin alone chose what it says. The panel hears by itself what becomes of it.
    ///
    /// A request that waits here for longer than 10 seconds isn't sent, except a cancel. If the app
    /// never calls this, a step ends it, and the plugin's log says so. What a panel requested with
    /// a connection that has ended isn't among these any more.
    ///
    /// # Questions about a stop
    ///
    /// For [`PanelOrderOutcome::AsksAboutStop`] the app asks the user whether the stop may go, by
    /// the rules of [`remove_stop`](Self::remove_stop), and shows one question at a time. If
    /// another comes while one is on the screen, it waits its turn. The minute after which one
    /// closes counts from when it shows. The same question can come more than once, when the user
    /// asks again or in another panel: it is still one, and its answer goes to all who asked.
    ///
    /// ```
    /// use std::time::Duration;
    ///
    /// use achart_core::NodeId;
    /// use achart_desktop::{
    ///     BrokerChoice, Host, OrderRequest, PanelAnchor, PanelOrder, PanelOrderOutcome, PressMark,
    ///     StopKept, StopQuestion, Windows,
    /// };
    ///
    /// struct Trading {
    ///     /// What the user chose, one for each panel. The app locks by clearing it.
    ///     chosen: Vec<BrokerChoice>,
    ///     question: Option<Question>,
    ///     /// Those that wait until the first is answered.
    ///     later: Vec<PanelOrder>,
    /// }
    ///
    /// /// A question on the screen.
    /// struct Question {
    ///     id: StopQuestion,
    ///     /// Where the panel was when it opened. It stays there, whatever the panel does.
    ///     at: PanelAnchor,
    ///     /// From when it opened. Take another when it moves or says something new.
    ///     mark: PressMark,
    ///     opened: Duration,
    /// }
    ///
    /// /// What the app's own code says that the user did with the question on the screen. The
    /// /// buttons and keys follow the rules of `remove_stop`.
    /// enum Answer {
    ///     Remove,
    ///     Keep,
    /// }
    ///
    /// impl Trading {
    ///     /// The user picked a broker for a panel, in a menu of the app's own.
    ///     fn picked(&mut self, host: &Host, panel: NodeId, broker: NodeId) {
    ///         self.chosen.retain(|choice| choice.panel() != panel);
    ///         match host.choose_broker(panel, broker) {
    ///             Ok(choice) => self.chosen.push(choice),
    ///             Err(error) => show(&error.to_string()),
    ///         }
    ///     }
    ///
    ///     /// In `before_step`. `now` is a clock that never goes back.
    ///     fn before_step(&mut self, host: &mut Host, windows: &Windows, now: Duration) {
    ///         // After `Graph::connect_view`, if the app chooses what the panel shows.
    ///         self.chosen.retain(|choice| match host.connect_panel_to_broker(choice) {
    ///             Ok(_) => true,
    ///             // The user has to choose again.
    ///             Err(error) => {
    ///                 show(&error.to_string());
    ///                 false
    ///             }
    ///         });
    ///         if let Some(asked) = &self.question {
    ///             let is_old = now.saturating_sub(asked.opened) > Duration::from_secs(60);
    ///             if is_old {
    ///                 let _ = host.keep_asked_stop(asked.id, StopKept::NotAnswered);
    ///             }
    ///             // Also once the stop has changed or ended.
    ///             if !host.is_stop_question_open(asked.id) {
    ///                 self.question = None;
    ///             }
    ///         }
    ///         self.ask_next(host, windows, now);
    ///     }
    ///
    ///     /// In `delivered`, after each input and each step.
    ///     fn delivered(&mut self, host: &mut Host, windows: &Windows, now: Duration) {
    ///         for order in host.carry_out_panel_orders() {
    ///             match order.outcome {
    ///                 PanelOrderOutcome::Requested(_) => show(match order.request {
    ///                     OrderRequest::Place(_) => "The panel places an order",
    ///                     OrderRequest::Replace { .. } => "The panel changes an order",
    ///                     OrderRequest::Cancel(_) => "The panel cancels an order",
    ///                     OrderRequest::Close => "The panel closes the position",
    ///                 }),
    ///                 PanelOrderOutcome::NotSent(why) => show(&why.to_string()),
    ///                 PanelOrderOutcome::AsksAboutStop(_) => self.later.push(order),
    ///             }
    ///         }
    ///         self.ask_next(host, windows, now);
    ///     }
    ///
    ///     fn ask_next(&mut self, host: &mut Host, windows: &Windows, now: Duration) {
    ///         while self.question.is_none() && !self.later.is_empty() {
    ///             let order = self.later.remove(0);
    ///             let PanelOrderOutcome::AsksAboutStop(id) = order.outcome else {
    ///                 continue;
    ///             };
    ///             let Some(at) = windows.panel_anchor(&order) else {
    ///                 // No window shows this panel any more. Another one may have asked the same.
    ///                 if !self.later.iter().any(|other| other.outcome == order.outcome) {
    ///                     let _ = host.keep_asked_stop(id, StopKept::NotAnswered);
    ///                 }
    ///                 continue;
    ///             };
    ///             if host.is_stop_question_open(id) {
    ///                 // Nothing the user holds down now is meant for the question.
    ///                 host.end_presses();
    ///                 let mark = host.press_mark();
    ///                 self.question = Some(Question { id, at, mark, opened: now });
    ///             }
    ///         }
    ///     }
    ///
    ///     /// In `input`, while a question shows.
    ///     fn answered(&mut self, host: &mut Host, answer: Answer) {
    ///         let Some(asked) = &self.question else {
    ///             return;
    ///         };
    ///         match answer {
    ///             // The user pressed too soon to have read it, so it stays.
    ///             Answer::Remove if !host.press_counts(asked.mark) => return,
    ///             Answer::Remove => {
    ///                 if let Err(why) = host.remove_asked_stop(asked.id) {
    ///                     show(&why.to_string());
    ///                     if host.is_stop_question_open(asked.id) {
    ///                         // The broker is starting, so the user can press again in a moment.
    ///                         return;
    ///                     }
    ///                 }
    ///             }
    ///             Answer::Keep => {
    ///                 let _ = host.keep_asked_stop(asked.id, StopKept::ByUser);
    ///             }
    ///         }
    ///         self.question = None;
    ///     }
    /// }
    ///
    /// fn show(text: &str) {
    ///     println!("{text}");
    /// }
    /// # let _ = (Trading::picked, Trading::before_step, Trading::delivered, Trading::answered);
    /// # let _ = |asked: Question| asked.at;
    /// # let _ = [Answer::Remove, Answer::Keep];
    /// ```
    #[must_use = "the app has to show what was done, and ask about a stop"]
    pub fn carry_out_panel_orders(&mut self) -> Vec<PanelOrder> {
        self.end_panel_requests();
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
    /// [`carry_out_panel_orders`](Self::carry_out_panel_orders) has none of them.
    ///
    /// After [`OrderRefusal::WindowNotInFront`](achart_host::OrderRefusal::WindowNotInFront), ask
    /// [`presses_in`](Self::presses_in) whether presses count in the panel's window at all, and
    /// tell the user if none does.
    #[must_use]
    pub fn take_refused_panel_orders(&mut self, panel: NodeId) -> Option<RefusedOrders> {
        self.hosted_mut(panel)?.take_refused_orders()
    }

    /// Carries out the request that `question` is about, which takes the stop away: it cancels the
    /// stop, or replaces it by the order the panel asked for, in one step. Every panel that asked
    /// hears what becomes of it.
    ///
    /// Only call this after the user chose Remove in a question that the app's own code drew, by
    /// the rules of [`remove_stop`](Self::remove_stop), and never because a plugin says so.
    /// [`carry_out_panel_orders`](Self::carry_out_panel_orders) shows the way there.
    ///
    /// # Errors
    ///
    /// The stop is then still there, unless it had ended before.
    ///
    /// - [`HandOrderError::NotReady`] while the broker starts and has said nothing yet. The
    ///   question is still open, so the user can answer again once it has.
    /// - [`HandOrderError::QuestionOver`] if it isn't [open](Self::is_stop_question_open) any more.
    /// - Those of [`order_by_hand`](Self::order_by_hand), and the question is over.
    ///
    /// The request goes out in the next step in which the broker can take it, and only while the
    /// stop is as it was in the question. Otherwise it ends with [`HandOrderError::QuestionOver`],
    /// and after 10 seconds with [`HandOrderError::TooLate`]. Look into
    /// [`open_orders`](crate::BrokerPorts::open_orders) then before you say that the stop is still
    /// there. If it had ended, a cancel ends as [`HandOrderState::AlreadyEnded`] and a change with
    /// [`HandOrderError::UnknownOrder`].
    pub fn remove_asked_stop(
        &mut self,
        question: StopQuestion,
    ) -> Result<HandOrderRequest, HandOrderError> {
        self.end_panel_requests();
        let open = self.panel_requests.questions.get(&question);
        let open = open.ok_or(HandOrderError::QuestionOver)?;
        if self.facts_now(open) == Err(HandOrderError::NotReady) {
            return Err(HandOrderError::NotReady);
        }
        let open = self.close_question(question)?;
        let now = self.hand_orders.now();
        let order = by_hand(open.request);
        let by = RequestedBy::Panel { asked: now };
        let requested = self.request_by_hand(open.broker, order, Stops::Remove, by);
        for asked in open.asked {
            match requested {
                Ok(order) => self.follow(asked, order),
                Err(error) => asked.not_sent(error),
            }
        }
        requested
    }

    /// Ends `question` and leaves the stop as it is. Every panel that asked hears that it was kept,
    /// or that nobody answered, as `kept` says.
    ///
    /// # Errors
    ///
    /// [`HandOrderError::QuestionOver`] if it isn't [open](Self::is_stop_question_open) any more.
    pub fn keep_asked_stop(
        &mut self,
        question: StopQuestion,
        kept: StopKept,
    ) -> Result<(), HandOrderError> {
        let open = self.close_question(question)?;
        let word = match kept {
            StopKept::ByUser => not_sent::KEPT,
            StopKept::NotAnswered => not_sent::NOT_ANSWERED,
        };
        for asked in open.asked {
            asked.reply.tell(OrderNews::NotSent(word.into()));
        }
        Ok(())
    }

    /// Whether `question` still wants an answer. Take it off the screen once it doesn't. It is over
    ///
    /// - when it was answered;
    /// - when the stop has changed or ended, or for a change of the stop, when so much more or less
    ///   is held that another size would protect it. The user was asked about something else then;
    /// - when no panel that asked is still connected to the broker.
    #[must_use]
    pub fn is_stop_question_open(&self, question: StopQuestion) -> bool {
        let open = self.panel_requests.questions.get(&question);
        open.is_some_and(|open| {
            self.is_as_asked(open) && open.asked.iter().any(|asked| self.is_connected(asked))
        })
    }

    /// Takes `question` out if it is still open.
    fn close_question(&mut self, question: StopQuestion) -> Result<OpenQuestion, HandOrderError> {
        self.end_panel_requests();
        let open = self.panel_requests.questions.remove(&question);
        open.ok_or(HandOrderError::QuestionOver)
    }

    /// Whether the stop that `open` is about is as it was when the question opened. While the
    /// broker says nothing, as when it starts over, nobody knows, so the question stays.
    fn is_as_asked(&self, open: &OpenQuestion) -> bool {
        match self.facts_now(open) {
            Ok(facts) => facts == open.facts,
            Err(error) => error == HandOrderError::NotReady,
        }
    }

    /// The stop that `open` is about, as it is now.
    fn facts_now(&self, open: &OpenQuestion) -> Result<StopFacts, HandOrderError> {
        self.stop_facts(open.broker, open.request)
    }

    /// The stop that `request` would take away at `broker`, as it is now.
    fn stop_facts(
        &self,
        broker: NodeId,
        request: OrderRequest,
    ) -> Result<StopFacts, HandOrderError> {
        let hand_orders = &self.hand_orders;
        let next = hand_orders.next_request();
        hand_orders.stop_facts(&self.graph, broker, by_hand(request), next)
    }

    /// Asks the broker for what `asked` wants, which came at `came`.
    fn carry_out(&mut self, asked: Asked, came: AskedAt) -> PanelOrder {
        let broker = asked.connection.broker;
        let after_unknown = self.has_unknown_hand_order(broker);
        let is_cancel = matches!(asked.request, OrderRequest::Cancel(_));
        let requested = if asked.is_late(came, self.hand_orders.now()) {
            Err(HandOrderError::TooLate)
        } else if !is_cancel && self.panel_requests.waiting_of(asked.panel) >= MAX_OF_PANEL {
            Err(HandOrderError::TooManyWaiting)
        } else {
            // It waits for the broker only for as long as if the app had been there at once.
            let by = RequestedBy::Panel { asked: came };
            self.request_by_hand(broker, by_hand(asked.request), Stops::Keep, by)
        };
        match requested {
            Ok(order) => {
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
        let order = |outcome| asked.order(outcome, after_unknown);
        match self.stop_facts(asked.connection.broker, asked.request) {
            Ok(facts) => {
                // The outcome is known only once the question is kept.
                let mut order = order(PanelOrderOutcome::NotSent(HandOrderError::TooManyWaiting));
                order.outcome = self.panel_requests.ask(asked, facts);
                order
            }
            Err(error) => {
                asked.not_sent(error);
                order(PanelOrderOutcome::NotSent(error))
            }
        }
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

    /// Ends the connections whose broker or panel's wires aren't what they were, everything that
    /// was requested with a connection that has ended, and the questions about a stop that has
    /// changed.
    pub(super) fn end_panel_requests(&mut self) {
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
        let graph = &self.graph;
        let stays = |asked: &Asked| {
            let is_live = live.contains(&asked.connection.number);
            if !is_live {
                asked.not_sent(asked.connection.ended(graph));
            }
            is_live
        };
        let requests = &mut self.panel_requests;
        requests.arrived.retain(|(asked, _)| stays(asked));
        for open in requests.questions.values_mut() {
            open.asked.retain(stays);
        }
        // An order that waits goes on for the panels that also asked for it and are still there.
        let is_live = |one: &Followed| live.contains(&one.asked.connection.number);
        let wanted = requests.followed.iter().filter(|one| is_live(one));
        let wanted: BTreeSet<HandOrderRequest> = wanted.map(|one| one.order).collect();
        let hand_orders = &mut self.hand_orders;
        requests.followed.retain(|one| {
            let ends = !is_live(one)
                && one.told == HandOrderState::Waiting
                && !matches!(one.asked.request, OrderRequest::Cancel(_));
            if ends {
                let why = one.asked.connection.ended(graph);
                one.asked.not_sent(why);
                if !wanted.contains(&one.order) {
                    hand_orders.end_waiting(one.order, why);
                }
            }
            !ends
        });
        for (question, open) in mem::take(&mut self.panel_requests.questions) {
            if self.is_as_asked(&open) {
                if !open.asked.is_empty() {
                    self.panel_requests.questions.insert(question, open);
                }
            } else {
                for asked in open.asked {
                    asked.not_sent(HandOrderError::QuestionOver);
                }
            }
        }
    }

    /// Ends the requests the app hasn't carried out in time, so no panel waits for good at an app
    /// that carries none out. Each leaves the queue as its panel hears that it is late, so it can't
    /// be carried out any more.
    pub(super) fn end_untaken(&mut self) {
        let now = self.hand_orders.now();
        let PanelRequests {
            arrived, logged, ..
        } = &mut self.panel_requests;
        arrived.retain(|(asked, came)| {
            let is_late = asked.is_late(*came, now);
            if is_late {
                asked.not_sent(HandOrderError::TooLate);
                if logged.insert(asked.connection.number) {
                    let logs = self.logs.written_by(&asked.plugin);
                    logs.write(
                        LogLevel::Warn,
                        "the app left the panel's request for an order for 10 seconds, so it \
                         wasn't sent: the app has to call Host::carry_out_panel_orders after each \
                         input",
                    );
                }
            }
            !is_late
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
                    self.ask_late(followed.asked);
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

    /// Asks about the stop that the order of `asked` became while the request waited for the
    /// broker. The app gets the question with its next call.
    fn ask_late(&mut self, asked: Asked) {
        let _woke = self.graph.wake(asked.panel);
        if !self.is_connected(&asked) {
            asked.not_sent(asked.connection.ended(&self.graph));
            return;
        }
        let after_unknown = self.has_unknown_hand_order(asked.connection.broker);
        let order = self.ask_about_stop(asked, after_unknown);
        self.panel_requests.late_questions.push(order);
    }
}

/// The word a panel hears for `error`.
fn word_for(error: HandOrderError) -> &'static str {
    match error {
        HandOrderError::PanelDisconnected => not_sent::NOT_CONNECTED,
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
