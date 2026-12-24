//! What a panel requests on its way to a broker and back (ADR 0105), with a panel that asks
//! whenever it can. Each test of something it mustn't get also shows it ordering when it may.

use std::cell::Cell;
use std::rc::Rc;

use achart_abi::Settings;
use achart_abi::orders::{NewOrder, OrderRequest};
use achart_chart::testing::key as key_input;
use achart_core::{ColumnValues, NodeId, Timestamp};
use achart_draw::Rect;
use achart_draw::input::{Input, Key, KeyState};
use achart_host::{OrderRefusal, read_manifest};

use super::Placement;
use super::press_tests::{Desk, ON, enter};
use super::tests::{AREA, press, release};
use crate::host::tests::{Market, add_broker, change_market, refuse_for_a_stop, wasm};
use crate::{
    HandOrder, HandOrderError, HandOrderRequest, HandOrderState, PanelAnchor, PanelConnectError,
    PanelOrder, PanelOrderOutcome, StopAnswer, StopQuestion, WindowKey,
};

const SECOND: i64 = 1_000_000_000;
const TICKET: &str = "test.ticket";
const BUY: OrderRequest = OrderRequest::Place(NewOrder::market(1.0));

/// A desk with a paper broker that runs, and a ticket in a window that has settled.
struct Trade {
    desk: Desk,
    ticket: (WindowKey, NodeId),
    broker: NodeId,
    bars: NodeId,
    close: Rc<Cell<f64>>,
    wall: Rc<Cell<i64>>,
    now: i64,
    /// How much of what the ticket heard a test has seen.
    skip: usize,
}

impl Trade {
    /// With the ticket connected.
    fn new(test: &str, kind: &str) -> Self {
        let mut trade = Self::unconnected(test, kind, &Settings::new().with("tries", 1));
        assert_eq!(trade.connect(), Ok(true));
        trade
    }

    fn unconnected(test: &str, kind: &str, settings: &Settings) -> Self {
        let mut desk = Desk::new(test);
        let market = Market::new(&mut desk.app.host, kind);
        desk.app.host.connect_hand_orders(market.broker).unwrap();
        let ticket = desk.ticket_unconnected(settings);
        desk.settle(ticket.0);
        let mut trade = Self {
            desk,
            ticket,
            broker: market.broker,
            bars: market.bars,
            close: market.close,
            wall: market.wall,
            now: 0,
            skip: 0,
        };
        trade.step();
        trade.step();
        trade
    }

    fn connect(&mut self) -> Result<bool, PanelConnectError> {
        self.connect_to(Some(self.broker))
    }

    fn connect_to(&mut self, broker: Option<NodeId>) -> Result<bool, PanelConnectError> {
        let host = &mut self.desk.app.host;
        host.connect_panel_to_broker(self.ticket.1, broker)
    }

    /// Steps a second later, with a new bar.
    fn step(&mut self) {
        self.now += 1;
        self.wall.set(self.wall.get() + SECOND);
        let host = &mut self.desk.app.host;
        host.graph_mut().wake(self.bars);
        host.step(Timestamp(self.now * SECOND)).unwrap();
    }

    fn send(&mut self, input: &Input) {
        self.desk.send(self.ticket.0, input);
    }

    /// Presses the key `key` and lets it go.
    fn key(&mut self, key: &str) {
        for state in [KeyState::Pressed, KeyState::Released] {
            self.send(&key_input(Key::Character(key.into()), state));
        }
    }

    fn take(&mut self) -> Vec<PanelOrder> {
        self.desk.app.host.take_panel_orders()
    }

    /// Takes the one order there has to be.
    #[track_caller]
    fn take_one(&mut self) -> PanelOrder {
        let mut orders = self.take();
        assert_eq!(orders.len(), 1, "{orders:?}");
        orders.remove(0)
    }

    /// Presses `key`, and returns the request the host makes of the broker for it.
    #[track_caller]
    fn requests(&mut self, key: &str) -> HandOrderRequest {
        self.key(key);
        let order = self.take_one();
        let PanelOrderOutcome::Requested(request) = order.outcome else {
            panic!("{order:?}");
        };
        request
    }

    /// Presses `key`, and returns the question about a stop it raises.
    #[track_caller]
    fn questions(&mut self, key: &str) -> StopQuestion {
        self.key(key);
        let order = self.take_one();
        let PanelOrderOutcome::AsksAboutStop(question) = order.outcome else {
            panic!("{order:?}");
        };
        question
    }

