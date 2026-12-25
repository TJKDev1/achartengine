//! What a panel requests on its way to a broker and back (ADR 0105), with a panel that asks
//! whenever it can. Each test of something it mustn't get also shows it ordering when it may.

use std::cell::Cell;
use std::rc::Rc;

use achart_abi::Settings;
use achart_abi::orders::{NewOrder, OrderRequest};
use achart_chart::testing::key as key_input;
use achart_core::{ColumnValues, NodeId, Timestamp};
use achart_draw::input::{Input, Key, KeyState};
use achart_draw::theme::ColorToken;
use achart_draw::{Command, Rect};
use achart_host::{LogAuthor, OrderRefusal, read_manifest, with_section};

use super::Placement;
use super::press_tests::{Desk, ON, enter};
use super::tests::{AREA, press, release};
use crate::host::loading::tests::{finish_after_wakes, rings};
use crate::host::tests::{Market, Strategy, add_broker, change_market, native, rebuild_bars, wasm};
use crate::{
    Approval, BrokerChoice, HandOrder, HandOrderError, HandOrderRequest, HandOrderState, OrderName,
    PanelAnchor, PanelConnectError, PanelOrder, PanelOrderOutcome, StopKept, StopQuestion,
    SwitchedOff, WindowKey,
};

mod view_wire_tests;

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

    /// Starts the broker over in the next step, as it does when the source of its bars is built
    /// again, and leaves everything the user set as it was.
    fn start_over(&mut self) {
        let bars = (self.bars, &self.close);
        rebuild_bars(&mut self.desk.app.host, bars, Vec::new());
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

    /// The user's choice of the broker for the ticket.
    fn choice(&self) -> BrokerChoice {
        let host = &self.desk.app.host;
        host.choose_broker(self.ticket.1, self.broker).unwrap()
    }

    /// Lets the user choose the broker, and connects the ticket to it.
    fn connect(&mut self) -> Result<bool, PanelConnectError> {
        self.connect_to(Some(self.broker))
    }

    fn connect_to(&mut self, broker: Option<NodeId>) -> Result<bool, PanelConnectError> {
        let host = &mut self.desk.app.host;
        let Some(broker) = broker else {
            return Ok(host.disconnect_panel(self.ticket.1));
        };
        let choice = host.choose_broker(self.ticket.1, broker)?;
        host.connect_panel_to_broker(&choice)
    }

    /// Steps a second later, with a new bar.
    fn step(&mut self) {
        self.wall.set(self.wall.get() + SECOND);
        self.step_at_once();
    }

    /// Steps with a new bar, while the wall clock stands still.
    fn step_at_once(&mut self) {
        self.now += 1;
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
        self.desk.app.host.carry_out_panel_orders()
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
        trade.set_a_stop();
        trade
    }

    /// Buys one unit and puts a stop under it, both by the ticket.
    fn set_a_stop(&mut self) {
        self.requests("b");
        self.step();
        self.requests("s");
        self.step();
        self.step();
        assert!(self.holds(1.0));
        assert_eq!(self.resting(), 1);
        self.forget_heard();
    }

    /// The user moves `stop` to `price` in the app's own code.
    fn app_moves(&mut self, stop: OrderName, price: f64) -> HandOrderRequest {
        let with = NewOrder {
            stop: Some(price),
            closes: true,
            until: Some(NewOrder::UNTIL_CANCELLED),
            ..NewOrder::market(-1.0)
        };
        let moved = HandOrder::Replace { order: stop, with };
        let host = &mut self.desk.app.host;
        host.order_by_hand(self.broker, moved).unwrap()
    }

    /// The user buys `quantity` at `broker` in the app's own code.
    fn app_buys(&mut self, broker: NodeId, quantity: f64) {
        let buy = HandOrder::Place(NewOrder::market(quantity));
        let host = &mut self.desk.app.host;
        host.order_by_hand(broker, buy).unwrap();
    }

    /// The name of the order that rests longest.
    fn stop(&self) -> OrderName {
        let rows = self.desk.app.host.graph().output(self.broker.output(2));
        match &rows.unwrap().column("time").unwrap().values {
            ColumnValues::Timestamp(times) => OrderName {
                strategy: false,
                time: times[0],
                id: 0,
            },
            ColumnValues::I64(_)
            | ColumnValues::F64(_)
            | ColumnValues::Str(_)
            | ColumnValues::Bool(_) => panic!("a time"),
        }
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

    /// Takes why the host refused the ticket's latest request, if it refused any.
    fn refusal(&mut self) -> Option<OrderRefusal> {
        let host = &mut self.desk.app.host;
        let refused = host.take_refused_panel_orders(self.ticket.1);
        refused.map(|refused| refused.latest)
    }

    /// Whether the ticket shows, by its color, that it can order.
    fn shows_it_can_order(&mut self) -> bool {
        self.desk.app.draw(self.ticket.0);
        let viewed = self.desk.app.host.panel_viewed(self.ticket.1).unwrap();
        let on = |command: &Command| matches!(command, Command::FillRects { color, .. } if *color == ColorToken::Accent.into());
        viewed.commands.iter().any(on)
    }

    /// Presses in the ticket, and checks that its request reaches the host, which refuses it for
    /// `why`, and that nothing comes of it.
    #[track_caller]
    fn is_refused(&mut self, why: OrderRefusal) {
        let before = self.position();
        self.refusal();
        self.send(&press(ON.0, ON.1));
        assert_eq!(self.refusal(), Some(why));
        self.send(&release(ON.0, ON.1));
        assert_eq!(self.take(), []);
        self.step();
        self.step();
        assert!(self.holds(before));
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
        assert_eq!(trade.connect_to(Some(broker)), refused);
        let (_, panel) = trade.ticket;
        let connected = trade.desk.app.host.panel_broker(panel);
        assert_eq!(connected, Some(trade.broker), "nothing was chosen");
        assert!(trade.can_buy());
    }
    let host = &mut trade.desk.app.host;
    let refused = host.choose_broker(bars, trade.broker).map(|_| ());
    assert_eq!(refused, Err(PanelConnectError::NotAPanel));
    assert!(!host.disconnect_panel(bars));

    // The user takes the permission away while an order waits and a key is held.
    trade.connect().unwrap();
    trade.forget_heard();
    trade.key("b");
    trade.send(&enter(KeyState::Pressed));
    assert!(trade.news().ends_with("taken; taken"), "both wait");
    trade.desk.app.host.set_approval(TICKET, &[]).unwrap();
    trade.focus();
    trade.refusal();
    trade.send(&enter(KeyState::Released));
    assert_eq!(trade.refusal(), Some(OrderRefusal::NoPermission));
    assert_eq!(trade.connect(), Err(PanelConnectError::NoPermission));
    assert_eq!(trade.take(), []);
    trade.is_refused(OrderRefusal::NoPermission);
    let wasm = wasm("achart-test-plugin-ticket");
    let permissions = read_manifest(&wasm).unwrap().permissions;
    let host = &mut trade.desk.app.host;
    host.set_approval(TICKET, &permissions).unwrap();
    // The app has to connect it again.
    trade.is_refused(OrderRefusal::NotConnected);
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
    let panel = trade.ticket.1;
    trade.heard();
    trade.refusal();
    for _ in 0..3 {
        trade.desk.app.host.graph_mut().wake(panel);
        trade.step();
        let host = &mut trade.desk.app.host;
        let in_update = host.take_refused_panel_orders(panel).unwrap();
        trade.heard();
        let host = &mut trade.desk.app.host;
        let in_view = host.take_refused_panel_orders(panel).unwrap();
        assert_eq!(host.take_refused_panel_orders(panel), None);
        for refused in [in_update, in_view] {
            assert_eq!(refused.latest, OrderRefusal::NoPress);
            assert_eq!(refused.times, 3);
        }
    }
    assert_eq!(trade.take(), []);
    // A held key, whose repeats, release and steps between it ask again.
    let sends = |trade: &mut Trade, state| {
        trade.refusal();
        trade.send(&enter(state));
        let host = &mut trade.desk.app.host;
        host.take_refused_panel_orders(panel).unwrap().times
    };
    assert_eq!(sends(&mut trade, KeyState::Pressed), 2, "one was taken");
    for _ in 0..5 {
        assert_eq!(sends(&mut trade, KeyState::Repeated), 3);
        trade.step();
        trade.heard();
    }
    assert_eq!(sends(&mut trade, KeyState::Released), 3);
    assert_eq!(trade.take().len(), 1);
    trade.step();
    assert!(trade.holds(1.0));
}

#[test]
fn a_panel_shows_whether_it_can_order_as_soon_as_that_changes() {
    let settings = Settings::new().with("tries", 1);
    let mut trade = Trade::unconnected("order-shown", "paper", &settings);
    assert!(!trade.shows_it_can_order());
    trade.connect().unwrap();
    assert!(trade.shows_it_can_order());
    trade.connect_to(None).unwrap();
    assert!(!trade.shows_it_can_order());
    trade.connect().unwrap();
    assert!(trade.shows_it_can_order());
    // The connection ends by itself.
    let broker = trade.broker;
    change_market(&mut trade.desk.app.host, broker);
    trade.step();
    assert!(!trade.shows_it_can_order());
    trade.connect().unwrap();
    assert!(trade.shows_it_can_order());
    trade.desk.app.host.set_approval(TICKET, &[]).unwrap();
    assert!(!trade.shows_it_can_order());
}

#[test]
fn an_order_a_panel_writes_on_an_output_never_counts_as_the_users() {
    let settings = Settings::new().with("tries", 1).with("writes", true);
    let mut trade = Trade::unconnected("order-output", "paper", &settings);
    let output = trade.ticket.1.output(0);
    let hand = trade.broker.input(2);
    let graph = trade.desk.app.host.graph_mut();
    let tags = &graph.outputs(output.node).unwrap()[0].tags;
    // The host took the tags that only its own node may have, and left it the other.
    assert!(tags.iter().any(|tag| tag == "orders"), "{tags:?}");
    assert!(!tags.iter().any(|tag| tag.contains("by-hand")), "{tags:?}");
    let declared = "declares orders orders-live orders-by-hand orders-by-hand-live";
    assert_eq!(trade.heard(), declared);
    let graph = trade.desk.app.host.graph_mut();
    // Neither in place of the host's node nor beside it.
    assert!(graph.connect(output, hand).is_err());
    graph.disconnect(hand).unwrap();
    assert!(graph.connect(output, hand).is_err());
    assert!(graph.connect_feedback(output, hand).is_err());
    trade.step();
    let written = trade.desk.app.host.graph().output(output).unwrap();
    assert!(written.row_count() > 0, "it does send orders");
    let quantity = &written.column("quantity").unwrap().values;
    assert!(matches!(quantity, ColumnValues::F64(sizes) if sizes.iter().all(|&size| size > 0.0)));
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
    // The app hasn't carried it out. It may even be connected to the same broker again.
    let not_sent = "not sent: not-connected";
    for again in [false, true] {
        trade.key("b");
        assert_eq!(trade.connect_to(None), Ok(true));
        if again {
            assert_eq!(trade.connect(), Ok(true));
        }
        assert_eq!(trade.take(), [], "it is over");
        trade.step();
        assert!(trade.heard().ends_with(not_sent), "{}", trade.heard());
        trade.connect().unwrap();
    }
    // The app has taken it, and the broker hasn't got it.
    let request = trade.requests("b");
    trade.connect_to(None).unwrap();
    let not_sent = HandOrderState::NotSent(HandOrderError::PanelDisconnected);
    assert_eq!(trade.state(request), Some(not_sent));
    trade.step();
    trade.step();
    assert!(trade.holds(0.0));
    let gone = "not sent: not-connected";
    let one = format!("taken; {gone}");
    let news = format!("{one}; {one}; {one}");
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
    trade.is_refused(OrderRefusal::NotConnected);
    trade.connect().unwrap();
    assert!(trade.can_buy());
}

#[test]
fn a_connection_ends_when_the_broker_is_changed_or_gone() {
    let mut trade = Trade::new("order-broker-changed", "paper");
    let (_, panel) = trade.ticket;
    let old = trade.choice();
    let broker = trade.broker;
    // What the app has carried out, and what still waits for it.
    let request = trade.requests("b");
    trade.key("b");
    change_market(&mut trade.desk.app.host, broker);
    assert_eq!(trade.desk.app.host.panel_broker(panel), None);
    // Both were asked for with the old broker in view.
    assert_eq!(trade.take(), []);
    let changed = HandOrderState::NotSent(HandOrderError::BrokerChanged);
    assert_eq!(trade.state(request), Some(changed));
    trade.step();
    trade.step();
    let gone = "not sent: broker-changed";
    assert_eq!(trade.heard(), format!("taken; taken; {gone}; {gone}"));
    // The old choice doesn't connect it again, however often the app tries.
    let host = &mut trade.desk.app.host;
    for _ in 0..2 {
        let refused = Err(PanelConnectError::Broker(HandOrderError::BrokerChanged));
        assert_eq!(host.connect_panel_to_broker(&old), refused);
        assert_eq!(host.panel_broker(panel), None);
    }
    trade.is_refused(OrderRefusal::NotConnected);
    assert_eq!(trade.connect(), Ok(true), "the user has to choose it anew");
    assert!(trade.can_buy());
    // A press right after a change orders nothing, though no step ran since.
    let _walked = trade.desk.app.host.undo().unwrap();
    trade.refusal();
    trade.send(&press(ON.0, ON.1));
    assert_eq!(trade.refusal(), Some(OrderRefusal::NotConnected));
    trade.send(&release(ON.0, ON.1));
    assert_eq!(trade.take(), []);
    trade.connect().unwrap();
    assert!(trade.desk.app.host.graph_mut().remove(broker));
    trade.refusal();
    trade.send(&press(ON.0, ON.1));
    assert_eq!(trade.refusal(), Some(OrderRefusal::NotConnected));
    assert_eq!(trade.take(), []);
    let missing = Err(PanelConnectError::Broker(HandOrderError::NoSuchBroker));
    assert_eq!(trade.connect(), missing);
}

#[test]
fn a_panel_built_again_isnt_connected() {
    let mut trade = Trade::new("order-rebuilt", "paper");
    let (_, panel) = trade.ticket;
    let choice = trade.choice();
    trade.key("b");
    assert_eq!(trade.heard(), "taken");
    trade.desk.app.host.restart(panel).unwrap();
    assert_eq!(trade.desk.app.host.panel_broker(panel), None);
    assert_eq!(trade.take(), []);
    trade.is_refused(OrderRefusal::NotConnected);
    let host = &mut trade.desk.app.host;
    assert_eq!(host.connect_panel_to_broker(&choice), Ok(true), "the same");
    assert!(trade.can_buy());
    // Nor in a workspace that opens, whose nodes may have the same ids.
    trade.forget_heard();
    trade.key("b");
    assert!(trade.news().ends_with("taken"), "one waits for the app");
    let saved = trade.desk.app.host.graph().save();
    let host = &mut trade.desk.app.host;
    host.run_loaded(&saved).unwrap();
    assert_eq!(host.panel_broker(panel), None);
    assert_eq!(host.carry_out_panel_orders(), []);
    // The old workspace's choice connects nothing here, and ends nothing.
    let other = Err(PanelConnectError::PanelChanged);
    assert_eq!(host.connect_panel_to_broker(&choice), other);
    let here = host.choose_broker(panel, trade.broker).unwrap();
    assert_eq!(host.connect_panel_to_broker(&here), Ok(true));
    assert_eq!(host.connect_panel_to_broker(&choice), other);
    assert_eq!(host.connect_panel_to_broker(&here), Ok(false), "it stays");
    assert_eq!(host.panel_broker(panel), Some(trade.broker));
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

/// How long an order may wait, in nanoseconds.
const LIMIT: i64 = 10 * SECOND;

#[test]
fn an_order_the_app_never_takes_ends_by_itself() {
    let mut trade = Trade::new("order-untaken", "paper");
    let lines = |trade: &Trade| {
        let lines = trade.desk.app.host.logs().plugin_lines(TICKET);
        let of_host = lines
            .into_iter()
            .filter(|line| line.author == LogAuthor::Host);
        let told = of_host.filter(|line| line.message.contains("Host::carry_out_panel_orders"));
        told.count()
    };
    trade.key("b");
    for _ in 0..10 {
        trade.step();
    }
    assert_eq!((trade.heard().as_str(), lines(&trade)), ("taken", 0));
    trade.step();
    assert_eq!(trade.heard(), "taken; not sent: late", "in that very step");
    assert_eq!(lines(&trade), 1);
    assert_eq!(trade.take(), []);
    // Another one ends alike, and the log has its line for this connection.
    trade.key("b");
    for _ in 0..20 {
        trade.step();
    }
    let late = "taken; not sent: late";
    assert_eq!(trade.heard(), format!("{late}; {late}"));
    assert_eq!(lines(&trade), 1);
    trade.connect_to(None).unwrap();
    trade.connect().unwrap();
    trade.key("b");
    for _ in 0..11 {
        trade.step();
    }
    assert_eq!(lines(&trade), 2, "a new connection");
    assert_eq!(trade.take(), []);
    assert!(trade.holds(0.0));
    // A cancel goes on waiting.
    trade.requests("s");
    trade.step();
    trade.step();
    trade.heard();
    trade.key("x");
    for _ in 0..30 {
        trade.step();
    }
    assert_eq!(trade.resting(), 1);
    let order = trade.take_one();
    assert!(matches!(order.outcome, PanelOrderOutcome::Requested(_)));
    trade.step();
    assert_eq!(trade.resting(), 0);
}

#[test]
fn an_order_is_either_late_or_the_apps_and_never_both() {
    let mut trade = Trade::new("order-edge", "paper");
    let hours = 8 * 3600 * SECOND;
    // How long after the press the app goes on. Below 0 the clock was set back meanwhile, and the
    // hours are a sleep.
    for waited in [-hours, -1, 0, LIMIT - 1, LIMIT, LIMIT + 1, hours] {
        let is_in_time = (0..=LIMIT).contains(&waited);
        for steps_first in [true, false] {
            let what = format!("{waited} {steps_first}");
            let held = trade.position();
            trade.forget_heard();
            let pressed = trade.wall.get();
            trade.key("b");
            trade.wall.set(pressed + waited);
            if steps_first {
                trade.step_at_once();
            }
            let taken = trade.take();
            let outcomes: Vec<_> = taken.iter().map(|order| order.outcome).collect();
            match outcomes.as_slice() {
                [PanelOrderOutcome::Requested(_)] => assert!(is_in_time, "{what}"),
                [PanelOrderOutcome::NotSent(HandOrderError::TooLate)] => {
                    assert!(!is_in_time && !steps_first, "{what}");
                }
                [] => assert!(!is_in_time && steps_first, "{what}"),
                other => panic!("{what}: {other:?}"),
            }
            trade.step_at_once();
            // Right again, the clock brings nothing back.
            trade.wall.set(pressed);
            for _ in 0..3 {
                assert_eq!(trade.take(), [], "{what}");
                trade.step_at_once();
            }
            let (news, bought) = if is_in_time {
                ("taken; sent; answered", 1.0)
            } else {
                ("taken; not sent: late", 0.0)
            };
            assert_eq!(trade.news(), news, "{what}");
            assert!(trade.holds(held + bought), "{what}");
        }
    }
}

#[test]
fn nothing_follows_an_order_that_isnt_sent_and_one_that_went_out_is_never_late() {
    // Taken in time, it may still come too late for the broker.
    for waited in [-1, LIMIT + 1] {
        let mut trade = Trade::new(&format!("order-final-{waited}"), "paper");
        let pressed = trade.wall.get();
        let request = trade.requests("b");
        trade.wall.set(pressed + waited);
        trade.step_at_once();
        let late = Some(HandOrderState::NotSent(HandOrderError::TooLate));
        assert_eq!(trade.state(request), late);
        trade.wall.set(pressed);
        for _ in 0..5 {
            trade.step_at_once();
            assert_eq!(trade.take(), []);
        }
        assert_eq!(trade.state(request), late);
        assert_eq!(trade.heard(), "taken; not sent: late");
        assert!(trade.holds(0.0));
        assert_eq!(trade.resting(), 0);
        let written = trade.broker.input(2);
        let graph = trade.desk.app.host.graph();
        let wires = graph.connections(trade.broker);
        let hand = wires.iter().find(|wire| wire.to == written).unwrap();
        assert_eq!(graph.output(hand.from).unwrap().row_count(), 0, "no row");
    }
    // Once its row is written, only the broker's answer counts, however late.
    let mut trade = Trade::new("order-final-sent", "mute");
    let request = trade.requests("b");
    trade.step();
    for waited in [-LIMIT, 3600 * SECOND] {
        trade.wall.set(trade.wall.get() + waited);
        for _ in 0..12 {
            trade.step();
        }
        assert!(matches!(
            trade.state(request),
            Some(HandOrderState::Sent(_))
        ));
        assert_eq!(trade.heard(), "taken; sent");
    }
    let broker = trade.broker;
    trade.desk.app.host.restart(broker).unwrap();
    for _ in 0..12 {
        trade.step();
    }
    assert_eq!(trade.heard(), "taken; sent; unknown");
}

#[test]
fn only_so_many_requests_wait_for_the_app() {
    let mut trade = Trade::new("order-many", "paper");
    trade.refusal();
    for _ in 0..65 {
        trade.key("b");
    }
    trade.step();
    assert!(trade.heard().ends_with("taken; not sent: too-many"));
    let host = &mut trade.desk.app.host;
    let refused = host.take_refused_panel_orders(trade.ticket.1).unwrap();
    // The 65 releases, for which it asks again, and the last press.
    assert_eq!(refused.times, 66);
    assert_eq!(refused.latest, OrderRefusal::TooManyWaiting);
    // Once the connection ends, their places are free.
    trade.connect_to(None).unwrap();
    trade.connect().unwrap();
    assert_eq!(trade.take(), []);
    assert!(trade.can_buy());
    // Of those the app carries out, only a few of one panel wait for the broker, whatever the app
    // asks for itself.
    let broker = trade.broker;
    for _ in 0..9 {
        trade.key("b");
    }
    let place = HandOrder::Place(NewOrder::market(1.0));
    let host = &mut trade.desk.app.host;
    let own = [(); 64].map(|()| host.order_by_hand(broker, place));
    assert!(own.iter().all(Result::is_ok));
    let last = host.order_by_hand(broker, place);
    assert_eq!(last, Err(HandOrderError::TooManyWaiting));
    let orders = trade.take();
    let too_many = PanelOrderOutcome::NotSent(HandOrderError::TooManyWaiting);
    let refused = orders.iter().filter(|order| order.outcome == too_many);
    assert_eq!((orders.len(), refused.count()), (9, 1));
    assert_eq!(orders[8].outcome, too_many);
    trade.step();
    trade.step();
    trade.requests("b");
}

#[test]
fn a_panel_hears_the_end_of_an_order_the_host_soon_forgets() {
    let mut trade = Trade::new("order-forgotten", "paper");
    let request = trade.requests("b");
    let broker = trade.broker;
    let host = &mut trade.desk.app.host;
    for _ in 0..300 {
        let order = HandOrder::Place(NewOrder::market(1.0));
        let order = host.order_by_hand(broker, order).unwrap();
        assert!(host.withdraw_hand_order(order));
    }
    trade.step();
    assert_eq!(trade.state(request), None, "it is the oldest");
    trade.step();
    assert_eq!(trade.heard(), "taken; sent; answered");
}

#[test]
fn a_connection_ends_when_no_order_gets_through_or_the_prices_come_from_elsewhere() {
    let mut trade = Trade::new("order-reach", "paper");
    let (_, panel) = trade.ticket;
    let choice = trade.choice();
    let broker = trade.broker;
    // The broker is as it was, but the host's node is gone.
    let hand = trade.broker.input(2);
    let graph = trade.desk.app.host.graph_mut();
    let wire = graph.disconnect(hand).unwrap();
    let host = &mut trade.desk.app.host;
    let cut_off = Err(PanelConnectError::Broker(HandOrderError::NotConnected));
    assert_eq!(host.connect_panel_to_broker(&choice), cut_off);
    assert_eq!(host.panel_broker(panel), None);
    trade.is_refused(OrderRefusal::NotConnected);
    let graph = trade.desk.app.host.graph_mut();
    graph.connect(wire, hand).unwrap();
    trade.step();
    trade.step();
    let host = &mut trade.desk.app.host;
    assert_eq!(host.connect_panel_to_broker(&choice), Ok(true));
    assert!(trade.can_buy());
    // The bars start over as they were, which changes nothing.
    trade.start_over();
    trade.step();
    let host = &mut trade.desk.app.host;
    assert_eq!(host.connect_panel_to_broker(&choice), Ok(false));
    trade.step();
    assert!(trade.can_buy());
    // They come from another market, though the broker has all its settings.
    let request = trade.requests("b");
    let bars = (trade.bars, &trade.close);
    rebuild_bars(&mut trade.desk.app.host, bars, vec![1]);
    let host = &mut trade.desk.app.host;
    assert_eq!(host.panel_broker(panel), None);
    let changed = Err(PanelConnectError::Broker(HandOrderError::BrokerChanged));
    assert_eq!(host.connect_panel_to_broker(&choice), changed);
    let not_sent = HandOrderState::NotSent(HandOrderError::BrokerChanged);
    assert_eq!(trade.state(request), Some(not_sent));
    trade.is_refused(OrderRefusal::NotConnected);
    let host = &mut trade.desk.app.host;
    let anew = host.choose_broker(panel, broker).unwrap();
    assert_eq!((anew.panel(), anew.broker()), (panel, broker));
    assert_eq!(host.connect_panel_to_broker(&anew), Ok(true));
    assert!(trade.can_buy());
}

/// Reloads the plugin `plugin` from another build of `package`.
fn reload(trade: &mut Trade, plugin: &str, package: &str) {
    let wasm = wasm(package);
    let permissions = read_manifest(&wasm).unwrap().permissions;
    let approval = Approval {
        asked: permissions.clone(),
        approved: permissions,
    };
    // The same code, in a module that differs.
    let next = with_section(&wasm, "test.build", &[2]).unwrap();
    let host = &mut trade.desk.app.host;
    let rings = rings(host);
    host.begin_reload(plugin, next, &approval).unwrap();
    assert_eq!(finish_after_wakes(host, &rings, 1).len(), 1);
}

#[test]
fn nothing_a_panel_requested_goes_on_in_another_workspace() {
    let mut trade = Trade::with_a_stop("order-workspace");
    let (_, panel) = trade.ticket;
    let saved = trade.desk.app.host.graph().save();
    // One the broker hasn't got, eight for one panel in all, a question, and one for the app.
    let request = trade.requests("b");
    for _ in 1..8 {
        trade.requests("b");
    }
    let question = trade.questions("x");
    trade.key("b");
    trade.desk.app.host.run_loaded(&saved).unwrap();
    let host = &mut trade.desk.app.host;
    assert!(!host.is_stop_question_open(question));
    let over = Err(HandOrderError::QuestionOver);
    assert_eq!(host.remove_asked_stop(question), over);
    let gone = HandOrderState::NotSent(HandOrderError::BrokerGone);
    assert_eq!(trade.state(request), Some(gone));
    assert_eq!(trade.take(), []);
    trade.step();
    assert_eq!(trade.heard(), "", "nothing of the old panel's orders");
    // The eight that waited take no places of the panel that has the id now. Its broker has no
    // bars here, so it isn't ready.
    assert_eq!(trade.connect(), Ok(true));
    assert_eq!(trade.desk.app.host.panel_broker(panel), Some(trade.broker));
    trade.focus();
    trade.key("b");
    let not_ready = PanelOrderOutcome::NotSent(HandOrderError::NotReady);
    assert_eq!(trade.take_one().outcome, not_ready);
}

#[test]
fn another_build_of_the_brokers_plugin_leaves_the_connection() {
    let mut trade = Trade::new("order-broker-reloaded", "paper");
    let (_, panel) = trade.ticket;
    let choice = trade.choice();
    reload(&mut trade, "test.broker", "achart-test-plugin-broker");
    let host = &mut trade.desk.app.host;
    assert_eq!(host.panel_broker(panel), Some(trade.broker));
    assert_eq!(host.connect_panel_to_broker(&choice), Ok(false));
    trade.step();
    trade.step();
    assert!(trade.can_buy());
}

#[test]
fn another_build_of_the_plugin_isnt_connected_by_the_old_choice() {
    let mut trade = Trade::new("order-reloaded", "paper");
    let (_, panel) = trade.ticket;
    let choice = trade.choice();
    reload(&mut trade, TICKET, "achart-test-plugin-ticket");
    let host = &mut trade.desk.app.host;
    assert_eq!(host.panel_broker(panel), None);
    let other = Err(PanelConnectError::PanelChanged);
    assert_eq!(host.connect_panel_to_broker(&choice), other);
    trade.is_refused(OrderRefusal::NotConnected);
    assert_eq!(trade.connect(), Ok(true), "the user chose again");
    let host = &mut trade.desk.app.host;
    assert_eq!(host.connect_panel_to_broker(&choice), other);
    assert_eq!(host.panel_broker(panel), Some(trade.broker), "it stays");
    trade.focus();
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
    let choice = host.choose_broker(second.1, broker).unwrap();
    assert_eq!(host.connect_panel_to_broker(&choice), Ok(true));
    // Held in the second while its window goes behind and comes back: that press is over.
    trade.desk.settle(second.0);
    trade.desk.send(second.0, &press(ON.0, ON.1));
    trade.desk.settle(first.0);
    trade.desk.settle(second.0);
    trade.desk.send(second.0, &release(ON.0, ON.1));
    let host = &mut trade.desk.app.host;
    let refused = host.take_refused_panel_orders(second.1).unwrap();
    assert_eq!((refused.times, refused.latest), (1, OrderRefusal::NoPress));
    assert_eq!(trade.take(), []);
    trade.desk.send(second.0, &press(ON.0, ON.1));
    trade.desk.send(second.0, &release(ON.0, ON.1));
    trade.desk.settle(first.0);
    trade.desk.send(first.0, &press(ON.0, ON.1));
    let orders = trade.take();
    let panels: Vec<NodeId> = orders.iter().map(|order| order.panel).collect();
    assert_eq!(panels, [second.1, first.1], "the oldest first");
    // Disconnecting one leaves the other's alone.
    let host = &mut trade.desk.app.host;
    assert!(host.disconnect_panel(second.1));
    assert!(!host.disconnect_panel(second.1), "already");
    trade.step();
    assert!(trade.holds(1.0));
    let states = orders.iter().map(|order| {
        let PanelOrderOutcome::Requested(request) = order.outcome else {
            panic!("{order:?}");
        };
        trade.state(request)
    });
    let states: Vec<_> = states.collect();
    let gone = HandOrderState::NotSent(HandOrderError::PanelDisconnected);
    assert_eq!(states[0], Some(gone));
    assert!(matches!(states[1], Some(HandOrderState::Answered(_))));
}

#[test]
fn a_stop_goes_only_after_the_user_said_so() {
    for key in ["x", "r"] {
        let mut trade = Trade::with_a_stop(&format!("order-stop-{key}"));
        for (kept, word) in [
            (StopKept::ByUser, "kept"),
            (StopKept::NotAnswered, "not-answered"),
        ] {
            let question = trade.questions(key);
            trade.step();
            assert_eq!(trade.news(), "taken; asking");
            let host = &mut trade.desk.app.host;
            assert!(host.is_stop_question_open(question));
            assert_eq!(host.keep_asked_stop(question, kept), Ok(()));
            assert!(!host.is_stop_question_open(question));
            let over = HandOrderError::QuestionOver;
            assert_eq!(host.remove_asked_stop(question), Err(over));
            assert_eq!(host.keep_asked_stop(question, kept), Err(over));
            trade.step();
            trade.step();
            let expected = format!("taken; asking; not sent: {word}");
            assert_eq!(trade.news(), expected);
            assert_eq!(trade.resting(), 1, "it stays");
            trade.forget_heard();
        }
        let question = trade.questions(key);
        let host = &mut trade.desk.app.host;
        let request = host.remove_asked_stop(question).unwrap();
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
    assert_eq!(host.remove_asked_stop(question), over);
    trade.step();
    assert_eq!(trade.news(), "taken; asking; not sent: not-connected");
    assert_eq!(trade.resting(), 1);
}

#[test]
fn a_question_is_over_once_the_stop_has_changed_or_ended() {
    type Change = fn(&mut Trade);
    let changes: [(&str, &str, Change); 4] = [
        // The user moves it in the app, and that still waits for the broker.
        ("moved", "paper", |trade| {
            let stop = trade.stop();
            trade.app_moves(stop, 60.0);
        }),
        // It protects nothing any more, though the broker lists it as before.
        ("turned", "paper", |trade| {
            let sell = HandOrder::Place(NewOrder::market(-2.0));
            let host = &mut trade.desk.app.host;
            host.order_by_hand(trade.broker, sell).unwrap();
        }),
        // Another panel, the app or the broker itself takes it.
        ("ended", "paper", |trade| {
            let stop = trade.stop();
            let host = &mut trade.desk.app.host;
            host.remove_stop(trade.broker, stop).unwrap();
        }),
        // It still has its name, but closes 2 where the user was asked about 1.
        ("grown", "shared", Trade::start_over),
    ];
    for (what, kind, change) in changes {
        for key in ["x", "f"] {
            let mut trade = Trade::new(&format!("order-stop-{what}-{key}"), kind);
            trade.set_a_stop();
            let question = trade.questions(key);
            trade.step();
            let host = &trade.desk.app.host;
            assert!(host.is_stop_question_open(question), "nothing changed yet");
            change(&mut trade);
            // A request that waits is enough.
            if what == "turned" || what == "grown" {
                trade.step();
            }
            let host = &mut trade.desk.app.host;
            assert!(!host.is_stop_question_open(question), "{what} {key}");
            let over = Err(HandOrderError::QuestionOver);
            assert_eq!(host.remove_asked_stop(question), over, "{what} {key}");
            trade.step();
            trade.step();
            assert_eq!(trade.news(), "taken; asking; not sent: not-answered");
            assert_eq!(trade.resting(), usize::from(what != "ended"), "{what}");
        }
    }
}

#[test]
fn a_question_outlives_a_broker_that_starts_over_as_it_was() {
    let mut trade = Trade::with_a_stop("order-stop-start-over");
    let question = trade.questions("x");
    trade.start_over();
    let host = &trade.desk.app.host;
    assert!(host.is_stop_question_open(question));
    trade.step();
    trade.step();
    let host = &mut trade.desk.app.host;
    assert!(host.is_stop_question_open(question));
    host.remove_asked_stop(question).unwrap();
    trade.step();
    assert_eq!(trade.resting(), 0);
}

#[test]
fn one_question_is_open_for_each_order_and_each_panel() {
    let mut trade = Trade::with_a_stop("order-stop-once");
    let stop = trade.stop();
    // A second panel, which names an order it never heard of from the host.
    let second = stop.time.0 / SECOND;
    let settings = Settings::new().with("tries", 1).with("names", second);
    let first = trade.ticket;
    let other = trade.desk.ticket_unconnected(&settings);
    trade.ticket = other;
    trade.connect().unwrap();
    trade.desk.settle(first.0);
    trade.ticket = first;
    let question = trade.questions("x");
    assert_eq!(trade.questions("x"), question, "the same again");
    // Something else about the same order.
    let too_many = PanelOrderOutcome::NotSent(HandOrderError::TooManyWaiting);
    trade.key("r");
    assert_eq!(trade.take_one().outcome, too_many);
    trade.desk.settle(other.0);
    trade.ticket = other;
    trade.key("r");
    assert_eq!(trade.take_one().outcome, too_many, "from another panel too");
    assert_eq!(trade.questions("x"), question, "and the same joins");
    // One that goes takes only itself out.
    trade.connect_to(None).unwrap();
    assert!(trade.desk.app.host.is_stop_question_open(question));
    trade.connect().unwrap();
    assert_eq!(trade.questions("x"), question);
    let host = &mut trade.desk.app.host;
    host.remove_asked_stop(question).unwrap();
    trade.step();
    trade.step();
    assert_eq!(trade.resting(), 0);
    let (too_many, gone) = ("taken; not sent: too-many", "not sent: not-connected");
    let news = format!("{too_many}; taken; asking; {gone}; taken; asking; sent; answered");
    assert_eq!(sorted(&trade.heard()), sorted(&news));
    trade.ticket = first;
    let news = format!("taken; asking; taken; asking; {too_many}; sent; sent; answered; answered");
    assert_eq!(sorted(&trade.news()), sorted(&news));
    // A panel has one question at a time.
    let mut trade = Trade::with_a_stop("order-stop-one-a-panel");
    trade.questions("x");
    trade.requests("s");
    trade.step();
    trade.step();
    assert_eq!(trade.resting(), 2);
    trade.heard();
    trade.key("x");
    let too_many = PanelOrderOutcome::NotSent(HandOrderError::TooManyWaiting);
    assert_eq!(trade.take_one().outcome, too_many);
}

/// The news in `news`, in the order of their words.
fn sorted(news: &str) -> Vec<&str> {
    let mut news: Vec<&str> = news.split("; ").collect();
    news.sort_unstable();
    news
}

#[test]
fn an_order_that_becomes_a_stop_while_its_cancel_waits_is_asked_about() {
    for ends in ["removed", "disconnected", "reconnected", "late"] {
        let mut trade = Trade::new(&format!("order-late-stop-{ends}"), "shared");
        trade.requests("s");
        trade.step();
        trade.step();
        assert!(trade.holds(0.0));
        trade.forget_heard();
        // Nothing is held, so the order is no stop yet, and the user may cancel it twice. The
        // broker starts over, and holds something once it has.
        let request = trade.requests("x");
        assert_eq!(trade.requests("x"), request, "the same cancel");
        trade.start_over();
        trade.step();
        assert_eq!(trade.state(request), Some(HandOrderState::Waiting));
        assert!(trade.holds(1.0));
        assert_eq!(trade.take(), []);
        let is_gone = ends == "disconnected" || ends == "reconnected";
        if is_gone {
            // It goes on for a panel that is gone, and asks nobody.
            trade.connect_to(None).unwrap();
        }
        if ends == "reconnected" {
            trade.connect().unwrap();
        }
        trade.step();
        let refused = HandOrderState::NotSent(HandOrderError::CancelsStop);
        assert_eq!(trade.state(request), Some(refused));
        if is_gone {
            trade.step();
            let gone = "not sent: not-connected";
            assert_eq!(trade.news(), format!("taken; taken; {gone}; {gone}"));
            assert_eq!(trade.take(), []);
            assert_eq!(trade.resting(), 1);
            continue;
        }
        if ends == "late" {
            // It came up, and the panel is gone before the app asks.
            trade.connect_to(None).unwrap();
            assert_eq!(trade.take(), []);
            assert_eq!(trade.resting(), 1);
            continue;
        }
        let orders = trade.take();
        let outcomes: Vec<_> = orders.iter().map(|order| order.outcome).collect();
        let [
            PanelOrderOutcome::AsksAboutStop(question),
            PanelOrderOutcome::AsksAboutStop(same),
        ] = outcomes[..]
        else {
            panic!("{orders:?}");
        };
        assert_eq!(question, same, "one question for both");
        let order = &orders[0];
        assert_eq!((order.panel, order.broker), (trade.ticket.1, trade.broker));
        let host = &mut trade.desk.app.host;
        assert!(host.is_stop_question_open(question));
        host.remove_asked_stop(question).unwrap();
        trade.step();
        trade.step();
        assert_eq!(trade.resting(), 0);
        let asked = "taken; taken; asking; asking";
        let news = format!("{asked}; sent; sent; answered; answered");
        assert_eq!(sorted(&trade.news()), sorted(&news));
    }
}

/// The change of `stop` that a panel asks for: another price, and maybe a limit.
fn moves(stop: OrderName, price: f64, limit: Option<f64>) -> OrderRequest {
    OrderRequest::Replace {
        order: stop,
        with: NewOrder {
            stop: Some(price),
            limit,
            closes: true,
            until: Some(NewOrder::UNTIL_CANCELLED),
            ..NewOrder::market(-1.0)
        },
    }
}

#[test]
fn a_panel_moves_a_stop_only_closer_without_a_question() {
    let mut trade = Trade::with_a_stop("order-stop-moved");
    let old = trade.stop();
    let far = moves(old, 0.01, None);
    let limited = moves(old, 50.0, Some(49.0));
    for (key, request) in [("f", far), ("l", limited)] {
        trade.key(key);
        let order = trade.take_one();
        assert_eq!(order.request, request);
        let PanelOrderOutcome::AsksAboutStop(question) = order.outcome else {
            panic!("{order:?}");
        };
        let host = &mut trade.desk.app.host;
        host.keep_asked_stop(question, StopKept::ByUser).unwrap();
        trade.step();
        assert_eq!(trade.stop(), old, "{key}");
    }
    trade.key("m");
    let order = trade.take_one();
    assert_eq!(order.request, moves(old, 60.0, None));
    assert!(matches!(order.outcome, PanelOrderOutcome::Requested(_)));
    trade.step();
    trade.step();
    assert_eq!(trade.resting(), 1);
    let closer = trade.stop();
    assert_ne!(closer, old);
    // The app moves it wherever the user drags it.
    let request = trade.app_moves(closer, 0.01);
    trade.step();
    assert!(matches!(
        trade.state(request),
        Some(HandOrderState::Answered(_))
    ));
    // A stop that has a limit already keeps it, or the user is asked, though without it the stop
    // would fill more surely.
    let mut trade = Trade::with_a_stop("order-stop-limited");
    let question = trade.questions("l");
    let host = &mut trade.desk.app.host;
    host.remove_asked_stop(question).unwrap();
    trade.step();
    trade.step();
    let limited = trade.stop();
    trade.key("l");
    let order = trade.take_one();
    assert_eq!(order.request, moves(limited, 50.0, Some(49.0)));
    assert!(matches!(order.outcome, PanelOrderOutcome::Requested(_)));
    trade.step();
    trade.step();
    let limited = trade.stop();
    trade.key("m");
    let order = trade.take_one();
    assert_eq!(order.request, moves(limited, 60.0, None));
    assert!(matches!(order.outcome, PanelOrderOutcome::AsksAboutStop(_)));
}

#[test]
fn a_yes_holds_only_for_the_stop_as_the_question_showed_it() {
    type Change = fn(&mut Trade);
    let changes: [(&str, &str, Change); 3] = [
        ("grown", "shared", Trade::start_over),
        ("moved", "paper", |trade| {
            let stop = trade.stop();
            trade.app_moves(stop, 60.0);
        }),
        ("ended", "paper", |trade| {
            // The broker is built again, and knows nothing of what it had.
            trade.desk.app.host.restart(trade.broker).unwrap();
        }),
    ];
    for (what, kind, change) in changes {
        for key in ["x", "f"] {
            let mut trade = Trade::new(&format!("order-yes-{what}-{key}"), kind);
            trade.set_a_stop();
            let question = trade.questions(key);
            let host = &mut trade.desk.app.host;
            let request = host.remove_asked_stop(question).unwrap();
            // After the yes, and before the row.
            change(&mut trade);
            for _ in 0..4 {
                trade.step();
            }
            let over = HandOrderState::NotSent(HandOrderError::QuestionOver);
            let gone = HandOrderState::NotSent(HandOrderError::UnknownOrder);
            let state = trade.state(request).unwrap();
            let word = match (what, key) {
                ("ended", "x") => {
                    assert!(matches!(state, HandOrderState::AlreadyEnded(_)));
                    "already ended"
                }
                ("ended", _) => {
                    assert_eq!(state, gone);
                    "not sent: no-such-order"
                }
                _ => {
                    assert_eq!(state, over, "{what} {key}");
                    "not sent: not-answered"
                }
            };
            assert_eq!(trade.news(), format!("taken; asking; {word}"));
            assert_eq!(trade.resting(), usize::from(what != "ended"));
        }
    }
}

#[test]
fn a_change_that_goes_out_just_before_ends_the_yes_to_another() {
    let mut trade = Trade::with_a_stop("order-yes-same-step");
    let stop = trade.stop();
    // The question shows the stop with the user's own change on its way.
    let own = trade.app_moves(stop, 60.0);
    let question = trade.questions("r");
    let host = &mut trade.desk.app.host;
    let request = host.remove_asked_stop(question).unwrap();
    trade.step();
    assert!(matches!(
        trade.state(own),
        Some(HandOrderState::Answered(_))
    ));
    let over = HandOrderState::NotSent(HandOrderError::QuestionOver);
    assert_eq!(trade.state(request), Some(over));
    assert_eq!(trade.resting(), 1, "the moved stop");
}

#[test]
fn a_yes_beside_a_cancel_that_waits_has_limits_of_its_own() {
    for changes in [false, true] {
        let mut trade = Trade::new(&format!("order-yes-beside-{changes}"), "shared");
        trade.requests("s");
        trade.step();
        trade.step();
        trade.heard();
        // Nothing is held yet, so this one needs no question.
        let waits = trade.requests("x");
        let buy = HandOrder::Place(NewOrder::market(1.0));
        let host = &mut trade.desk.app.host;
        host.order_by_hand(trade.broker, buy).unwrap();
        let question = trade.questions("x");
        let host = &mut trade.desk.app.host;
        let yes = host.remove_asked_stop(question).unwrap();
        assert_ne!(yes, waits);
        if changes {
            trade.start_over();
            trade.step();
        }
        trade.step();
        let state = trade.state(yes).unwrap();
        if changes {
            let over = HandOrderState::NotSent(HandOrderError::QuestionOver);
            assert_eq!(state, over);
            let is_stop = HandOrderState::NotSent(HandOrderError::CancelsStop);
            assert_eq!(trade.state(waits), Some(is_stop), "which asks anew");
            assert_eq!(trade.take().len(), 1);
        } else {
            assert!(matches!(state, HandOrderState::Answered(_)));
        }
        assert_eq!(trade.resting(), usize::from(changes));
    }
}

#[test]
fn a_yes_waits_for_the_broker_only_for_ten_seconds() {
    for key in ["x", "f"] {
        let mut trade = Trade::with_a_stop(&format!("order-yes-late-{key}"));
        let question = trade.questions(key);
        let host = &mut trade.desk.app.host;
        let request = host.remove_asked_stop(question).unwrap();
        for _ in 0..10 {
            trade.start_over();
            trade.step();
            assert_eq!(trade.state(request), Some(HandOrderState::Waiting));
        }
        trade.start_over();
        trade.step();
        let late = HandOrderState::NotSent(HandOrderError::TooLate);
        assert_eq!(trade.state(request), Some(late));
        trade.step();
        trade.step();
        assert_eq!(trade.news(), "taken; asking; not sent: late");
        assert_eq!(trade.resting(), 1);
    }
}

#[test]
fn remove_does_nothing_while_the_broker_has_said_nothing() {
    let mut trade = Trade::with_a_stop("order-yes-not-ready");
    let question = trade.questions("x");
    trade.desk.app.host.restart(trade.broker).unwrap();
    let host = &mut trade.desk.app.host;
    let not_ready = Err(HandOrderError::NotReady);
    assert_eq!(host.remove_asked_stop(question), not_ready);
    assert_eq!(host.remove_asked_stop(question), not_ready, "it stays open");
    assert!(host.is_stop_question_open(question));
    // Once it speaks, it knows no such order, so the question is over.
    trade.step();
    trade.step();
    let host = &mut trade.desk.app.host;
    assert!(!host.is_stop_question_open(question));
    let over = Err(HandOrderError::QuestionOver);
    assert_eq!(host.remove_asked_stop(question), over);
}

/// A trade with a stop, and a second ticket that names it. The first is the one in use.
fn with_two_tickets(test: &str) -> (Trade, (WindowKey, NodeId)) {
    let mut trade = Trade::with_a_stop(test);
    let named = trade.stop().time.0 / SECOND;
    let settings = Settings::new().with("tries", 1).with("names", named);
    let first = trade.ticket;
    let second = trade.desk.ticket_unconnected(&settings);
    trade.ticket = second;
    trade.connect().unwrap();
    trade.ticket = first;
    trade.desk.settle(first.0);
    (trade, second)
}

#[test]
fn a_change_goes_out_as_long_as_one_panel_that_asked_is_connected() {
    for both_leave in [false, true] {
        let (mut trade, second) = with_two_tickets(&format!("order-shared-yes-{both_leave}"));
        let first = trade.ticket;
        let question = trade.questions("r");
        trade.ticket = second;
        trade.desk.settle(second.0);
        assert_eq!(trade.questions("r"), question);
        let host = &mut trade.desk.app.host;
        let request = host.remove_asked_stop(question).unwrap();
        assert!(host.disconnect_panel(first.1));
        if both_leave {
            assert!(host.disconnect_panel(second.1));
        }
        trade.step();
        trade.step();
        let gone = "taken; asking; not sent: not-connected";
        let state = trade.state(request).unwrap();
        if both_leave {
            let ended = HandOrderState::NotSent(HandOrderError::PanelDisconnected);
            assert_eq!(state, ended);
            assert_eq!(trade.heard(), gone);
        } else {
            assert!(matches!(state, HandOrderState::Answered(_)));
            assert_eq!(trade.heard(), "taken; asking; sent; answered");
        }
        trade.ticket = first;
        assert_eq!(trade.news(), gone);
    }
}

#[test]
fn two_changes_of_one_stop_are_two_questions() {
    let (mut trade, second) = with_two_tickets("order-two-changes");
    // Both ask about the same stop as it is, and want something else in its place.
    trade.questions("f");
    trade.ticket = second;
    trade.desk.settle(second.0);
    trade.key("l");
    let too_many = PanelOrderOutcome::NotSent(HandOrderError::TooManyWaiting);
    assert_eq!(trade.take_one().outcome, too_many);
}

#[test]
fn the_orders_of_one_panel_that_wait_hold_up_no_other() {
    let (mut trade, second) = with_two_tickets("order-eight-each");
    for _ in 0..8 {
        trade.requests("b");
    }
    trade.key("b");
    let too_many = PanelOrderOutcome::NotSent(HandOrderError::TooManyWaiting);
    assert_eq!(trade.take_one().outcome, too_many);
    trade.ticket = second;
    trade.desk.settle(second.0);
    trade.requests("b");
}

#[test]
fn a_yes_goes_out_beside_orders_that_have_nothing_to_do_with_the_stop() {
    let mut trade = Trade::with_a_stop("order-yes-unrelated");
    let question = trade.questions("x");
    let host = &mut trade.desk.app.host;
    let request = host.remove_asked_stop(question).unwrap();
    let entry = HandOrder::Place(NewOrder {
        limit: Some(90.0),
        until: Some(NewOrder::UNTIL_CANCELLED),
        ..NewOrder::market(1.0)
    });
    host.order_by_hand(trade.broker, entry).unwrap();
    trade.step();
    assert!(matches!(
        trade.state(request),
        Some(HandOrderState::Answered(_))
    ));
    assert_eq!(trade.resting(), 1, "the entry");
}

#[test]
fn a_change_the_user_takes_back_ends_a_yes_too() {
    let mut trade = Trade::with_a_stop("order-yes-taken-back");
    let stop = trade.stop();
    let own = trade.app_moves(stop, 60.0);
    // The question shows the stop with that change on its way.
    let question = trade.questions("r");
    let host = &mut trade.desk.app.host;
    let request = host.remove_asked_stop(question).unwrap();
    assert!(host.withdraw_hand_order(own));
    trade.step();
    let over = HandOrderState::NotSent(HandOrderError::QuestionOver);
    assert_eq!(trade.state(request), Some(over));
    assert_eq!(trade.stop(), stop);
}

#[test]
fn a_new_choice_connects_right_after_the_broker_changed() {
    let mut trade = Trade::new("order-choice-anew", "paper");
    let (_, panel) = trade.ticket;
    let broker = trade.broker;
    change_market(&mut trade.desk.app.host, broker);
    // Nothing has looked at the old connection since.
    assert_eq!(trade.connect(), Ok(true));
    assert_eq!(trade.desk.app.host.panel_broker(panel), Some(broker));
    trade.step();
    trade.step();
    assert!(trade.can_buy());
}

#[test]
fn a_panel_with_a_question_cant_join_another() {
    let mut trade = Trade::with_a_stop("order-stop-joins-second");
    trade.questions("x");
    trade.requests("s");
    trade.step();
    trade.step();
    trade.heard();
    // The newer of the two stops, which another panel is asked about.
    let rows = trade.desk.app.host.graph().output(trade.broker.output(2));
    let ColumnValues::Timestamp(times) = &rows.unwrap().column("time").unwrap().values else {
        panic!("times");
    };
    let named = times[1].0 / SECOND;
    let settings = Settings::new().with("tries", 1).with("names", named);
    let first = trade.ticket;
    trade.ticket = trade.desk.ticket_unconnected(&settings);
    trade.connect().unwrap();
    trade.desk.settle(trade.ticket.0);
    trade.questions("x");
    trade.ticket = first;
    trade.desk.settle(first.0);
    trade.key("x");
    let too_many = PanelOrderOutcome::NotSent(HandOrderError::TooManyWaiting);
    assert_eq!(trade.take_one().outcome, too_many);
}

#[test]
fn a_choice_from_another_host_connects_nothing() {
    let other = Trade::new("order-other-host", "paper").choice();
    let mut trade = Trade::new("order-this-host", "paper");
    assert_eq!(other.panel(), trade.ticket.1, "the ids are the same");
    assert_eq!(other.broker(), trade.broker);
    trade.connect_to(None).unwrap();
    let host = &mut trade.desk.app.host;
    let refused = Err(PanelConnectError::PanelChanged);
    assert_eq!(host.connect_panel_to_broker(&other), refused);
    trade.is_refused(OrderRefusal::NotConnected);
    assert!(trade.connect().unwrap());
    assert!(trade.can_buy());
    // Nor does its question answer one here.
    let other = Trade::with_a_stop("order-other-question").questions("x");
    let mut trade = Trade::with_a_stop("order-this-question");
    let question = trade.questions("x");
    let host = &mut trade.desk.app.host;
    assert!(!host.is_stop_question_open(other));
    let over = Err(HandOrderError::QuestionOver);
    assert_eq!(host.remove_asked_stop(other), over);
    assert!(host.is_stop_question_open(question));
}

#[test]
fn a_clock_that_is_set_back_gives_an_order_no_more_time() {
    // Each stretch of time that passes, in milliseconds, and how far the clock is set back after.
    let cases: [&[(u64, i64)]; 3] = [
        &[(9_000, 8), (1_001, 0)],
        &[(4_000, 3), (4_000, 3), (2_001, 0)],
        &[(9_000, 8), (1_000, 0)],
    ];
    for (index, stretches) in cases.into_iter().enumerate() {
        let is_in_time = index == 2;
        for taken_first in [true, false] {
            let mut trade = Trade::new(&format!("order-set-back-{index}-{taken_first}"), "paper");
            trade.key("b");
            if taken_first {
                assert_eq!(trade.take().len(), 1);
            }
            for &(passed, back) in stretches {
                trade.desk.wait(passed);
                let passed = i64::try_from(passed).unwrap() * 1_000_000;
                trade.wall.set(trade.wall.get() + passed - back * SECOND);
            }
            let _late = trade.take();
            for _ in 0..3 {
                trade.step_at_once();
            }
            assert!(trade.holds(f64::from(u8::from(is_in_time))), "{index}");
            let news = if is_in_time {
                "sent; answered"
            } else {
                "not sent: late"
            };
            assert_eq!(trade.heard(), format!("taken; {news}"), "{index}");
        }
    }
}

#[test]
fn a_stop_stays_when_the_broker_refuses_what_should_take_its_place_or_fails() {
    let mut trade = Trade::with_a_stop("order-stop-refused");
    let old = trade.stop();
    let question = trade.questions("n");
    let host = &mut trade.desk.app.host;
    host.remove_asked_stop(question).unwrap();
    trade.step();
    trade.step();
    assert_eq!(trade.news(), "taken; asking; sent; answered");
    assert_eq!(trade.stop(), old);
    // A step that fails, in which the cancel went out.
    let mut trade = Trade::with_a_stop("order-stop-failed");
    let question = trade.questions("x");
    let host = &mut trade.desk.app.host;
    host.remove_asked_stop(question).unwrap();
    trade.close.set(-1.0);
    let bars = trade.bars;
    let host = &mut trade.desk.app.host;
    host.graph_mut().wake(bars);
    trade.now += 1;
    assert!(host.step(Timestamp(trade.now * SECOND)).is_err());
    trade.close.set(100.0);
    trade.step();
    trade.step();
    assert_eq!(trade.news(), "taken; asking; sent; unknown");
    assert_eq!(trade.resting(), 1);
    // The user can ask again.
    let question = trade.questions("x");
    let host = &mut trade.desk.app.host;
    host.remove_asked_stop(question).unwrap();
    trade.step();
    assert_eq!(trade.resting(), 0);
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
    // As the plugin said it, which reaches beyond the panel.
    assert_eq!(order.anchor, Some(rect(-3.0, -2.0, 10.0, 10.0)));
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
    let in_popover = rect(35.0, AREA.height + 5.0, 10.0, 10.0);
    assert_eq!(order.anchor, Some(in_popover));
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

/// Switches the strategy of the broker off with `switch`, and checks that the ticket still orders
/// there, and that the strategy does only once it is on again.
#[track_caller]
fn orders_while_the_strategy_is_off(test: &str, switch: impl Fn(&mut Trade)) {
    let mut trade = Trade::unconnected(test, "paper", &Settings::new().with("tries", 1));
    let graph = trade.desk.app.host.graph_mut();
    let strategy = graph.add_node(Box::new(Strategy { limit: None }), native("strategy"));
    let orders = trade.broker.input(1);
    graph.connect(strategy.output(0), orders).unwrap();
    trade.step();
    assert_eq!(trade.connect(), Ok(true));
    let strategy_buys = |trade: &mut Trade| {
        trade.desk.app.host.graph_mut().wake(strategy);
        trade.step();
    };
    strategy_buys(&mut trade);
    assert!(trade.holds(1.0), "the strategy trades");

    switch(&mut trade);
    let host = &trade.desk.app.host;
    assert_eq!(host.strategy_is_on(trade.broker), Ok(false));
    strategy_buys(&mut trade);
    assert!(trade.holds(1.0), "the strategy is off");
    let request = trade.requests("b");
    strategy_buys(&mut trade);
    assert!(trade.holds(2.0), "only the ticket's order");
    let state = trade.state(request);
    assert!(
        matches!(state, Some(HandOrderState::Answered(_))),
        "{state:?}"
    );

    let host = &mut trade.desk.app.host;
    host.switch_strategy_on(trade.broker).unwrap();
    strategy_buys(&mut trade);
    assert!(trade.holds(3.0), "the strategy trades again");
}

#[test]
fn a_panel_orders_while_the_strategy_is_switched_off() {
    orders_while_the_strategy_is_off("order-switched-off", |trade| {
        let host = &mut trade.desk.app.host;
        let done = host.switch_strategy_off(trade.broker);
        assert_eq!(done, Ok(SwitchedOff::Now));
    });
}

#[test]
fn a_panel_orders_after_every_strategy_was_switched_off() {
    orders_while_the_strategy_is_off("order-all-switched-off", |trade| {
        let done = trade.desk.app.host.switch_all_strategies_off();
        assert_eq!(done, [(trade.broker, Ok(SwitchedOff::Now))]);
    });
}