    /// Holds one unit with a stop under it, both by the ticket.
    fn with_a_stop(test: &str) -> Self {
        let mut trade = Self::new(test, "paper");
        trade.requests("b");
        trade.step();
        trade.requests("s");
        trade.step();
        trade.step();
        assert!(trade.holds(1.0));
        assert_eq!(trade.resting(), 1);
        trade.forget_heard();
        trade
    }

    /// Gives the ticket the keyboard.
    fn focus(&mut self) {
        let (key, node) = self.ticket;
        let app = &mut self.desk.app;
        app.windows
            .focus_panel(&mut app.host, key, Some(node))
            .unwrap();
    }

    fn state(&self, request: HandOrderRequest) -> Option<HandOrderState> {
        self.desk.app.host.hand_order_state(request)
    }

    /// What the ticket has heard so far, but for the refusals: it asks again for each release.
    fn heard(&mut self) -> String {
        self.desk.app.draw(self.ticket.0);
        let title = self.desk.app.host.panel_title(self.ticket.1);
        let entries = title.unwrap().split("; ");
        let told = entries.filter(|entry| !entry.starts_with("a panel requests"));
        told.collect::<Vec<_>>().join("; ")
    }

    /// What the ticket hears from now on is all that [`news`](Self::news) gives.
    fn forget_heard(&mut self) {
        self.skip = self.heard().len();
    }

    /// What the ticket has heard since [`forget_heard`](Self::forget_heard).
    fn news(&mut self) -> String {
        let heard = self.heard();
        let news = heard.get(self.skip..).unwrap();
        news.trim_start_matches("; ").to_owned()
    }

    /// What the broker says it holds.
    fn position(&self) -> f64 {
        let rows = self.desk.app.host.graph().output(self.broker.output(3));
        match &rows.unwrap().column("position").unwrap().values {
            ColumnValues::F64(held) => *held.last().unwrap(),
            ColumnValues::I64(_)
            | ColumnValues::Timestamp(_)
            | ColumnValues::Str(_)
            | ColumnValues::Bool(_) => panic!("a position is a number"),
        }
    }

    fn holds(&self, units: f64) -> bool {
        self.position().to_bits() == units.to_bits()
    }

    /// How many orders rest at the broker.
    fn resting(&self) -> usize {
        let rows = self.desk.app.host.graph().output(self.broker.output(2));
        rows.unwrap().row_count()
    }

    /// Whether a press orders: it buys one unit, takes it and steps.
    fn can_buy(&mut self) -> bool {
        let before = self.position();
        self.send(&press(ON.0, ON.1));
        self.send(&release(ON.0, ON.1));
        let _taken = self.take();
        self.step();
        self.position() > before
    }
}

#[test]
fn a_press_orders_at_the_connected_broker_and_the_panel_hears_of_it() {
    let mut trade = Trade::new("order-press", "paper");
    let (_, panel) = trade.ticket;
    assert_eq!(trade.desk.app.host.panel_broker(panel), Some(trade.broker));
    trade.send(&press(ON.0, ON.1));
    trade.step();
    assert!(trade.holds(0.0), "the app hasn't taken it yet");
    let order = trade.take_one();
    let PanelOrderOutcome::Requested(request) = order.outcome else {
        panic!("{order:?}");
    };
    let expected = PanelOrder {
        panel,
        plugin: TICKET.into(),
        broker: trade.broker,
        request: BUY,
        anchor: Some(rect(35.0, 35.0, 10.0, 10.0)),
        outcome: order.outcome,
        after_unknown: false,
    };
    assert_eq!(order, expected);
    assert_eq!(trade.state(request), Some(HandOrderState::Waiting));
    assert_eq!(trade.heard(), "taken");
    trade.step();
    assert!(trade.holds(1.0));
    assert!(matches!(
        trade.state(request),
        Some(HandOrderState::Answered(_))
    ));
    trade.step();
    assert_eq!(trade.heard(), "taken; sent; answered");
    assert_eq!(trade.take(), []);
}

#[test]
fn the_panel_hears_the_name_in_the_step_in_which_the_order_goes_out() {
    let mut trade = Trade::new("order-sent", "mute");
    let request = trade.requests("b");
    trade.step();
    assert!(matches!(
        trade.state(request),
        Some(HandOrderState::Sent(_))
    ));
    assert_eq!(trade.heard(), "taken; sent", "in that very step");
    // The broker starts over, so nobody knows. It answers nothing later either.
    let broker = trade.broker;
    trade.desk.app.host.restart(broker).unwrap();
    trade.step();
    trade.step();
    assert_eq!(trade.heard(), "taken; sent; unknown");
    // The app hears of it with the next request.
    trade.close.set(1000.0);
    trade.step();
    trade.key("b");
    assert!(trade.take_one().after_unknown);
}

#[test]
fn connecting_is_no_edit_and_the_same_broker_changes_nothing() {
    let settings = Settings::new().with("tries", 1).with("on", "release");
    let mut trade = Trade::unconnected("order-connect", "paper", &settings);
    let before = trade.desk.app.host.graph().save();
    let undo = trade.desk.app.host.graph().undo_label().map(str::to_owned);
    assert_eq!(trade.connect(), Ok(true));
    // A press goes on over a second call, and what waits stays.
    trade.send(&press(ON.0, ON.1));
    assert_eq!(trade.connect(), Ok(false));
    trade.send(&release(ON.0, ON.1));
    assert_eq!(trade.connect(), Ok(false));
    let order = trade.take_one();
    let PanelOrderOutcome::Requested(request) = order.outcome else {
        panic!("{order:?}");
    };
    assert_eq!(trade.connect(), Ok(false));
    trade.step();
    assert!(matches!(
        trade.state(request),
        Some(HandOrderState::Answered(_))
    ));
    let graph = trade.desk.app.host.graph();
    assert_eq!(graph.undo_label(), undo.as_deref());
    assert_eq!(graph.save(), before, "nothing of it is saved");
    trade.step();
    assert_eq!(
        trade.heard(),
        "taken; sent; answered",
        "it didn't start over"
    );
    assert_eq!(trade.connect_to(None), Ok(true));
    assert_eq!(trade.connect_to(None), Ok(false));
    assert_eq!(trade.desk.app.host.panel_broker(trade.ticket.1), None);
}

#[test]
fn a_panel_connects_only_with_the_permission_and_to_a_broker_on_paper() {
    let mut trade = Trade::new("order-connect-refused", "paper");
    let bars = trade.bars;
    let live = add_broker(&mut trade.desk.app.host, "live");
    for (broker, why) in [
        (bars, HandOrderError::TakesNone),
        (live, HandOrderError::Live),
    ] {
        let refused = Err(PanelConnectError::Broker(why));
        trade.connect().unwrap();
        assert!(trade.can_buy());
        assert_eq!(trade.connect_to(Some(broker)), refused);
        let (_, panel) = trade.ticket;
        let connected = trade.desk.app.host.panel_broker(panel);
        assert_eq!(connected, None, "not to the old one either");
        assert!(!trade.can_buy());
    }
    let host = &mut trade.desk.app.host;
    let refused = host.connect_panel_to_broker(bars, Some(trade.broker));
    assert_eq!(refused, Err(PanelConnectError::NotAPanel));

    // The user takes the permission away while an order waits and a key is held.
    trade.connect().unwrap();
    trade.key("b");
    trade.send(&enter(KeyState::Pressed));
    trade.desk.app.host.set_approval(TICKET, &[]).unwrap();
    trade.send(&enter(KeyState::Released));
    assert_eq!(trade.connect(), Err(PanelConnectError::NoPermission));
    let gone = PanelOrderOutcome::NotSent(HandOrderError::Disconnected);
    assert!(trade.take().iter().all(|order| order.outcome == gone));
    assert!(!trade.can_buy());
    let wasm = wasm("achart-test-plugin-ticket");
    let permissions = read_manifest(&wasm).unwrap().permissions;
    let host = &mut trade.desk.app.host;
    host.set_approval(TICKET, &permissions).unwrap();
    assert!(!trade.can_buy(), "the app has to connect it again");
    assert_eq!(trade.connect(), Ok(true));
    trade.focus();
    assert!(trade.can_buy());
}

#[test]
fn one_press_gives_one_order_however_often_the_panel_asks() {
    let settings = Settings::new().with("on", "always").with("tries", 3);
    let mut trade = Trade::unconnected("order-hostile", "paper", &settings);
    trade.connect().unwrap();
    // Views and updates, in which it asks too.
    for _ in 0..3 {
        trade.step();
        trade.heard();
    }
    assert_eq!(trade.take(), []);
    let host = &mut trade.desk.app.host;
    let refused = host.take_refused_panel_orders(trade.ticket.1).unwrap();
    assert_eq!(refused.latest, OrderRefusal::NoPress);
    assert!(refused.times > 6);
    assert_eq!(host.take_refused_panel_orders(trade.ticket.1), None);
    // A held key, whose repeats, release and steps between it ask again.
    trade.send(&enter(KeyState::Pressed));
    for _ in 0..5 {
        trade.send(&enter(KeyState::Repeated));
        trade.step();
        trade.heard();
    }
    trade.send(&enter(KeyState::Released));
    assert_eq!(trade.take().len(), 1);
    trade.step();
    assert!(trade.holds(1.0));
}

#[test]
fn an_order_a_panel_writes_on_an_output_never_counts_as_the_users() {
    let settings = Settings::new().with("tries", 1).with("writes", true);
    let mut trade = Trade::unconnected("order-output", "paper", &settings);
    let output = trade.ticket.1.output(0);
    let hand = trade.broker.input(2);
    let graph = trade.desk.app.host.graph_mut();
    let tags = &graph.outputs(output.node).unwrap()[0].tags;
    assert!(!tags.iter().any(|tag| tag.contains("by-hand")), "{tags:?}");
    // Neither in place of the host's node nor beside it.
    assert!(graph.connect(output, hand).is_err());
    graph.disconnect(hand).unwrap();
    assert!(graph.connect(output, hand).is_err());
    assert!(graph.connect_feedback(output, hand).is_err());
    trade.step();
    assert!(trade.holds(0.0));
    // Without the host's node the panel can't be connected.
    let refused = Err(PanelConnectError::Broker(HandOrderError::NotConnected));
    assert_eq!(trade.connect(), refused);
    let broker = trade.broker;
    trade.desk.app.host.connect_hand_orders(broker).unwrap();
    trade.step();
    trade.step();
    assert_eq!(trade.connect(), Ok(true));
    assert!(trade.can_buy());
}

#[test]
fn what_waits_doesnt_go_out_once_the_panel_is_disconnected() {
    let mut trade = Trade::new("order-disconnect", "paper");
    let gone = PanelOrderOutcome::NotSent(HandOrderError::Disconnected);
    // The app hasn't taken it. It may even be connected to the same broker again.
    for again in [false, true] {
        trade.key("b");
        assert_eq!(trade.connect_to(None), Ok(true));
        if again {
            assert_eq!(trade.connect(), Ok(true));
        }
        assert_eq!(trade.take_one().outcome, gone);
        trade.connect().unwrap();
    }
    // The app has taken it, and the broker hasn't got it.
    let request = trade.requests("b");
    trade.connect_to(None).unwrap();
    let not_sent = HandOrderState::NotSent(HandOrderError::Disconnected);
    assert_eq!(trade.state(request), Some(not_sent));
    trade.step();
    trade.step();
    assert!(trade.holds(0.0));
    let gone = "not sent: not-connected";
    let news = format!("taken; taken; taken; {gone}; {gone}; {gone}");
    assert_eq!(trade.heard(), news);
    // A cancel does go out: the user wanted the order gone.
    trade.connect().unwrap();
    trade.requests("s");
    trade.step();
    trade.step();
    trade.heard();
    assert_eq!(trade.resting(), 1);
    trade.requests("x");
    trade.connect_to(None).unwrap();
    trade.step();
    assert_eq!(trade.resting(), 0);
    assert!(!trade.can_buy());
    trade.connect().unwrap();
    assert!(trade.can_buy());
}

#[test]
fn a_connection_ends_when_the_broker_is_changed_or_gone() {
    let mut trade = Trade::new("order-broker-changed", "paper");
    let (_, panel) = trade.ticket;
    trade.key("b");
    let broker = trade.broker;
    change_market(&mut trade.desk.app.host, broker);
    assert_eq!(trade.desk.app.host.panel_broker(panel), None);
    // It was made with the old broker in view.
    let changed = PanelOrderOutcome::NotSent(HandOrderError::BrokerChanged);
    assert_eq!(trade.take_one().outcome, changed);
    trade.step();
    trade.step();
    assert_eq!(trade.heard(), "taken; not sent: broker-changed");
    trade.send(&enter(KeyState::Pressed));
    assert_eq!(trade.take(), []);
    let host = &mut trade.desk.app.host;
    let refused = host.take_refused_panel_orders(panel).unwrap();
    assert_eq!(refused.latest, OrderRefusal::NotConnected);
    trade.send(&enter(KeyState::Released));
    assert_eq!(trade.connect(), Ok(true), "the user has to choose it anew");
    assert!(trade.can_buy());
    // A press right after a change orders nothing, though no step ran since.
    let _walked = trade.desk.app.host.undo().unwrap();
    trade.key("b");
    assert_eq!(trade.take(), []);
    trade.connect().unwrap();
    assert!(trade.desk.app.host.graph_mut().remove(broker));
    trade.key("b");
    assert_eq!(trade.take(), []);
    let missing = Err(PanelConnectError::Broker(HandOrderError::NoSuchBroker));
    assert_eq!(trade.connect(), missing);
}

#[test]
fn a_panel_built_again_isnt_connected() {
    let mut trade = Trade::new("order-rebuilt", "paper");
    let (_, panel) = trade.ticket;
    trade.key("b");
    trade.desk.app.host.restart(panel).unwrap();
    assert_eq!(trade.desk.app.host.panel_broker(panel), None);
    let gone = PanelOrderOutcome::NotSent(HandOrderError::Disconnected);
    assert_eq!(trade.take_one().outcome, gone);
    assert!(!trade.can_buy());
    trade.connect().unwrap();
    assert!(trade.can_buy());
    // Nor in a workspace that opens, whose nodes may have the same ids.
    trade.key("b");
    let saved = trade.desk.app.host.graph().save();
    trade.desk.app.host.run_loaded(&saved).unwrap();
    assert_eq!(trade.desk.app.host.panel_broker(panel), None);
    assert_eq!(trade.take(), []);
}

#[test]
fn an_order_the_app_takes_too_late_isnt_sent() {
    let mut trade = Trade::new("order-late", "paper");
    trade.key("b");
    trade.wall.set(trade.wall.get() + 10 * SECOND);
    let on_time = trade.take_one();
    let PanelOrderOutcome::Requested(request) = on_time.outcome else {
        panic!("{on_time:?}");
    };
    // The ten seconds began with the press, so none are left for the broker.
    trade.step();
    let late = HandOrderState::NotSent(HandOrderError::TooLate);
    assert_eq!(trade.state(request), Some(late));
    trade.key("b");
    trade.wall.set(trade.wall.get() + 10 * SECOND + 1);
    let late = PanelOrderOutcome::NotSent(HandOrderError::TooLate);
    assert_eq!(trade.take_one().outcome, late);
    trade.step();
    assert!(trade.holds(0.0));
    assert_eq!(
        trade.heard(),
        "taken; not sent: late; taken; not sent: late"
    );
    // A cancel is never too late.
    trade.requests("s");
    trade.step();
    trade.step();
    trade.heard();
    trade.key("x");
    trade.wall.set(trade.wall.get() + 60 * SECOND);
    let order = trade.take_one();
    assert!(matches!(order.outcome, PanelOrderOutcome::Requested(_)));
    trade.step();
    assert_eq!(trade.resting(), 0);
}

#[test]
fn only_so_many_requests_wait_for_the_app() {
    let mut trade = Trade::new("order-many", "paper");
    for _ in 0..65 {
        trade.key("b");
    }
    trade.step();
    assert!(trade.heard().ends_with("taken; not sent: too-many"));
    assert_eq!(trade.take().len(), 64);
    assert!(trade.can_buy());
}

#[test]
fn each_panel_has_its_own_presses_at_a_shared_broker() {
    let mut trade = Trade::new("order-two-panels", "paper");
    let settings = Settings::new().with("tries", 1).with("on", "release");
    let first = trade.ticket;
    let second = trade.desk.ticket_unconnected(&settings);
    let broker = trade.broker;
    let host = &mut trade.desk.app.host;
    assert_eq!(
        host.connect_panel_to_broker(second.1, Some(broker)),
        Ok(true)
    );
    // Held in the second, whose window goes behind, so that press is over.
    trade.desk.settle(second.0);
    trade.desk.send(second.0, &press(ON.0, ON.1));
    trade.desk.send(second.0, &release(ON.0, ON.1));
    trade.desk.settle(first.0);
    trade.desk.send(first.0, &press(ON.0, ON.1));
    let orders = trade.take();
    let panels: Vec<NodeId> = orders.iter().map(|order| order.panel).collect();
    assert_eq!(panels, [second.1, first.1], "the oldest first");
    // Disconnecting one leaves the other's alone.
    let host = &mut trade.desk.app.host;
    host.connect_panel_to_broker(second.1, None).unwrap();
    trade.step();
    assert!(trade.holds(1.0));
    let states = orders.iter().map(|order| {
        let PanelOrderOutcome::Requested(request) = order.outcome else {
            panic!("{order:?}");
        };
        trade.state(request)
    });
    let states: Vec<_> = states.collect();
    let gone = HandOrderState::NotSent(HandOrderError::Disconnected);
    assert_eq!(states[0], Some(gone));
    assert!(matches!(states[1], Some(HandOrderState::Answered(_))));
}

#[test]
fn a_stop_goes_only_after_the_user_said_so() {
    for key in ["x", "r"] {
        let mut trade = Trade::with_a_stop(&format!("order-stop-{key}"));
        for (answer, word) in [
            (StopAnswer::Keep, "kept"),
            (StopAnswer::Closed, "not-answered"),
        ] {
            let question = trade.questions(key);
            trade.step();
            assert_eq!(trade.news(), "taken; asking");
            let host = &mut trade.desk.app.host;
            assert!(host.is_stop_question_open(question));
            assert_eq!(host.settle_stop(question, answer), Ok(None));
            assert!(!host.is_stop_question_open(question));
            let over = Err(HandOrderError::QuestionOver);
            assert_eq!(host.settle_stop(question, StopAnswer::Remove), over);
            trade.step();
            trade.step();
            let expected = format!("taken; asking; not sent: {word}");
            assert_eq!(trade.news(), expected);
            assert_eq!(trade.resting(), 1, "it stays");
            trade.forget_heard();
        }
        let question = trade.questions(key);
        let host = &mut trade.desk.app.host;
        let settled = host.settle_stop(question, StopAnswer::Remove);
        let request = settled.unwrap().unwrap();
        trade.step();
        trade.step();
        assert!(matches!(
            trade.state(request),
            Some(HandOrderState::Answered(_))
        ));
        assert_eq!(trade.news(), "taken; asking; sent; answered");
        let left = trade.resting();
        assert_eq!(
            left,
            usize::from(key == "r"),
            "the limit in its place, for r"
        );
    }
}

#[test]
fn a_question_about_a_stop_ends_with_the_connection() {
    let mut trade = Trade::with_a_stop("order-stop-disconnect");
    let question = trade.questions("x");
    trade.connect_to(None).unwrap();
    let host = &mut trade.desk.app.host;
    assert!(!host.is_stop_question_open(question));
    let over = Err(HandOrderError::QuestionOver);
    assert_eq!(host.settle_stop(question, StopAnswer::Remove), over);
    trade.step();
    assert_eq!(trade.news(), "taken; asking; not sent: not-connected");
    assert_eq!(trade.resting(), 1);
    // The stop ended while the question was open, so there is nothing to remove.
    trade.connect().unwrap();
    trade.forget_heard();
    let first = trade.questions("x");
    let second = trade.questions("x");
    let host = &mut trade.desk.app.host;
    host.settle_stop(first, StopAnswer::Remove).unwrap();
    trade.step();
    let host = &mut trade.desk.app.host;
    let ended = host.settle_stop(second, StopAnswer::Remove);
    assert_eq!(ended, Err(HandOrderError::UnknownOrder));
    trade.step();
    let news = trade.news();
    assert!(news.contains("not sent: no-such-order"), "{news}");
}

#[test]
fn an_order_that_becomes_a_stop_while_its_cancel_waits_is_asked_about() {
    let mut trade = Trade::new("order-late-stop", "paper");
    trade.requests("s");
    trade.step();
    trade.step();
    trade.forget_heard();
    for stays_connected in [true, false] {
        // Nothing is held, so the order is no stop yet.
        let request = trade.requests("x");
        refuse_for_a_stop(&mut trade.desk.app.host, request);
        trade.step();
        if !stays_connected {
            break;
        }
        let order = trade.take_one();
        let PanelOrderOutcome::AsksAboutStop(question) = order.outcome else {
            panic!("{order:?}");
        };
        assert_eq!((order.panel, order.broker), (trade.ticket.1, trade.broker));
        let host = &mut trade.desk.app.host;
        assert!(host.is_stop_question_open(question));
        host.settle_stop(question, StopAnswer::Keep).unwrap();
    }
    // One that came up and wasn't taken before the panel was disconnected.
    trade.connect_to(None).unwrap();
    assert_eq!(trade.take(), []);
    assert_eq!(trade.resting(), 1);
    // And one that comes up after that.
    trade.step();
    trade.connect().unwrap();
    let request = trade.requests("x");
    refuse_for_a_stop(&mut trade.desk.app.host, request);
    trade.connect_to(None).unwrap();
    trade.forget_heard();
    trade.step();
    trade.step();
    assert_eq!(trade.news(), "not sent: not-connected");
    assert_eq!(trade.take(), []);
}

#[test]
fn a_panel_hears_why_its_order_isnt_sent() {
    let mut trade = Trade::new("order-words", "paper");
    trade.key("c");
    let nothing = PanelOrderOutcome::NotSent(HandOrderError::NothingHeld);
    assert_eq!(trade.take_one().outcome, nothing);
    trade.step();
    assert_eq!(trade.heard(), "taken; not sent: nothing-held");
    trade.forget_heard();
    // The app takes it back.
    let request = trade.requests("b");
    assert!(trade.desk.app.host.withdraw_hand_order(request));
    trade.step();
    trade.step();
    assert_eq!(trade.news(), "taken; not sent: withdrawn");
    // Its order ends before the cancel gets there.
    trade.requests("s");
    trade.step();
    trade.step();
    trade.forget_heard();
    trade.requests("x");
    trade.key("x");
    let same = trade.take_one();
    assert!(matches!(same.outcome, PanelOrderOutcome::Requested(_)));
    trade.step();
    trade.step();
    assert_eq!(trade.resting(), 0);
    trade.key("x");
    let unknown = PanelOrderOutcome::NotSent(HandOrderError::UnknownOrder);
    assert_eq!(trade.take_one().outcome, unknown);
    // A close, for what is held.
    assert!(trade.can_buy());
    trade.step();
    trade.requests("c");
    trade.step();
    assert!(trade.holds(0.0));
}

#[test]
fn an_app_orders_as_before_beside_the_panels() {
    let mut trade = Trade::new("order-app", "paper");
    let broker = trade.broker;
    let host = &mut trade.desk.app.host;
    let own = host.order_by_hand(broker, HandOrder::Place(NewOrder::market(1.0)));
    trade.connect_to(None).unwrap();
    trade.step();
    let state = trade.state(own.unwrap());
    assert!(matches!(state, Some(HandOrderState::Answered(_))));
}

const fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

#[test]
fn the_app_learns_where_the_control_is_in_the_window() {
    let settings = Settings::new().with("tries", 1).with("popover", true);
    let mut trade = Trade::unconnected("order-anchor", "paper", &settings);
    trade.connect().unwrap();
    let (window, _) = trade.ticket;
    let corner = (AREA.x + 2.0, AREA.y + 3.0);
    trade.send(&press(corner.0, corner.1));
    trade.send(&release(corner.0, corner.1));
    let order = trade.take_one();
    let anchor = trade.desk.app.windows.panel_anchor(&order);
    let expected = PanelAnchor {
        window,
        panel: AREA,
        control: Some(rect(AREA.x, AREA.y, 7.0, 8.0)),
    };
    assert_eq!(anchor, Some(expected));
    // In its popover, below the panel.
    trade.desk.app.draw(window);
    let below = AREA.y + AREA.height + 10.0;
    trade.send(&press(ON.0, below));
    let order = trade.take_one();
    let anchor = trade.desk.app.windows.panel_anchor(&order).unwrap();
    assert_eq!((anchor.panel, anchor.control), (AREA, None));
    // A key has no control.
    trade.key("b");
    let order = trade.take_one();
    let anchor = trade.desk.app.windows.panel_anchor(&order).unwrap();
    assert_eq!(anchor.control, None);
    // The window doesn't show the panel any more.
    let app = &mut trade.desk.app;
    let nowhere = Placement::default();
    app.windows.place(&mut app.host, window, nowhere).unwrap();
    assert_eq!(app.windows.panel_anchor(&order), None);
}
