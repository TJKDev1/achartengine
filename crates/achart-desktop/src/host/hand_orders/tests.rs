//! Orders by hand through a real plugin's gate, with the test broker (`achart-test-plugin-broker`).

use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;

use achart_abi::{Settings, SettingsCodec as _};
use achart_core::{
    Change, ChartId, Column, ColumnSpec, ColumnType, ColumnValues, ConnectError, Context, Dataset,
    Graph, HostEdit, Input, InputPort, Node, NodeDescription, NodeError, NodeId, Owner, Schema,
    SchemaMismatch, Timestamp, Validity,
};
use achart_draw::theme::About;
use achart_host::{HAND_ORDERS_KIND, HandOrdersNode, HandOrdersOutbox};

use super::check::{Listed, OnItsWay, Position, Resting, check_new};
use super::origin::Origin;
use super::ports::{feeding_node, flag, number, open_row, times};
use super::{
    HandOrder, HandOrderError, HandOrderRequest, HandOrderState, MAX_REMEMBERED, MAX_WAITING,
    NewOrder, OrderName, Request, node_description,
};
use crate::host::tests::test_broker::{Bars, SECOND, add_broker, add_viewer, load_broker, native};
use crate::host::tests::{host, sources};
use crate::tests::empty_folder;
use crate::{BrokerPorts, Host, ShareExportError};

/// An order at the market for one unit.
const MARKET: NewOrder = NewOrder::market(1.0);

/// A buy that rests below the market.
const LIMIT: NewOrder = NewOrder {
    limit: Some(90.0),
    ..MARKET
};

/// [`LIMIT`] at a better price.
const MOVED: NewOrder = NewOrder {
    limit: Some(91.0),
    ..MARKET
};

/// A stop that sells the unit again.
const STOP: NewOrder = NewOrder {
    quantity: -1.0,
    stop: Some(95.0),
    closes: true,
    until: Some(NewOrder::UNTIL_CANCELLED),
    ..MARKET
};

/// Passes on what it reads.
#[derive(Debug)]
struct Relay;

impl Node for Relay {
    fn inputs(&self) -> Vec<Schema> {
        Bars::new(&Rc::default()).outputs()
    }

    fn outputs(&self) -> Vec<Schema> {
        self.inputs()
    }

    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(inputs.iter().map(|input| input.changes.to_vec()).collect())
    }
}

/// A host with the test broker, fed by a source of bars, and the user's node for it.
struct Desk {
    host: Host,
    bars: NodeId,
    broker: NodeId,
    close: Rc<Cell<f64>>,
    /// The step's clock, in seconds.
    now: i64,
    /// The wall clock, in nanoseconds.
    wall: Rc<Cell<i64>>,
}

/// A broker with its bars, for tests elsewhere in the crate too.
pub(crate) struct Market {
    pub(crate) bars: NodeId,
    pub(crate) broker: NodeId,
    pub(crate) close: Rc<Cell<f64>>,
    /// The wall clock, in nanoseconds.
    pub(crate) wall: Rc<Cell<i64>>,
}

impl Market {
    /// Adds a test broker of `kind` to `host`, without the host's node for orders by hand.
    pub(crate) fn new(host: &mut Host, kind: &str) -> Self {
        let wall = Rc::new(Cell::new(0));
        let clock = Rc::clone(&wall);
        host.hand_orders.clock = Rc::new(move || clock.get());
        load_broker(host);
        let close = Rc::new(Cell::new(100.0));
        let bars = host
            .graph_mut()
            .add_node(Box::new(Bars::new(&close)), native("bars"));
        let broker = add_broker(host, kind);
        let graph = host.graph_mut();
        graph.connect(bars.output(0), broker.input(0)).unwrap();
        Self {
            bars,
            broker,
            close,
            wall,
        }
    }
}

/// Gives `broker` a setting it ignores, so it is another one for the host.
pub(crate) fn change_market(host: &mut Host, broker: NodeId) {
    let next = description("paper", "another");
    host.with_factory(|graph, factory| graph.replace(broker, next, factory))
        .unwrap();
}

/// Builds the source `bars`, whose close is `close`, again with `settings`.
pub(crate) fn rebuild_bars(
    host: &mut Host,
    (bars, close): (NodeId, &Rc<Cell<f64>>),
    settings: Vec<u8>,
) {
    let next = NodeDescription {
        settings,
        ..native("bars")
    };
    let close = Rc::clone(close);
    let mut build = move |_: &NodeDescription| {
        let node: Box<dyn Node> = Box::new(Bars::new(&close));
        Ok(node)
    };
    host.graph_mut().replace(bars, next, &mut build).unwrap();
}

impl Desk {
    /// The desk after two steps, so the broker runs.
    fn new(test: &str, kind: &str) -> Self {
        let mut desk = Self::without_node(test, kind);
        desk.host.connect_hand_orders(desk.broker).unwrap();
        desk.step();
        desk.step();
        desk
    }

    /// The desk before its first step, without the host's node.
    fn without_node(test: &str, kind: &str) -> Self {
        let mut host = host(&empty_folder(test));
        let Market {
            bars,
            broker,
            close,
            wall,
        } = Market::new(&mut host, kind);
        Self {
            host,
            bars,
            broker,
            close,
            now: 0,
            wall,
        }
    }

    /// Puts a [`Relay`] between the bars and the broker.
    fn relay(&mut self) {
        let description = native("relay");
        let (bars, broker) = (self.bars.output(0), self.broker.input(0));
        let graph = self.host.graph_mut();
        let relay = graph.add_node(Box::new(Relay), description);
        graph.disconnect(broker).unwrap();
        graph.connect(bars, relay.input(0)).unwrap();
        graph.connect(relay.output(0), broker).unwrap();
        self.step();
        self.step();
    }

    /// Connects a [`Strategy`] that buys at `limit`, or at the market, whenever it is woken.
    fn strategy(&mut self, limit: Option<f64>) -> NodeId {
        let description = native("strategy");
        let graph = self.host.graph_mut();
        let strategy = graph.add_node(Box::new(Strategy { limit }), description);
        graph
            .connect(strategy.output(0), self.broker.input(1))
            .unwrap();
        self.step();
        self.step();
        strategy
    }

    /// Feeds input `to` from a new source of bars, which the desk then wakes in place of the old
    /// one.
    fn feed_anew(&mut self, to: InputPort) {
        let bars = Box::new(Bars::new(&self.close));
        let graph = self.host.graph_mut();
        self.bars = graph.add_node(bars, native("bars"));
        graph.disconnect(to).unwrap();
        graph.connect(self.bars.output(0), to).unwrap();
    }

    /// Builds the bars again with `settings`.
    fn rebuild_bars(&mut self, settings: Vec<u8>) {
        rebuild_bars(&mut self.host, (self.bars, &self.close), settings);
    }

    /// Steps a second later, with a new bar. A broker that fails is no error here.
    fn step(&mut self) {
        self.now += 1;
        self.wall.set(self.wall.get() + SECOND);
        self.host.graph_mut().wake(self.bars);
        let _failed = self.host.step(Timestamp(self.now * SECOND));
    }

    fn ask(&mut self, order: HandOrder) -> Result<HandOrderRequest, HandOrderError> {
        self.host.order_by_hand(self.broker, order)
    }

    fn state(&self, request: HandOrderRequest) -> HandOrderState {
        self.host.hand_order_state(request).unwrap()
    }

    /// Asks for `order`, steps, and returns the name under which the broker answered it.
    #[track_caller]
    fn sent(&mut self, order: HandOrder) -> OrderName {
        let request = self.ask(order).unwrap();
        assert_eq!(self.state(request), HandOrderState::Waiting);
        self.step();
        let HandOrderState::Answered(name) = self.state(request) else {
            panic!("{:?}", self.state(request));
        };
        name
    }

    /// What the host keeps of `request`.
    fn request(&mut self, request: HandOrderRequest) -> &mut Request {
        self.host.hand_orders.requests.get_mut(&request).unwrap()
    }

    /// Asks for `order`, steps, and returns the request and the name under which it went out
    /// without an answer.
    #[track_caller]
    fn went_out(&mut self, order: HandOrder) -> (HandOrderRequest, OrderName) {
        let request = self.ask(order).unwrap();
        self.step();
        let HandOrderState::Sent(name) = self.state(request) else {
            panic!("{:?}", self.state(request));
        };
        (request, name)
    }

    /// Places [`SELL`] or [`LIMIT`], on the side of `with`, and replaces it by `with`, about which
    /// the broker, a mute one, says nothing. Returns the first order and the request to replace it.
    fn moved_without_an_answer(&mut self, with: NewOrder) -> (OrderName, HandOrderRequest) {
        self.close.set(1000.0);
        let first = if with.quantity > 0.0 { LIMIT } else { SELL };
        let order = self.sent(HandOrder::Place(first));
        self.close.set(100.0);
        self.step();
        let request = self.ask(HandOrder::Replace { order, with }).unwrap();
        self.step();
        assert!(matches!(self.state(request), HandOrderState::Sent(_)));
        (order, request)
    }

    fn output(&self, port: usize) -> &Dataset {
        self.host.graph().output(self.broker.output(port)).unwrap()
    }

    /// The time and id of each order that rests, with whether it is a strategy's.
    fn open(&self) -> Vec<OrderName> {
        let open = self.output(2);
        let times = times(open, "time").unwrap();
        let ColumnValues::I64(ids) = &open.column("id").unwrap().values else {
            panic!("ids");
        };
        (times.iter().zip(ids).enumerate())
            .map(|(row, (&time, &id))| OrderName {
                strategy: flag(open, "strategy", row).unwrap(),
                time,
                id,
            })
            .collect()
    }

    fn position(&self) -> f64 {
        let rows = self.output(3);
        number(rows, "position", rows.row_count() - 1).unwrap()
    }

    /// The times of the rows the host's node has written.
    fn written(&self) -> Vec<i64> {
        let wires = self.host.graph().connections(self.broker);
        let hand = wires.iter().find(|wire| wire.to == self.broker.input(2));
        let rows = self.host.graph().output(hand.unwrap().from).unwrap();
        let times = times(rows, "time").unwrap();
        times.iter().map(|time| time.0).collect()
    }
}

/// The test broker of `kind` for `market`, a setting it ignores.
fn description(kind: &str, market: &str) -> NodeDescription {
    let settings = Settings::new().with("kind", kind).with("market", market);
    NodeDescription {
        kind: "test.broker".into(),
        settings: settings.encode().unwrap(),
        settings_version: 1,
    }
}

/// An order by hand placed at step `second` with id 0.
const fn by_hand(second: i64) -> OrderName {
    OrderName {
        strategy: false,
        time: Timestamp(second * SECOND),
        id: 0,
    }
}

#[test]
fn a_market_order_reaches_the_broker_and_changes_the_position() {
    let mut desk = Desk::new("hand-market", "paper");
    assert_eq!(desk.position().to_bits(), 0.0_f64.to_bits());
    let name = desk.sent(HandOrder::Place(MARKET));
    assert_eq!(name, by_hand(3), "the step in which the user asked");
    assert_eq!(desk.position().to_bits(), 1.0_f64.to_bits());
    let answers = desk.output(1);
    assert_eq!(times(answers, "order"), Some(&[name.time][..]));
    assert_eq!(desk.output(0).row_count(), 0, "nothing for the strategy");
    for _ in 0..3 {
        desk.step();
    }
    assert_eq!(desk.position().to_bits(), 1.0_f64.to_bits(), "once");
}

#[test]
fn a_resting_order_is_replaced_and_cancelled_by_its_name() {
    let mut desk = Desk::new("hand-replace", "paper");
    let first = desk.sent(HandOrder::Place(LIMIT));
    assert_eq!(desk.open(), [first]);
    let second = desk.sent(HandOrder::Replace {
        order: first,
        with: NewOrder {
            limit: Some(91.0),
            ..LIMIT
        },
    });
    assert_eq!(second, by_hand(4));
    assert_eq!(desk.open(), [second]);
    assert_eq!(desk.sent(HandOrder::Cancel(second)), second);
    assert_eq!(desk.open(), []);
    let unknown = desk.ask(HandOrder::Cancel(second));
    assert_eq!(unknown, Err(HandOrderError::UnknownOrder));
}

#[test]
fn two_orders_in_one_step_have_a_name_each() {
    let mut desk = Desk::new("hand-two", "paper");
    let requests = [LIMIT, LIMIT].map(|order| desk.ask(HandOrder::Place(order)).unwrap());
    desk.step();
    let later = OrderName {
        time: Timestamp(3 * SECOND + 1),
        ..by_hand(3)
    };
    assert_eq!(
        requests.map(|request| desk.state(request)),
        [by_hand(3), later].map(HandOrderState::Answered)
    );
    assert_eq!(desk.open(), [by_hand(3), later]);
}

/// `order` with a stop-loss and a target.
const fn with(order: NewOrder, stop_loss: Option<f64>, take_profit: Option<f64>) -> NewOrder {
    NewOrder {
        stop_loss,
        take_profit,
        ..order
    }
}

const SELL: NewOrder = NewOrder {
    quantity: -1.0,
    ..LIMIT
};

#[test]
fn a_stop_loss_and_a_target_are_on_their_sides_of_the_price() {
    use HandOrderError::WrongSide;
    // A buy above 100 that may pay 105: its stop-loss has to be below both.
    let above = NewOrder {
        stop: Some(100.0),
        limit: Some(105.0),
        ..MARKET
    };
    let sell_now = NewOrder::market(-1.0);
    let cases = [
        (MARKET, Ok(())),
        (with(MARKET, Some(80.0), Some(120.0)), Ok(())),
        (with(MARKET, Some(120.0), Some(80.0)), Err(WrongSide)),
        (with(MARKET, Some(80.0), Some(80.0)), Err(WrongSide)),
        (with(sell_now, Some(120.0), Some(80.0)), Ok(())),
        (with(sell_now, Some(80.0), Some(80.0)), Err(WrongSide)),
        (with(sell_now, Some(80.0), Some(120.0)), Err(WrongSide)),
        (with(LIMIT, Some(80.0), Some(120.0)), Ok(())),
        (with(LIMIT, Some(90.0), None), Err(WrongSide)),
        (with(LIMIT, None, Some(90.0)), Err(WrongSide)),
        (with(SELL, Some(120.0), Some(80.0)), Ok(())),
        (with(SELL, Some(80.0), None), Err(WrongSide)),
        (with(SELL, None, Some(120.0)), Err(WrongSide)),
        (with(above, Some(99.0), None), Ok(())),
        (with(above, Some(102.0), None), Err(WrongSide)),
        (with(above, None, Some(102.0)), Err(WrongSide)),
        // The target beside a stop is the position's: a stop that sells has it above.
        (STOP, Ok(())),
        (with(STOP, None, Some(120.0)), Ok(())),
        (with(STOP, None, Some(90.0)), Err(WrongSide)),
    ];
    for (order, expected) in cases {
        assert_eq!(check_new(order), expected, "{order:?}");
    }
}

#[test]
fn a_closing_order_has_no_stop_loss_and_a_target_only_as_a_stop() {
    let closing = NewOrder {
        closes: true,
        ..SELL
    };
    assert_eq!(check_new(closing), Ok(()));
    assert_eq!(
        check_new(with(closing, None, Some(120.0))),
        Err(HandOrderError::TargetOnClosing)
    );
    for order in [closing, STOP] {
        assert_eq!(
            check_new(with(order, Some(120.0), None)),
            Err(HandOrderError::StopLossOnClosing)
        );
    }
}

#[test]
fn every_number_of_an_order_is_finite_and_it_has_a_size() {
    let sized = |quantity| NewOrder { quantity, ..MARKET };
    for none in [0.0, -0.0] {
        assert_eq!(check_new(sized(none)), Err(HandOrderError::NoSize));
    }
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let limit = NewOrder {
            limit: Some(bad),
            ..MARKET
        };
        let stop = NewOrder {
            stop: Some(bad),
            ..MARKET
        };
        let exits = [with(MARKET, Some(bad), None), with(MARKET, None, Some(bad))];
        for order in [sized(bad), limit, stop].into_iter().chain(exits) {
            assert_eq!(
                check_new(order),
                Err(HandOrderError::NotANumber),
                "{order:?}"
            );
        }
    }
    let mut desk = Desk::new("hand-numbers", "paper");
    let refused = Err(HandOrderError::NotANumber);
    assert_eq!(desk.ask(HandOrder::Place(sized(f64::NAN))), refused);
    let order = desk.sent(HandOrder::Place(LIMIT));
    let with = sized(f64::NAN);
    assert_eq!(desk.ask(HandOrder::Replace { order, with }), refused);
}

#[test]
fn a_stop_that_protects_the_position_is_not_cancelled_without_asking() {
    let mut desk = Desk::new("hand-stop", "paper");
    let entry = NewOrder {
        stop: Some(110.0),
        ..MARKET
    };
    let entry = desk.sent(HandOrder::Place(entry));
    assert_eq!(
        desk.sent(HandOrder::Cancel(entry)),
        entry,
        "without a position, a stop price alone makes no stop"
    );
    desk.sent(HandOrder::Place(MARKET));
    let stop = desk.sent(HandOrder::Place(STOP));
    // One the broker doesn't mark as closing, which makes the position smaller all the same.
    let unmarked = desk.sent(HandOrder::Place(NewOrder {
        closes: false,
        ..STOP
    }));
    for order in [stop, unmarked] {
        let cancelled = desk.ask(HandOrder::Cancel(order));
        assert_eq!(cancelled, Err(HandOrderError::CancelsStop));
        let replace = |with| HandOrder::Replace { order, with };
        let limit = NewOrder {
            limit: Some(120.0),
            stop: None,
            ..STOP
        };
        let unmarked = NewOrder {
            closes: false,
            ..STOP
        };
        // One that protects next to nothing, and one that ends with this bar.
        let tiny = NewOrder {
            quantity: -0.0001,
            ..STOP
        };
        let short_lived = NewOrder {
            until: Some(Timestamp(SECOND)),
            ..STOP
        };
        for with in [limit, unmarked, MARKET, tiny, short_lived] {
            assert_eq!(desk.ask(replace(with)), Err(HandOrderError::ReplacesStop));
        }
    }
    let moved = desk.sent(HandOrder::Replace {
        order: stop,
        with: NewOrder {
            stop: Some(97.0),
            ..STOP
        },
    });
    assert_eq!(desk.open(), [unmarked, moved], "a stop may move");
    let larger = desk.sent(HandOrder::Place(NewOrder {
        stop: Some(110.0),
        ..MARKET
    }));
    assert_eq!(
        desk.sent(HandOrder::Cancel(larger)),
        larger,
        "one that makes the position larger protects nothing"
    );
}

#[test]
fn an_order_in_its_last_bar_goes_to_the_broker() {
    let mut desk = Desk::new("hand-until", "paper");
    desk.now = 1000;
    // The bar opened at 700 seconds and is still forming.
    let until = Some(Timestamp(700 * SECOND));
    let limit = desk.sent(HandOrder::Place(NewOrder { until, ..LIMIT }));
    desk.sent(HandOrder::Place(MARKET));
    let stop = desk.sent(HandOrder::Place(NewOrder { until, ..STOP }));
    let moved = desk.sent(HandOrder::Replace {
        order: stop,
        with: NewOrder {
            until,
            stop: Some(97.0),
            ..STOP
        },
    });
    assert_eq!(desk.open(), [limit, moved]);
}

#[test]
fn an_order_asked_for_after_a_cancel_doesnt_stop_it() {
    let mut desk = Desk::new("hand-cancel-first", "paper");
    let entry = NewOrder {
        stop: Some(110.0),
        ..MARKET
    };
    let entry = desk.sent(HandOrder::Place(entry));
    let cancel = desk.ask(HandOrder::Cancel(entry)).unwrap();
    let buy = desk.ask(HandOrder::Place(MARKET)).unwrap();
    desk.step();
    assert_eq!(desk.state(cancel), HandOrderState::Answered(entry));
    assert!(matches!(desk.state(buy), HandOrderState::Answered(_)));
    assert_eq!(desk.open(), []);
}

#[test]
fn an_order_that_waits_never_goes_to_another_broker() {
    type Edit = fn(&mut Desk);
    let edits: [(&str, Edit); 6] = [
        ("other settings", |desk| {
            let next = description("paper", "ETH");
            desk.host.replace(desk.broker, next).unwrap();
        }),
        ("an undo of its settings", |desk| {
            let _walked = desk.host.undo().unwrap();
        }),
        ("other bars", |desk| desk.feed_anew(desk.broker.input(0))),
        ("the bars' own settings", |desk| desk.rebuild_bars(vec![1])),
        ("a node further up", |desk| {
            let wires = desk.host.graph().connections(desk.broker);
            let relay = wires.iter().find(|wire| wire.to == desk.broker.input(0));
            desk.feed_anew(relay.unwrap().from.node.input(0));
        }),
        ("no bars", |desk| {
            let bars = desk.broker.input(0);
            desk.host.graph_mut().disconnect(bars).unwrap();
        }),
    ];
    for (about, edit) in edits {
        let mut desk = Desk::new("hand-other-broker", "paper");
        desk.relay();
        desk.host
            .replace(desk.broker, description("paper", "BTC"))
            .unwrap();
        desk.step();
        desk.step();
        let order = desk.ask(HandOrder::Place(MARKET)).unwrap();
        edit(&mut desk);
        desk.step();
        let changed = HandOrderState::NotSent(HandOrderError::BrokerChanged);
        assert_eq!(desk.state(order), changed, "{about}");
        for _ in 0..3 {
            desk.step();
        }
        assert_eq!(desk.written(), [0; 0], "{about}");
    }
}

/// Bars that also read, one step late, what the broker holds and what a later node passed on.
#[derive(Debug)]
struct Circle;

impl Node for Circle {
    fn inputs(&self) -> Vec<Schema> {
        let bars = Relay.inputs().remove(0);
        let mut position = bars.clone();
        position.columns.remove(1);
        vec![bars.clone(), position, bars]
    }

    fn outputs(&self) -> Vec<Schema> {
        Relay.outputs()
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Relay.update(context, &inputs[..1])
    }
}

#[test]
fn a_broker_that_feeds_its_own_bars_has_an_end_to_what_it_is_bound_to() {
    let mut desk = Desk::new("hand-circle", "paper");
    let description = native("circle");
    let (bars, broker) = (desk.bars, desk.broker);
    let graph = desk.host.graph_mut();
    let circle = graph.add_node(Box::new(Circle), description);
    graph.disconnect(broker.input(0)).unwrap();
    graph.connect(bars.output(0), circle.input(0)).unwrap();
    let relay = native("relay");
    let relay = graph.add_node(Box::new(Relay), relay);
    graph.connect(circle.output(0), relay.input(0)).unwrap();
    graph.connect(relay.output(0), broker.input(0)).unwrap();
    graph
        .connect_feedback(broker.output(3), circle.input(1))
        .unwrap();
    graph
        .connect_feedback(relay.output(0), circle.input(2))
        .unwrap();
    let before = Origin::of(graph, broker).unwrap();
    // The way round leads back to the broker, whose inputs for orders still don't count.
    let strategy = add_broker(&mut desk.host, "forger");
    let graph = desk.host.graph_mut();
    graph.connect(strategy.output(0), broker.input(1)).unwrap();
    assert_eq!(Origin::of(graph, broker), Some(before));
}

#[test]
fn a_cancel_that_waits_ends_only_if_the_broker_itself_changed() {
    let mut desk = Desk::new("hand-cancel-upstream", "paper");
    let order = desk.sent(HandOrder::Place(LIMIT));
    let cancel = desk.ask(HandOrder::Cancel(order)).unwrap();
    desk.feed_anew(desk.broker.input(0));
    desk.step();
    assert_eq!(desk.state(cancel), HandOrderState::Waiting);
    desk.step();
    assert_eq!(desk.state(cancel), HandOrderState::Answered(order));
    assert_eq!(desk.open(), []);

    let order = desk.sent(HandOrder::Place(LIMIT));
    let cancel = desk.ask(HandOrder::Cancel(order)).unwrap();
    let other = description("paper", "ETH");
    desk.host.replace(desk.broker, other).unwrap();
    desk.step();
    let changed = HandOrderState::NotSent(HandOrderError::BrokerChanged);
    assert_eq!(desk.state(cancel), changed, "maybe another account");
}

#[test]
fn another_accounts_list_doesnt_answer_a_cancel() {
    let mut desk = Desk::new("hand-other-list", "mute");
    desk.close.set(1000.0);
    let order = desk.sent(HandOrder::Place(LIMIT));
    desk.close.set(100.0);
    desk.step();
    let cancel = desk.ask(HandOrder::Cancel(order)).unwrap();
    desk.step();
    assert_eq!(desk.state(cancel), HandOrderState::Sent(order));
    let other = description("paper", "ETH");
    desk.host.replace(desk.broker, other).unwrap();
    for _ in 0..3 {
        desk.step();
    }
    assert_eq!(desk.open(), [], "the order isn't in this account");
    assert_eq!(desk.state(cancel), HandOrderState::Unknown(order));
}

#[test]
fn a_broker_that_hasnt_read_its_account_ends_nothing() {
    let mut desk = Desk::new("hand-keeper", "keeper");
    let unread = Err(HandOrderError::NotReady);
    assert_eq!(desk.ask(HandOrder::Place(LIMIT)), unread);
    assert_eq!(desk.ask(HandOrder::Cancel(by_hand(1))), unread);
    desk.close.set(1000.0);
    desk.step();
    assert_eq!(desk.open(), [by_hand(1)], "from the account");
    // An order whose answer is lost, and requests that wait for the broker as it is built again.
    desk.close.set(-1.0);
    let lost = desk.ask(HandOrder::Place(LIMIT)).unwrap();
    desk.step();
    let HandOrderState::Unknown(name) = desk.state(lost) else {
        panic!("{:?}", desk.state(lost));
    };
    desk.close.set(100.0);
    let cancel = desk.ask(HandOrder::Cancel(by_hand(1))).unwrap();
    let order = desk.ask(HandOrder::Place(MARKET)).unwrap();
    desk.host.restart(desk.broker).unwrap();
    for second in 1..=10 {
        desk.step();
        assert_eq!(desk.state(cancel), HandOrderState::Waiting, "{second}");
        assert_eq!(desk.state(order), HandOrderState::Waiting, "{second}");
        assert_eq!(desk.state(lost), HandOrderState::Unknown(name));
        for port in 1..4 {
            let output = desk.broker.output(port);
            assert!(desk.host.graph().output(output).is_none(), "{port}");
        }
    }
    desk.step();
    let too_late = HandOrderState::NotSent(HandOrderError::TooLate);
    assert_eq!(desk.state(order), too_late);
    desk.close.set(1000.0);
    desk.step();
    assert_eq!(desk.open(), [by_hand(1)], "it has read the account again");
    desk.step();
    assert_eq!(desk.state(cancel), HandOrderState::Answered(by_hand(1)));
    assert_eq!(desk.open(), []);
}

#[test]
fn a_cancel_of_an_order_that_was_just_moved_takes_both() {
    let moved = NewOrder {
        limit: Some(91.0),
        ..LIMIT
    };
    // The replacement still waits.
    let mut desk = Desk::new("hand-moved-waits", "paper");
    let order = desk.sent(HandOrder::Place(LIMIT));
    let replace = HandOrder::Replace { order, with: moved };
    let replacement = desk.ask(replace).unwrap();
    let cancel = desk.ask(HandOrder::Cancel(order)).unwrap();
    assert_eq!(desk.state(replacement), HandOrderState::Withdrawn);
    desk.step();
    assert_eq!(desk.state(cancel), HandOrderState::Answered(order));
    assert_eq!(desk.open(), []);

    // It went out, and the broker says nothing yet.
    let mut desk = Desk::new("hand-moved-sent", "mute");
    let (order, replacement) = desk.moved_without_an_answer(moved);
    let cancel = desk.ask(HandOrder::Cancel(order)).unwrap();
    desk.step();
    assert_eq!(desk.state(cancel), HandOrderState::Sent(order));
    assert_eq!(desk.open(), [order], "the broker's last word");
    desk.close.set(1000.0);
    desk.step();
    assert!(matches!(
        desk.state(replacement),
        HandOrderState::Answered(_)
    ));
    assert_eq!(desk.state(cancel), HandOrderState::Answered(order));
    assert_eq!(desk.open(), [], "neither is left");
}

/// The broker says in `hand_fills` that the order rests, one step before it lists it.
#[test]
fn an_order_is_answered_only_once_the_broker_lists_it() {
    let mut desk = Desk::new("hand-late-order", "late");
    let (request, name) = desk.went_out(HandOrder::Place(LIMIT));
    assert_eq!(desk.output(1).row_count(), 1, "the row about it");
    assert_eq!(desk.open(), []);
    desk.step();
    assert_eq!(desk.state(request), HandOrderState::Answered(name));
    assert_eq!(desk.open(), [name]);
}

#[test]
fn a_cancel_reaches_an_order_that_the_broker_lists_a_step_later() {
    let mut desk = Desk::new("hand-late-cancel", "late");
    let (_, name) = desk.went_out(HandOrder::Place(LIMIT));
    let cancel = desk.ask(HandOrder::Cancel(name)).unwrap();
    desk.step();
    desk.step();
    assert_eq!(desk.state(cancel), HandOrderState::Answered(name));
    assert_eq!(desk.open(), []);
}

/// The list still has the old order then, and that is the one the user sees and cancels.
#[test]
fn a_cancel_reaches_a_replacement_that_the_broker_lists_a_step_later() {
    let mut desk = Desk::new("hand-late-move", "late");
    let (_, order) = desk.went_out(HandOrder::Place(LIMIT));
    desk.step();
    let replace = HandOrder::Replace { order, with: MOVED };
    let (moved, _) = desk.went_out(replace);
    assert_eq!(desk.open(), [order], "the old one is still listed");
    let cancel = desk.ask(HandOrder::Cancel(order)).unwrap();
    desk.step();
    desk.step();
    assert!(matches!(desk.state(moved), HandOrderState::Answered(_)));
    assert_eq!(desk.state(cancel), HandOrderState::Answered(order));
    assert_eq!(desk.open(), [], "neither is left");
}

/// As for any order that isn't listed, nobody knows yet what a move would take the place of.
#[test]
fn an_order_that_isnt_listed_yet_cant_be_moved() {
    let mut desk = Desk::new("hand-late-moved-soon", "late");
    let (_, order) = desk.went_out(HandOrder::Place(LIMIT));
    let replace = HandOrder::Replace { order, with: MOVED };
    assert_eq!(desk.ask(replace), Err(HandOrderError::UnknownOrder));
    desk.step();
    assert!(desk.ask(replace).is_ok(), "it is listed");
}

#[test]
fn a_cancel_takes_a_replacement_whose_answer_was_lost() {
    let mut desk = Desk::new("hand-moved-lost", "mute");
    let (order, replacement) = desk.moved_without_an_answer(NewOrder {
        limit: Some(91.0),
        ..LIMIT
    });
    let cancel = desk.ask(HandOrder::Cancel(order)).unwrap();
    desk.host.graph_mut().wake(desk.broker);
    desk.rebuild_bars(Vec::new());
    desk.close.set(1000.0);
    desk.step();
    assert!(
        matches!(desk.state(replacement), HandOrderState::Answered(_)),
        "it had reached the broker"
    );
    assert_eq!(desk.open().len(), 1, "the replacement");
    assert_eq!(desk.state(cancel), HandOrderState::Waiting);
    desk.step();
    assert_eq!(desk.state(cancel), HandOrderState::Answered(order));
    assert_eq!(desk.open(), []);
}

#[test]
fn a_stop_that_may_rest_after_all_stays_when_the_old_order_is_cancelled() {
    let mut desk = Desk::new("hand-moved-to-lost-stop", "mute");
    let (order, replacement) = desk.moved_without_an_answer(STOP);
    desk.rebuild_bars(Vec::new());
    desk.step();
    let HandOrderState::Unknown(stop) = desk.state(replacement) else {
        panic!("{:?}", desk.state(replacement));
    };
    let cancel = desk.ask(HandOrder::Cancel(order)).unwrap();
    desk.step();
    assert_eq!(desk.state(cancel), HandOrderState::Sent(order));
    desk.close.set(1000.0);
    desk.step();
    assert_eq!(desk.state(cancel), HandOrderState::Answered(order));
    assert_eq!(desk.open(), [stop]);
}

#[test]
fn the_users_yes_removes_no_stop_they_didnt_name() {
    let lost = |test, first| {
        let mut desk = Desk::new(test, "mute");
        desk.close.set(1000.0);
        let named = desk.sent(HandOrder::Place(first));
        desk.close.set(100.0);
        desk.step();
        let change = HandOrder::Replace {
            order: named,
            with: STOP,
        };
        let (_, stop) = desk.went_out(change);
        desk.rebuild_bars(Vec::new());
        desk.step();
        // The old order is still listed, since the broker told nothing since.
        assert_eq!(desk.open(), [named]);
        desk.host.remove_stop(desk.broker, named).unwrap();
        desk.step();
        desk.close.set(1000.0);
        desk.step();
        (desk.open(), stop)
    };
    let (open, stop) = lost("hand-remove-other-stop", SELL);
    assert_eq!(open, [stop], "they named a limit");
    let (open, _) = lost("hand-remove-lost-stop", STOP);
    assert_eq!(open, [], "they named the stop it came from");
}

#[test]
fn the_users_yes_is_a_request_of_its_own_beside_a_cancel_that_waits() {
    let mut desk = Desk::new("hand-remove-waiting", "paper");
    desk.sent(HandOrder::Place(MARKET));
    let stop = desk.sent(HandOrder::Place(STOP));
    // As if the order had become a stop after the app asked to cancel it.
    let waits = desk.ask(HandOrder::Place(LIMIT)).unwrap();
    let request = desk.request(waits);
    request.order = HandOrder::Cancel(stop);
    request.line = vec![stop];
    let removed = desk.host.remove_stop(desk.broker, stop).unwrap();
    assert_ne!(removed, waits);
    let again = desk.host.remove_stop(desk.broker, stop);
    assert_eq!(again, Ok(removed), "one yes is enough");
    desk.step();
    let refused = HandOrderError::CancelsStop;
    assert_eq!(desk.state(waits), HandOrderState::NotSent(refused));
    assert_eq!(desk.state(removed), HandOrderState::Answered(stop));
    assert_eq!(desk.open(), []);
}

#[test]
fn a_stop_the_app_removes_goes_only_as_it_was_then() {
    // Moved by the user in the same moment, or ended meanwhile.
    for ends in [false, true] {
        let mut desk = Desk::new(&format!("hand-remove-bound-{ends}"), "paper");
        desk.sent(HandOrder::Place(MARKET));
        let stop = desk.sent(HandOrder::Place(STOP));
        let removed = desk.host.remove_stop(desk.broker, stop).unwrap();
        if ends {
            desk.host.restart(desk.broker).unwrap();
            desk.step();
        } else {
            let with = NewOrder {
                stop: Some(96.0),
                ..STOP
            };
            desk.ask(HandOrder::Replace { order: stop, with }).unwrap();
        }
        desk.step();
        let expected = if ends {
            HandOrderState::AlreadyEnded(stop)
        } else {
            HandOrderState::NotSent(HandOrderError::QuestionOver)
        };
        assert_eq!(desk.state(removed), expected);
        assert_eq!(desk.open().len(), usize::from(!ends));
    }
}

#[test]
fn an_order_that_went_out_can_be_cancelled_before_the_broker_lists_it() {
    let mut desk = Desk::new("hand-cancel-sent", "mute");
    let order = desk.ask(HandOrder::Place(LIMIT)).unwrap();
    desk.step();
    let HandOrderState::Sent(name) = desk.state(order) else {
        panic!("{:?}", desk.state(order));
    };
    let cancel = desk.ask(HandOrder::Cancel(name)).unwrap();
    desk.step();
    assert_eq!(
        desk.state(cancel),
        HandOrderState::Sent(name),
        "an order that isn't listed yet hasn't ended"
    );
    desk.close.set(1000.0);
    desk.step();
    assert_eq!(desk.state(cancel), HandOrderState::Answered(name));
    assert_eq!(desk.open(), []);
}

#[test]
fn a_cancel_that_waits_still_goes_to_an_order_whose_answer_was_lost() {
    let mut desk = Desk::new("hand-cancel-lost", "mute");
    let (order, name) = desk.went_out(HandOrder::Place(LIMIT));
    let cancel = desk.ask(HandOrder::Cancel(name)).unwrap();
    desk.rebuild_bars(Vec::new());
    desk.step();
    assert_eq!(desk.state(order), HandOrderState::Unknown(name));
    assert_eq!(desk.state(cancel), HandOrderState::Waiting);
    desk.step();
    assert_eq!(desk.state(cancel), HandOrderState::Sent(name));
    let again = desk.ask(HandOrder::Cancel(name));
    assert_eq!(again, Err(HandOrderError::UnknownOrder), "not listed");
    // The order had reached the broker.
    desk.close.set(1000.0);
    desk.step();
    assert!(matches!(desk.state(order), HandOrderState::Answered(_)));
    assert_eq!(desk.state(cancel), HandOrderState::Answered(name));
    assert_eq!(desk.open(), []);
}

#[test]
fn a_cancel_that_waits_leaves_a_stop_whose_answer_was_lost() {
    let mut desk = Desk::new("hand-cancel-lost-stop", "mute");
    let (stop, name) = desk.went_out(HandOrder::Place(LIMIT));
    let cancel = desk.ask(HandOrder::Cancel(name)).unwrap();
    // As if it had been a stop all along, which the host refuses when the app asks.
    desk.request(stop).order = HandOrder::Place(STOP);
    desk.rebuild_bars(Vec::new());
    desk.step();
    desk.step();
    let refused = HandOrderError::CancelsStop;
    assert_eq!(desk.state(cancel), HandOrderState::NotSent(refused));
}

#[test]
fn a_cancel_is_unknown_as_long_as_its_order_is() {
    let mut desk = Desk::new("hand-cancel-both-lost", "mute");
    let (order, name) = desk.went_out(HandOrder::Place(LIMIT));
    let (cancel, _) = desk.went_out(HandOrder::Cancel(name));
    desk.rebuild_bars(Vec::new());
    for _ in 0..3 {
        desk.step();
        assert_eq!(desk.open(), [], "a list without the order");
        assert_eq!(desk.state(order), HandOrderState::Unknown(name));
        assert_eq!(desk.state(cancel), HandOrderState::Unknown(name));
    }
    desk.close.set(1000.0);
    desk.step();
    assert_eq!(desk.state(order), HandOrderState::Answered(name));
    assert_eq!(desk.state(cancel), HandOrderState::Answered(name));
}

#[test]
fn a_cancel_is_unknown_as_long_as_a_replacement_is() {
    let mut desk = Desk::new("hand-cancel-replacement-lost", "mute");
    let (order, replacement) = desk.moved_without_an_answer(MOVED);
    let (cancel, _) = desk.went_out(HandOrder::Cancel(order));
    desk.host.restart(desk.broker).unwrap();
    for _ in 0..3 {
        desk.step();
    }
    assert_eq!(desk.open(), [], "neither is listed");
    assert!(matches!(
        desk.state(replacement),
        HandOrderState::Unknown(_)
    ));
    assert_eq!(desk.state(cancel), HandOrderState::Unknown(order));
}

#[test]
fn a_replacement_from_before_other_settings_keeps_a_cancel_open() {
    let mut desk = Desk::new("hand-cancel-settings", "keeper");
    desk.close.set(1000.0);
    desk.step();
    // The broker fails in the step that brings the change, and gets other settings then.
    let order = by_hand(1);
    desk.close.set(-1.0);
    let change = HandOrder::Replace { order, with: MOVED };
    let change = desk.ask(change).unwrap();
    desk.step();
    assert!(matches!(desk.state(change), HandOrderState::Unknown(_)));
    desk.close.set(1000.0);
    let other = description("keeper", "other");
    desk.host.replace(desk.broker, other).unwrap();
    desk.step();
    assert_eq!(desk.open(), [order], "from the account");
    let cancel = desk.ask(HandOrder::Cancel(order)).unwrap();
    for _ in 0..3 {
        desk.step();
    }
    assert_eq!(desk.open(), []);
    assert_eq!(
        desk.state(cancel),
        HandOrderState::Sent(order),
        "nobody knows of the replacement"
    );
}

#[test]
fn a_cancel_doesnt_say_ended_while_a_stop_may_rest_in_place_of_its_order() {
    let mut desk = Desk::new("hand-cancel-maybe-stop", "mute");
    let (order, stop) = desk.moved_without_an_answer(STOP);
    desk.rebuild_bars(Vec::new());
    desk.step();
    assert!(matches!(desk.state(stop), HandOrderState::Unknown(_)));
    let cancel = desk.ask(HandOrder::Cancel(order)).unwrap();
    // The new instance lists neither of them.
    desk.host.restart(desk.broker).unwrap();
    for _ in 0..3 {
        desk.step();
    }
    assert_eq!(desk.open(), []);
    assert_eq!(desk.state(cancel), HandOrderState::Sent(order));
}

#[test]
fn a_cancel_of_a_replacement_takes_the_old_order_too() {
    // The broker takes the first replacement and refuses the second.
    let refused = NewOrder {
        quantity: 13.0,
        ..MOVED
    };
    for with in [MOVED, refused] {
        let mut desk = Desk::new("hand-cancel-replacement", "mute");
        let (_, replacement) = desk.moved_without_an_answer(with);
        let HandOrderState::Sent(name) = desk.state(replacement) else {
            panic!("{:?}", desk.state(replacement));
        };
        let cancel = desk.ask(HandOrder::Cancel(name)).unwrap();
        desk.step();
        desk.close.set(1000.0);
        desk.step();
        assert_eq!(desk.state(cancel), HandOrderState::Answered(name));
        assert_eq!(desk.open(), [], "{with:?}");
        // One that was taken is answered twice: when it rests, and when it is cancelled.
        let answers = times(desk.output(1), "order").unwrap();
        let about_it = answers.iter().filter(|&&time| time == name.time).count();
        assert_eq!(about_it, if with == MOVED { 2 } else { 1 }, "{with:?}");
    }
}

#[test]
fn a_cancel_reaches_every_order_of_a_chain_without_answers() {
    for named in 0..4 {
        let mut desk = Desk::new("hand-cancel-chain", "mute");
        let (first, second) = desk.moved_without_an_answer(MOVED);
        let mut names = vec![first];
        let mut requests = vec![second];
        for _ in 0..2 {
            let (request, _) = desk.went_out(HandOrder::Place(MOVED));
            requests.push(request);
        }
        // The host takes no replacement of an order that isn't listed, so the test links them.
        for request in requests {
            let old = *names.last().unwrap();
            let with = MOVED;
            desk.request(request).order = HandOrder::Replace { order: old, with };
            let HandOrderState::Sent(name) = desk.state(request) else {
                panic!("{:?}", desk.state(request));
            };
            names.push(name);
        }
        let cancel = desk.ask(HandOrder::Cancel(names[named])).unwrap();
        desk.step();
        let mut reached = desk.request(cancel).cancels.clone();
        reached.sort_unstable();
        assert_eq!(reached, names, "from order {named}");
        desk.close.set(1000.0);
        desk.step();
        assert_eq!(desk.open(), []);
        let answered = HandOrderState::Answered(names[named]);
        assert_eq!(desk.state(cancel), answered);
    }
}

#[test]
fn a_cancel_reaches_two_replacements_of_one_order() {
    let mut desk = Desk::new("hand-cancel-siblings", "mute");
    let (order, _) = desk.moved_without_an_answer(MOVED);
    let again = HandOrder::Replace { order, with: LIMIT };
    let (_, second) = desk.went_out(again);
    let third = desk.ask(again).unwrap();
    let cancel = desk.ask(HandOrder::Cancel(second)).unwrap();
    assert_eq!(desk.state(third), HandOrderState::Withdrawn);
    desk.step();
    assert_eq!(desk.request(cancel).cancels.len(), 3);
    desk.close.set(1000.0);
    desk.step();
    assert_eq!(desk.open(), []);
}

#[test]
fn a_cancel_takes_back_only_what_waits_to_replace_its_own_order() {
    let mut desk = Desk::new("hand-cancel-other-change", "paper");
    let orders = [(); 2].map(|()| desk.sent(HandOrder::Place(LIMIT)));
    let changes = orders.map(|order| {
        let change = HandOrder::Replace { order, with: MOVED };
        desk.ask(change).unwrap()
    });
    let cancel = desk.ask(HandOrder::Cancel(orders[0])).unwrap();
    assert_eq!(desk.state(changes[0]), HandOrderState::Withdrawn);
    assert_eq!(desk.state(changes[1]), HandOrderState::Waiting);
    desk.step();
    assert_eq!(desk.state(cancel), HandOrderState::Answered(orders[0]));
    let HandOrderState::Answered(moved) = desk.state(changes[1]) else {
        panic!("{:?}", desk.state(changes[1]));
    };
    assert_eq!(desk.open(), [moved], "the other order, as it was changed");
}

#[test]
fn a_cancel_of_a_replacement_leaves_an_old_order_that_is_a_stop() {
    let mut desk = Desk::new("hand-cancel-replaced-stop", "mute");
    desk.close.set(1000.0);
    let stop = desk.sent(HandOrder::Place(STOP));
    desk.close.set(100.0);
    desk.step();
    let with = NewOrder {
        stop: Some(97.0),
        ..STOP
    };
    let (_, moved) = desk.went_out(HandOrder::Replace { order: stop, with });
    let refused = Err(HandOrderError::CancelsStop);
    assert_eq!(desk.ask(HandOrder::Cancel(moved)), refused);
}

#[test]
fn taking_back_a_replacement_leaves_the_old_order() {
    let mut desk = Desk::new("hand-withdraw-change", "paper");
    let order = desk.sent(HandOrder::Place(LIMIT));
    let change = HandOrder::Replace { order, with: MOVED };
    let change = desk.ask(change).unwrap();
    assert!(desk.host.withdraw_hand_order(change));
    desk.step();
    assert_eq!(desk.open(), [order]);
}

#[test]
fn a_market_order_that_has_not_filled_yet_makes_a_sell_stop_protect() {
    let mut desk = Desk::new("hand-slow-market", "slow");
    let stop = NewOrder {
        closes: false,
        ..STOP
    };
    let stop = desk.sent(HandOrder::Place(stop));
    let sell = desk.sent(HandOrder::Place(NewOrder::market(-1.0)));
    assert_eq!(desk.open(), [stop, sell]);
    let cancel = desk.ask(HandOrder::Cancel(stop)).unwrap();
    assert!(
        desk.host.withdraw_hand_order(cancel),
        "it trades the same way"
    );
    let buy = desk.sent(HandOrder::Place(NewOrder::market(3.0)));
    assert_eq!(desk.open(), [stop, buy], "answered, and not filled");
    assert_eq!(desk.position().to_bits(), (-1.0_f64).to_bits());
    let refused = Err(HandOrderError::CancelsStop);
    assert_eq!(desk.ask(HandOrder::Cancel(stop)), refused);
    let limit = HandOrder::Replace {
        order: stop,
        with: SELL,
    };
    assert_eq!(desk.ask(limit), Err(HandOrderError::ReplacesStop));
    desk.step();
    assert_eq!(desk.position().to_bits(), 2.0_f64.to_bits());
}

#[test]
fn an_order_is_bound_to_bars_on_an_optional_input_too() {
    let mut desk = Desk::new("hand-optional-bars", "open");
    let order = desk.ask(HandOrder::Place(MARKET)).unwrap();
    desk.feed_anew(desk.broker.input(0));
    desk.step();
    let changed = HandOrderState::NotSent(HandOrderError::BrokerChanged);
    assert_eq!(desk.state(order), changed);
}

#[test]
fn only_a_node_of_the_hosts_kind_on_a_forward_wire_feeds_a_broker() {
    // A plugin's tags don't fit the input, so nodes of the test's take the places here.
    let mut graph = Graph::new();
    let bars = || Box::new(Bars::new(&Rc::default()));
    let relay = |kind: &str| NodeDescription {
        kind: kind.into(),
        ..native("bars")
    };
    let to = graph.add_node(Box::new(Relay), relay("relay"));
    let input = to.input(0);
    assert_eq!(
        feeding_node(&graph, input),
        Err(HandOrderError::NotConnected)
    );
    let other = graph.add_node(bars(), native("bars"));
    graph.connect(other.output(0), input).unwrap();
    assert_eq!(feeding_node(&graph, input), Err(HandOrderError::InputTaken));
    graph.disconnect(input).unwrap();
    let hosts = graph.add_node(bars(), relay(HAND_ORDERS_KIND));
    graph.connect(hosts.output(0), input).unwrap();
    assert_eq!(feeding_node(&graph, input), Ok(hosts));
    graph.disconnect(input).unwrap();
    graph.connect_feedback(hosts.output(0), input).unwrap();
    assert_eq!(feeding_node(&graph, input), Err(HandOrderError::InputTaken));
}

#[test]
fn a_node_the_host_didnt_build_gets_no_orders() {
    let mut desk = Desk::without_node("hand-not-the-hosts", "paper");
    let node = Box::new(HandOrdersNode::on_paper(HandOrdersOutbox::default()));
    let graph = desk.host.graph_mut();
    let node = graph.add_node(node, node_description());
    graph.connect(node.output(0), desk.broker.input(2)).unwrap();
    desk.step();
    desk.step();
    let refused = HandOrderError::InputTaken;
    assert_eq!(desk.ask(HandOrder::Place(MARKET)), Err(refused));
    assert_eq!(desk.host.connect_hand_orders(desk.broker), Err(refused));
}

#[test]
fn an_order_moved_to_a_stop_is_not_cancelled_without_asking() {
    let refused = Err(HandOrderError::CancelsStop);
    let mut desk = Desk::new("hand-moved-to-stop", "paper");
    let order = desk.sent(HandOrder::Place(SELL));
    let replace = HandOrder::Replace { order, with: STOP };
    let replacement = desk.ask(replace).unwrap();
    assert_eq!(desk.ask(HandOrder::Cancel(order)), refused);
    assert_eq!(
        desk.state(replacement),
        HandOrderState::Waiting,
        "a refused cancel takes nothing back"
    );
    let mut desk = Desk::new("hand-moved-to-stop-sent", "mute");
    let (order, _) = desk.moved_without_an_answer(STOP);
    assert_eq!(desk.ask(HandOrder::Cancel(order)), refused);
}

#[test]
fn a_buy_on_its_way_makes_a_sell_stop_protect() {
    let mut desk = Desk::new("hand-stop-on-its-way", "paper");
    let sell_below = NewOrder {
        closes: false,
        ..STOP
    };
    let buy_above = NewOrder {
        stop: Some(110.0),
        ..MARKET
    };
    let sell_below = desk.sent(HandOrder::Place(sell_below));
    let buy_above = desk.sent(HandOrder::Place(buy_above));
    let buy = desk.ask(HandOrder::Place(MARKET)).unwrap();
    let refused = Err(HandOrderError::CancelsStop);
    assert_eq!(desk.ask(HandOrder::Cancel(sell_below)), refused);
    let limit = HandOrder::Replace {
        order: sell_below,
        with: LIMIT,
    };
    assert_eq!(desk.ask(limit), Err(HandOrderError::ReplacesStop));
    // The other one trades the same way as the buy, so it protects nothing.
    let cancel = desk.ask(HandOrder::Cancel(buy_above)).unwrap();
    desk.step();
    assert!(matches!(desk.state(buy), HandOrderState::Answered(_)));
    assert_eq!(desk.state(cancel), HandOrderState::Answered(buy_above));
    assert_eq!(desk.ask(HandOrder::Cancel(sell_below)), refused);
}

#[test]
fn a_buy_that_went_out_makes_a_sell_stop_protect_until_the_broker_answers() {
    let mut desk = Desk::new("hand-stop-sent", "mute");
    desk.close.set(1000.0);
    let stop = desk.sent(HandOrder::Place(NewOrder {
        closes: false,
        ..STOP
    }));
    desk.close.set(100.0);
    desk.step();
    // It rests, so the position stays 0.
    let buy = desk.ask(HandOrder::Place(LIMIT)).unwrap();
    desk.step();
    assert!(matches!(desk.state(buy), HandOrderState::Sent(_)));
    let refused = Err(HandOrderError::CancelsStop);
    assert_eq!(desk.ask(HandOrder::Cancel(stop)), refused);
    desk.close.set(1000.0);
    desk.step();
    assert!(matches!(desk.state(buy), HandOrderState::Answered(_)));
    assert_eq!(
        desk.sent(HandOrder::Cancel(stop)),
        stop,
        "it protects nothing"
    );
}

#[test]
fn an_order_that_was_taken_back_or_lost_holds_up_no_cancel() {
    let mut desk = Desk::new("hand-stop-no-answer", "paper");
    let sell_below = NewOrder {
        closes: false,
        ..STOP
    };
    let first = desk.sent(HandOrder::Place(sell_below));
    let second = desk.sent(HandOrder::Place(sell_below));
    let taken_back = desk.ask(HandOrder::Place(MARKET)).unwrap();
    assert!(desk.host.withdraw_hand_order(taken_back));
    assert_eq!(desk.sent(HandOrder::Cancel(first)), first);
    // The broker fails in the step that brings the buy, so nobody knows whether it took it.
    desk.close.set(-1.0);
    let buy = desk.ask(HandOrder::Place(MARKET)).unwrap();
    desk.step();
    assert!(matches!(desk.state(buy), HandOrderState::Unknown(_)));
    let cancel = desk.ask(HandOrder::Cancel(second)).unwrap();
    desk.close.set(100.0);
    desk.step();
    assert_eq!(desk.state(cancel), HandOrderState::Waiting);
    desk.step();
    assert_eq!(desk.state(cancel), HandOrderState::Answered(second));
}

/// An order for `size` that may change the position.
const fn on_its_way(size: f64) -> OnItsWay {
    OnItsWay {
        size,
        only_closes: false,
    }
}

/// Whether `new` may take the place of the stop `old` without a question, with `held` in the
/// account and orders for `on_their_way` that may fill first.
fn may_replace(
    new: NewOrder,
    old: impl Into<Resting>,
    (held, on_their_way): (Option<f64>, &[f64]),
) -> bool {
    let position = Position {
        held,
        on_their_way: on_their_way.iter().map(|&size| on_its_way(size)).collect(),
    };
    position.is_as_protected_by(new, old.into())
}

#[test]
fn a_stop_shrinks_only_to_what_is_held() {
    let two = NewOrder {
        quantity: -2.0,
        ..STOP
    };
    let none: &[f64] = &[];
    let cases = [
        ("half of what is held", -0.5, Some(1.0), none, false),
        ("all that is held", -1.0, Some(1.0), none, true),
        ("more than is held", -3.0, Some(1.0), none, true),
        ("all it had", -2.0, Some(5.0), none, true),
        ("less than it had", -1.5, Some(5.0), none, false),
        ("the other side", 2.0, Some(1.0), none, false),
        ("a position not told", -1.0, None, none, false),
        ("nothing held yet", -1.0, Some(0.0), none, false),
        ("more on its way", -1.0, Some(1.0), &[1.0], false),
    ];
    for (what, quantity, held, on_their_way, may) in cases {
        let new = NewOrder { quantity, ..STOP };
        assert_eq!(may_replace(new, two, (held, on_their_way)), may, "{what}");
    }
    let unread = Resting {
        size: None,
        ..Resting::from(STOP)
    };
    assert!(!may_replace(STOP, unread, (Some(1.0), &[])));
}

#[test]
fn what_takes_the_place_of_a_stop_is_one_and_lives_as_long() {
    let until = |until| NewOrder { until, ..STOP };
    let bar = |time| until(Some(Timestamp(time)));
    let entry = NewOrder {
        closes: false,
        ..bar(5)
    };
    let limited = NewOrder {
        limit: Some(94.0),
        ..STOP
    };
    let unmarked = NewOrder {
        closes: false,
        ..STOP
    };
    let at_the_market = NewOrder { stop: None, ..STOP };
    let one_bar = until(None);
    let cases = [
        ("a shorter life", bar(4), bar(5), false),
        ("as long a life", bar(5), bar(5), true),
        ("a longer life", bar(6), bar(5), true),
        ("no end said", one_bar, bar(5), true),
        ("no end said, for an entry", one_bar, entry, false),
        ("one bar as before", one_bar, one_bar, true),
        ("a limit too", limited, STOP, false),
        ("a limit as before", limited, limited, true),
        ("a limit no more", STOP, limited, true),
        ("one without closes", unmarked, STOP, false),
        ("one without a stop", at_the_market, STOP, false),
    ];
    for (what, new, old, may) in cases {
        assert_eq!(may_replace(new, old, (Some(1.0), &[])), may, "{what}");
    }
}

#[test]
fn a_stop_is_as_near_only_at_no_worse_a_price_and_with_the_same_limit() {
    let sells = Resting::from(STOP);
    let buys = Resting {
        size: Some(1.0),
        ..sells
    };
    let at = |stop, limit| Resting {
        stop: Some(stop),
        limit,
        ..sells
    };
    let limited = at(95.0, Some(94.0));
    let cases = [
        ("a seller higher", at(95.5, None), sells, true),
        ("where it was", at(95.0, None), sells, true),
        ("a seller lower", at(94.5, None), sells, false),
        ("a buyer lower", at(94.5, None), buys, true),
        ("a buyer where it was", at(95.0, None), buys, true),
        ("a buyer higher", at(95.5, None), buys, false),
        ("with a limit too", limited, sells, false),
        ("without its limit", sells, limited, false),
        ("with another limit", at(95.0, Some(94.5)), limited, false),
        ("with its limit", at(96.0, Some(94.0)), limited, true),
    ];
    for (what, new, old, is_near) in cases {
        assert_eq!(new.is_as_near_as(old), is_near, "{what}");
    }
    for unread in [
        Resting {
            stop: None,
            ..sells
        },
        Resting {
            size: None,
            ..sells
        },
    ] {
        assert!(!sells.is_as_near_as(unread), "{unread:?}");
    }
}

#[test]
fn a_listed_order_differs_only_if_the_broker_says_something_else() {
    let stop = Resting::from(STOP);
    let unread = Resting {
        size: Some(f64::NAN),
        stop: Some(f64::NAN),
        ..stop
    };
    assert_eq!(Listed::from(unread), Listed::from(unread), "as it was");
    let others = [
        unread,
        Resting {
            size: Some(-2.0),
            ..stop
        },
        Resting {
            stop: Some(94.0),
            ..stop
        },
        Resting {
            limit: Some(94.0),
            ..stop
        },
        Resting {
            has_stop: false,
            ..stop
        },
        Resting {
            until: Some(Timestamp(7)),
            ..stop
        },
        Resting {
            closes: Some(false),
            ..stop
        },
    ];
    for other in others {
        assert_ne!(Listed::from(other), Listed::from(stop), "{other:?}");
    }
}

#[test]
fn only_a_yes_about_a_stop_ends_after_ten_seconds() {
    for is_stop in [true, false] {
        let mut desk = Desk::new(&format!("hand-yes-late-{is_stop}"), "paper");
        desk.sent(HandOrder::Place(MARKET));
        let order = desk.sent(HandOrder::Place(if is_stop { STOP } else { LIMIT }));
        let removed = desk.host.remove_stop(desk.broker, order).unwrap();
        for second in 1..=30 {
            // It is asked again after 5 seconds, and has 10 from then on.
            if second == 6 {
                let again = desk.host.remove_stop(desk.broker, order);
                assert_eq!(again, Ok(removed));
            }
            desk.rebuild_bars(Vec::new());
            desk.step();
            let late = HandOrderState::NotSent(HandOrderError::TooLate);
            let expected = if is_stop && second > 15 {
                late
            } else {
                HandOrderState::Waiting
            };
            assert_eq!(desk.state(removed), expected, "{is_stop} {second}");
        }
        desk.step();
        desk.step();
        assert_eq!(desk.open().contains(&order), is_stop);
    }
}

#[test]
fn a_resting_order_of_which_the_broker_tells_no_end_may_rest_for_good() {
    let read = |until| {
        let mut columns = open_orders(Column::new("strategy", ColumnValues::Bool(vec![false])))
            .columns()
            .to_vec();
        columns.extend(until);
        Resting::in_row(&Dataset::new(columns, Some("time")).unwrap(), 0).until
    };
    let bar = ColumnValues::Timestamp(vec![Timestamp(7)]);
    let missing = Column::with_validity("until", bar.clone(), Validity::from_bools([false]));
    let for_good = Some(NewOrder::UNTIL_CANCELLED);
    assert_eq!(read(Some(Column::new("until", bar))), Some(Timestamp(7)));
    assert_eq!(read(Some(missing)), for_good);
    assert_eq!(read(None), for_good);
}

#[test]
fn an_order_with_a_stop_price_protects_what_it_trades_against() {
    let order = |size, closes| Resting {
        size,
        has_stop: true,
        closes,
        ..Resting::from(STOP)
    };
    let sell = order(Some(-1.0), Some(false));
    let is_stop = |order, held, on_their_way: &[f64]| {
        let on_their_way = on_their_way.iter().map(|&size| on_its_way(size)).collect();
        Position { held, on_their_way }.is_protected_by(order)
    };
    assert!(is_stop(sell, Some(1.0), &[]));
    assert!(!is_stop(sell, Some(-1.0), &[]));
    assert!(!is_stop(sell, Some(0.0), &[]));
    assert!(!is_stop(sell, Some(0.0), &[-1.0]));
    assert!(is_stop(sell, Some(0.0), &[-1.0, 1.0]), "a buy on its way");
    let buy = order(Some(1.0), Some(false));
    assert!(is_stop(buy, Some(-1.0), &[]));
    assert!(!is_stop(buy, Some(1.0), &[]));
    let tiny = order(Some(-f64::MIN_POSITIVE), Some(false));
    assert!(is_stop(tiny, Some(f64::MIN_POSITIVE), &[]));
    assert!(is_stop(order(Some(-1.0), Some(true)), Some(0.0), &[]));
    let unreadable = [order(None, Some(false)), order(Some(-1.0), None)];
    for order in unreadable {
        assert!(is_stop(order, Some(0.0), &[]), "{order:?}");
    }
    for held in [None, Some(f64::NAN), Some(f64::NEG_INFINITY)] {
        assert!(is_stop(sell, held, &[]), "{held:?}");
    }
    let limit = Resting {
        has_stop: false,
        ..order(Some(-1.0), Some(true))
    };
    assert!(
        !is_stop(limit, None, &[1.0]),
        "without a stop price it is none"
    );
}

#[test]
fn two_brokers_with_orders_of_the_same_name_are_kept_apart() {
    let mut desk = Desk::new("hand-two-brokers", "paper");
    let quiet = add_broker(&mut desk.host, "mute");
    let bars = desk.bars.output(0);
    let graph = desk.host.graph_mut();
    graph.connect(bars, quiet.input(0)).unwrap();
    desk.host.connect_hand_orders(quiet).unwrap();
    desk.step();
    desk.step();
    let ask = |desk: &mut Desk, order| desk.host.order_by_hand(quiet, order).unwrap();
    // Both go out in one step, so they have one name.
    let place = HandOrder::Place(LIMIT);
    let (here, there) = (desk.ask(place).unwrap(), ask(&mut desk, place));
    desk.step();
    let HandOrderState::Answered(name) = desk.state(here) else {
        panic!("{:?}", desk.state(here));
    };
    assert_eq!(desk.state(there), HandOrderState::Sent(name));
    // What is on its way to one says nothing about a stop at the other.
    let stop = NewOrder {
        closes: false,
        ..STOP
    };
    let stop = desk.sent(HandOrder::Place(stop));
    let buy = ask(&mut desk, HandOrder::Place(MARKET));
    let cancel = desk.ask(HandOrder::Cancel(stop)).unwrap();
    desk.step();
    assert!(matches!(desk.state(buy), HandOrderState::Sent(_)));
    assert_eq!(desk.state(cancel), HandOrderState::Answered(stop));
    // Nor does a cancel at one reach the order of that name at the other.
    assert_eq!(desk.sent(HandOrder::Cancel(name)), name);
    assert_eq!(desk.open(), []);
    assert_eq!(desk.state(there), HandOrderState::Sent(name));
    desk.close.set(1000.0);
    desk.step();
    assert_eq!(desk.state(there), HandOrderState::Answered(name));
}

#[test]
fn a_cancel_is_judged_by_its_own_order_only() {
    let mut desk = Desk::new("hand-cancel-own", "mute");
    // A stop without an answer, asked for before the order to cancel.
    let (stop, _) = desk.went_out(HandOrder::Place(STOP));
    let (_, name) = desk.went_out(HandOrder::Place(SELL));
    let cancel = desk.ask(HandOrder::Cancel(name)).unwrap();
    desk.rebuild_bars(Vec::new());
    desk.step();
    assert!(matches!(desk.state(stop), HandOrderState::Unknown(_)));
    desk.step();
    assert_eq!(desk.state(cancel), HandOrderState::Sent(name));
    assert_eq!(desk.request(cancel).cancels, [name]);
}

#[test]
fn a_close_sells_what_is_held_when_it_goes_out() {
    let mut desk = Desk::new("hand-close", "paper");
    let nothing = Err(HandOrderError::NothingHeld);
    assert_eq!(desk.ask(HandOrder::Close), nothing);
    desk.sent(HandOrder::Place(NewOrder::market(3.0)));
    // It rests, and claims a part of the position.
    desk.sent(HandOrder::Place(STOP));
    let close = desk.ask(HandOrder::Close).unwrap();
    // Another order may change the position, in either direction, while the close is on its way.
    let stop = NewOrder {
        closes: false,
        ..STOP
    };
    assert_eq!(
        desk.ask(HandOrder::Close),
        Err(HandOrderError::PositionUnsure),
        "the first one waits"
    );
    desk.step();
    let HandOrderState::Answered(name) = desk.state(close) else {
        panic!("{:?}", desk.state(close));
    };
    assert_eq!(name.id, 0, "an order of its own");
    assert_eq!(desk.position().to_bits(), 0.0_f64.to_bits(), "all of it");
    assert_eq!(desk.ask(HandOrder::Close), nothing);
    // The other way round: a short position is bought back.
    desk.sent(HandOrder::Place(NewOrder::market(-2.0)));
    desk.sent(HandOrder::Place(stop));
    desk.sent(HandOrder::Close);
    assert_eq!(desk.position().to_bits(), 0.0_f64.to_bits());
}

#[test]
fn a_close_goes_by_what_is_held_when_it_goes_out_and_not_when_the_user_asked() {
    let mut desk = Desk::new("hand-close-later", "paper");
    desk.sent(HandOrder::Place(MARKET));
    let close = desk.ask(HandOrder::Close).unwrap();
    // A new instance of the broker, which holds nothing. The close waits while it starts.
    desk.host.restart(desk.broker).unwrap();
    desk.step();
    assert_eq!(desk.state(close), HandOrderState::Waiting);
    desk.step();
    let nothing = HandOrderError::NothingHeld;
    assert_eq!(desk.state(close), HandOrderState::NotSent(nothing));
    assert_eq!(desk.position().to_bits(), 0.0_f64.to_bits());
}

#[test]
fn a_close_waits_for_no_order_whose_fill_isnt_known() {
    let unsure = Err(HandOrderError::PositionUnsure);
    let mut desk = Desk::new("hand-close-unsure", "mute");
    desk.close.set(1000.0);
    desk.sent(HandOrder::Place(MARKET));
    desk.close.set(100.0);
    desk.step();
    let (buy, _) = desk.went_out(HandOrder::Place(LIMIT));
    assert_eq!(desk.ask(HandOrder::Close), unsure, "one without an answer");
    desk.close.set(1000.0);
    desk.step();
    assert!(matches!(desk.state(buy), HandOrderState::Answered(_)));
    assert!(
        desk.ask(HandOrder::Close).is_ok(),
        "a limit that rests is fine"
    );

    let mut desk = Desk::new("hand-close-slow", "slow");
    desk.sent(HandOrder::Place(MARKET));
    assert_eq!(desk.ask(HandOrder::Close), unsure, "one that hasn't filled");
    desk.step();
    let closing = NewOrder {
        closes: true,
        ..NewOrder::market(-0.25)
    };
    desk.sent(HandOrder::Place(closing));
    assert_eq!(desk.open().len(), 1, "it waits for the next price");
    assert!(
        desk.ask(HandOrder::Close).is_ok(),
        "one that closes can only make the position smaller"
    );
}

#[test]
fn a_strategys_market_order_holds_up_a_close_until_it_fills() {
    let mut desk = Desk::new("hand-close-strategy-slow", "slow");
    let strategy = desk.strategy(None);
    desk.sent(HandOrder::Place(MARKET));
    desk.step();
    desk.host.graph_mut().wake(strategy);
    desk.step();
    assert!(desk.open().iter().all(|order| order.strategy));
    let unsure = Err(HandOrderError::PositionUnsure);
    assert_eq!(desk.ask(HandOrder::Close), unsure);
    desk.step();
    assert!(desk.ask(HandOrder::Close).is_ok());
}

#[test]
fn what_a_strategy_buys_in_the_step_of_a_close_stays() {
    let mut desk = Desk::new("hand-close-strategy", "paper");
    let strategy = desk.strategy(None);
    desk.sent(HandOrder::Place(NewOrder::market(3.0)));
    let close = desk.ask(HandOrder::Close).unwrap();
    desk.host.graph_mut().wake(strategy);
    desk.step();
    assert!(matches!(desk.state(close), HandOrderState::Answered(_)));
    assert_eq!(desk.position().to_bits(), 1.0_f64.to_bits());
    desk.sent(HandOrder::Close);
    assert_eq!(desk.position().to_bits(), 0.0_f64.to_bits());
}

#[test]
fn a_close_goes_out_as_an_order_that_closes() {
    let mut desk = Desk::new("hand-close-row", "paper");
    desk.sent(HandOrder::Place(MARKET));
    desk.sent(HandOrder::Close);
    let wires = desk.host.graph().connections(desk.broker);
    let hand = wires.iter().find(|wire| wire.to == desk.broker.input(2));
    let rows = desk.host.graph().output(hand.unwrap().from).unwrap();
    let closes: Vec<_> = (0..rows.row_count())
        .map(|row| flag(rows, "closes", row).unwrap_or(false))
        .collect();
    assert_eq!(closes, [false, true]);
}

#[test]
fn a_stop_price_may_protect_what_a_close_leaves() {
    let mut desk = Desk::new("hand-close-and-stop", "paper");
    desk.sent(HandOrder::Place(NewOrder::market(-1.0)));
    let entry = NewOrder {
        closes: false,
        ..STOP
    };
    let entry = desk.sent(HandOrder::Place(entry));
    let close = desk.ask(HandOrder::Close).unwrap();
    // The close buys, and how much isn't known before it goes out.
    let refused = Err(HandOrderError::CancelsStop);
    assert_eq!(desk.ask(HandOrder::Cancel(entry)), refused);
    assert!(desk.host.withdraw_hand_order(close));
    assert!(desk.ask(HandOrder::Cancel(entry)).is_ok());
}

#[test]
fn a_position_the_broker_doesnt_tell_isnt_closed() {
    let mut desk = Desk::new("hand-close-untold", "paper");
    let told = BrokerPorts::of(desk.host.graph(), desk.broker).unwrap();
    let quiet = add_broker(&mut desk.host, "paper");
    let read = |positions| BrokerPorts { positions, ..told }.position(desk.host.graph());
    assert_eq!(read(told.positions), Ok(0.0));
    let not_told = Err(HandOrderError::PositionNotTold);
    assert_eq!(read(None), not_told, "it has no such output");
    assert_eq!(read(Some(told.fills)), Err(HandOrderError::NotReady));
    let not_run = read(Some(quiet.output(3)));
    assert_eq!(not_run, Err(HandOrderError::NotReady));
    desk.sent(HandOrder::Place(LIMIT));
    let read = |positions| BrokerPorts { positions, ..told }.position(desk.host.graph());
    assert_eq!(read(Some(told.open_orders)), not_told, "no number");
}

#[test]
fn a_close_beside_an_order_of_unknown_outcome_sells_what_is_held_and_no_more() {
    // The broker takes the sale and says nothing of it, and then its bars are built anew.
    let mut desk = Desk::new("hand-close-unknown", "mute");
    desk.close.set(1000.0);
    desk.sent(HandOrder::Place(NewOrder::market(2.0)));
    desk.close.set(100.0);
    desk.step();
    let (sale, _) = desk.went_out(HandOrder::Place(NewOrder::market(-2.0)));
    assert!(!desk.host.has_unknown_hand_order(desk.broker), "not yet");
    desk.rebuild_bars(Vec::new());
    desk.step();
    assert!(matches!(desk.state(sale), HandOrderState::Unknown(_)));
    assert!(desk.host.has_unknown_hand_order(desk.broker));
    assert!(!desk.host.has_unknown_hand_order(desk.bars), "of that one");
    let nothing = Err(HandOrderError::NothingHeld);
    assert_eq!(desk.ask(HandOrder::Close), nothing, "it was sold");
    desk.close.set(1000.0);
    desk.step();
    assert!(!desk.host.has_unknown_hand_order(desk.broker), "it spoke");

    // The broker fails in the step that brings the sale, before it takes it.
    let mut desk = Desk::new("hand-close-unknown-lost", "paper");
    desk.sent(HandOrder::Place(NewOrder::market(2.0)));
    desk.close.set(-1.0);
    let sale = desk.ask(HandOrder::Place(NewOrder::market(-2.0))).unwrap();
    desk.step();
    desk.close.set(100.0);
    desk.step();
    assert!(matches!(desk.state(sale), HandOrderState::Unknown(_)));
    assert!(desk.host.has_unknown_hand_order(desk.broker));
    assert_eq!(desk.position().to_bits(), 2.0_f64.to_bits());
    desk.sent(HandOrder::Close);
    assert_eq!(desk.position().to_bits(), 0.0_f64.to_bits());
    // Orders at the broker as it was set up before say nothing about it now.
    let next = description("paper", "ETH");
    desk.host.replace(desk.broker, next).unwrap();
    assert!(!desk.host.has_unknown_hand_order(desk.broker));
}

#[test]
fn a_cancel_of_unknown_outcome_is_no_unknown_order() {
    let mut desk = Desk::new("hand-unknown-cancel", "mute");
    desk.close.set(1000.0);
    let order = desk.sent(HandOrder::Place(LIMIT));
    desk.close.set(100.0);
    desk.step();
    let (cancel, _) = desk.went_out(HandOrder::Cancel(order));
    desk.rebuild_bars(Vec::new());
    desk.step();
    assert_eq!(desk.state(cancel), HandOrderState::Unknown(order));
    assert!(!desk.host.has_unknown_hand_order(desk.broker));
}

#[test]
fn only_the_users_yes_removes_a_stop() {
    let mut desk = Desk::new("hand-remove-stop", "paper");
    desk.sent(HandOrder::Place(MARKET));
    let stop = desk.sent(HandOrder::Place(STOP));
    let refused = Err(HandOrderError::CancelsStop);
    assert_eq!(desk.ask(HandOrder::Cancel(stop)), refused);
    let removed = desk.host.remove_stop(desk.broker, stop).unwrap();
    assert_eq!(desk.ask(HandOrder::Cancel(stop)), refused, "still");
    desk.step();
    assert_eq!(desk.state(removed), HandOrderState::Answered(stop));
    assert_eq!(desk.open(), []);
    let gone = desk.host.remove_stop(desk.broker, stop);
    assert_eq!(gone, Err(HandOrderError::UnknownOrder));
    let limit = desk.sent(HandOrder::Place(LIMIT));
    desk.host.remove_stop(desk.broker, limit).unwrap();
    desk.step();
    assert_eq!(
        desk.open(),
        [],
        "an order that is no stop goes the same way"
    );
}

#[test]
fn a_stop_that_was_just_moved_is_removed_with_the_one_in_its_place() {
    let mut desk = Desk::new("hand-remove-moved-stop", "mute");
    desk.close.set(1000.0);
    let stop = desk.sent(HandOrder::Place(STOP));
    desk.close.set(100.0);
    desk.step();
    let with = NewOrder {
        stop: Some(97.0),
        ..STOP
    };
    desk.went_out(HandOrder::Replace { order: stop, with });
    let removed = desk.host.remove_stop(desk.broker, stop).unwrap();
    desk.step();
    assert_eq!(desk.request(removed).cancels.len(), 2);
    desk.close.set(1000.0);
    desk.step();
    assert_eq!(desk.open(), []);
}

#[test]
fn a_stop_that_closes_is_one_without_a_position_too() {
    let mut desk = Desk::new("hand-stop-closes", "paper");
    let stop = desk.sent(HandOrder::Place(STOP));
    assert_eq!(desk.position().to_bits(), 0.0_f64.to_bits());
    let refused = Err(HandOrderError::CancelsStop);
    assert_eq!(desk.ask(HandOrder::Cancel(stop)), refused);
}

#[test]
fn an_order_waits_out_a_step_in_which_the_broker_starts_over() {
    type Edit = fn(&mut Desk);
    let edits: [(&str, Edit); 5] = [
        ("a strategy connected", |desk| {
            let strategy = add_broker(&mut desk.host, "forger");
            let input = desk.broker.input(1);
            desk.host
                .graph_mut()
                .connect(strategy.output(0), input)
                .unwrap();
        }),
        ("an undo of that", |desk| {
            let strategy = add_broker(&mut desk.host, "forger");
            let input = desk.broker.input(1);
            desk.host
                .graph_mut()
                .connect(strategy.output(0), input)
                .unwrap();
            desk.step();
            let _walked = desk.host.undo().unwrap();
        }),
        ("the bars wired again", |desk| {
            let (from, to) = (desk.bars.output(0), desk.broker.input(0));
            let graph = desk.host.graph_mut();
            graph.disconnect(to).unwrap();
            graph.connect(from, to).unwrap();
        }),
        ("the bars built again", |desk| desk.rebuild_bars(Vec::new())),
        ("the broker restarted", |desk| {
            desk.host.restart(desk.broker).unwrap();
        }),
    ];
    for (about, edit) in edits {
        let mut desk = Desk::new("hand-waits", "paper");
        let before = desk.now;
        let request = desk.ask(HandOrder::Place(LIMIT)).unwrap();
        edit(&mut desk);
        desk.step();
        let asked_in = desk.now;
        assert_eq!(desk.state(request), HandOrderState::Waiting, "{about}");
        assert_eq!(desk.open(), [], "{about}");
        desk.step();
        let HandOrderState::Answered(name) = desk.state(request) else {
            panic!("{about}: {:?}", desk.state(request));
        };
        assert!(desk.open().contains(&name), "{about}: {:?}", desk.open());
        assert!(name.time >= Timestamp(asked_in.min(before + 1) * SECOND));
        desk.step();
        let same = desk.open().iter().filter(|&&open| open == name).count();
        assert_eq!(same, 1, "{about}: once");
    }
}

#[test]
fn an_order_that_waited_too_long_is_never_sent_and_a_cancel_goes_on_waiting() {
    let mut desk = Desk::new("hand-late", "paper");
    let resting = desk.sent(HandOrder::Place(LIMIT));
    let bars = desk.host.graph_mut().disconnect(desk.broker.input(0));
    let order = desk.ask(HandOrder::Place(MARKET)).unwrap();
    let cancel = desk.ask(HandOrder::Cancel(resting)).unwrap();
    for second in 1..=10 {
        desk.step();
        assert_eq!(desk.state(order), HandOrderState::Waiting, "{second}");
    }
    desk.step();
    let too_late = HandOrderState::NotSent(HandOrderError::TooLate);
    assert_eq!(desk.state(order), too_late);
    assert_eq!(desk.state(cancel), HandOrderState::Waiting);
    let input = desk.broker.input(0);
    desk.host.graph_mut().connect(bars.unwrap(), input).unwrap();
    desk.step();
    desk.step();
    assert_eq!(desk.state(cancel), HandOrderState::Answered(resting));
    assert_eq!(desk.open(), []);
    assert_eq!(desk.position().to_bits(), 0.0_f64.to_bits());
    assert_eq!(desk.state(order), too_late, "for good");
}

#[test]
fn the_time_of_the_steps_counts_as_waiting_too() {
    let mut desk = Desk::new("hand-late-steps", "paper");
    let order = desk.ask(HandOrder::Place(MARKET)).unwrap();
    // The wall clock stands still, and the first step begins the wait.
    let wall = desk.wall.get();
    for second in 0..=11 {
        desk.rebuild_bars(Vec::new());
        desk.wall.set(wall - SECOND);
        desk.step();
        let expected = if second <= 10 {
            HandOrderState::Waiting
        } else {
            HandOrderState::NotSent(HandOrderError::TooLate)
        };
        assert_eq!(desk.state(order), expected, "{second}");
    }
}

#[test]
fn time_the_machine_slept_counts_as_waiting() {
    let mut desk = Desk::new("hand-asleep", "paper");
    let order = desk.ask(HandOrder::Place(MARKET)).unwrap();
    desk.wall.set(desk.wall.get() + 60 * SECOND);
    desk.step();
    assert_eq!(
        desk.state(order),
        HandOrderState::NotSent(HandOrderError::TooLate)
    );
    assert_eq!(desk.position().to_bits(), 0.0_f64.to_bits());
}

#[test]
fn a_cancel_whose_order_is_gone_ends_without_a_row() {
    let mut desk = Desk::new("hand-cancel-gone", "paper");
    let resting = desk.sent(HandOrder::Place(LIMIT));
    let first = desk.ask(HandOrder::Cancel(resting)).unwrap();
    assert_eq!(
        desk.ask(HandOrder::Cancel(resting)),
        Ok(first),
        "the same cancel, asked for twice"
    );
    // Restarting builds the broker again, and the test broker keeps nothing then.
    desk.host.restart(desk.broker).unwrap();
    desk.step();
    desk.step();
    assert_eq!(desk.state(first), HandOrderState::AlreadyEnded(resting));
}

#[test]
fn a_clock_set_back_sends_nothing_twice_and_drops_nothing() {
    let mut desk = Desk::new("hand-clock-back", "paper");
    desk.now = 100;
    let first = desk.sent(HandOrder::Place(LIMIT));
    assert_eq!(first, by_hand(101));
    desk.now = 50;
    let names = [(); 3].map(|()| desk.sent(HandOrder::Place(LIMIT)));
    let after = [1, 2, 3].map(|step| 101 * SECOND + step);
    assert_eq!(names.map(|name| name.time.0), after);
    assert_eq!(desk.open().len(), 4, "each once: {:?}", desk.open());
    assert_eq!(desk.written(), [&[101 * SECOND][..], &after].concat());
}

#[test]
fn a_node_added_before_the_clock_went_back_still_sends() {
    let mut desk = Desk::without_node("hand-clock-start", "paper");
    desk.now = 100;
    desk.host.connect_hand_orders(desk.broker).unwrap();
    desk.step();
    desk.step();
    desk.now = 50;
    let name = desk.sent(HandOrder::Place(LIMIT));
    assert_eq!(name.time.0, 101 * SECOND + 1, "after the node's start");
    assert_eq!(desk.open(), [name]);
}

#[test]
fn a_request_that_waits_can_be_taken_back() {
    let mut desk = Desk::new("hand-withdraw", "paper");
    let request = desk.ask(HandOrder::Place(MARKET)).unwrap();
    assert!(desk.host.withdraw_hand_order(request));
    assert!(!desk.host.withdraw_hand_order(request), "once");
    desk.step();
    assert_eq!(desk.state(request), HandOrderState::Withdrawn);
    assert_eq!(desk.position().to_bits(), 0.0_f64.to_bits());
    let sent = desk.ask(HandOrder::Place(LIMIT)).unwrap();
    desk.step();
    assert!(!desk.host.withdraw_hand_order(sent), "it has a name now");
    assert_eq!(desk.open().len(), 1);
    assert!(!desk.host.withdraw_hand_order(HandOrderRequest(u64::MAX)));
}

#[test]
fn an_order_without_an_answer_is_not_sent_again() {
    let mut desk = Desk::new("hand-unanswered", "paper");
    // The broker fails at this bar, so the row that comes with it is lost.
    desk.close.set(-1.0);
    let request = desk.ask(HandOrder::Place(MARKET)).unwrap();
    desk.step();
    let unanswered = HandOrderState::Unknown(by_hand(3));
    assert_eq!(desk.state(request), unanswered);
    desk.close.set(100.0);
    for _ in 0..5 {
        desk.step();
    }
    assert_eq!(desk.state(request), unanswered);
    assert_eq!(desk.position().to_bits(), 0.0_f64.to_bits());
    assert_eq!(desk.written(), [3 * SECOND]);
}

#[test]
fn an_order_that_shows_up_late_is_known_after_all() {
    let mut desk = Desk::new("hand-late-answer", "mute");
    let request = desk.ask(HandOrder::Place(LIMIT)).unwrap();
    let sent = HandOrderState::Sent(by_hand(3));
    for _ in 0..3 {
        desk.step();
        assert_eq!(desk.state(request), sent, "no answer is no news");
    }
    let (from, to) = (desk.bars.output(0), desk.broker.input(0));
    let graph = desk.host.graph_mut();
    graph.disconnect(to).unwrap();
    graph.connect(from, to).unwrap();
    desk.step();
    assert_eq!(
        desk.state(request),
        HandOrderState::Unknown(by_hand(3)),
        "the broker started over"
    );
    // The broker keeps its orders, and now it speaks.
    desk.close.set(1000.0);
    desk.step();
    assert_eq!(desk.state(request), HandOrderState::Answered(by_hand(3)));
    assert_eq!(desk.open(), [by_hand(3)]);
}

#[test]
fn a_broker_that_failed_gets_the_next_order_all_the_same() {
    let mut desk = Desk::new("hand-failed", "paper");
    desk.close.set(-1.0);
    desk.step();
    desk.close.set(100.0);
    let request = desk.ask(HandOrder::Place(LIMIT)).unwrap();
    for _ in 0..2 {
        // No new bar comes, so only the host can wake the broker.
        desk.now += 1;
        let _stepped = desk.host.step(Timestamp(desk.now * SECOND));
    }
    assert!(
        matches!(desk.state(request), HandOrderState::Answered(_)),
        "{:?}",
        desk.state(request)
    );
    assert_eq!(desk.open().len(), 1);
}

#[test]
fn a_broker_that_waits_is_woken_at_most_once_a_second() {
    let mut desk = Desk::new("hand-wakes", "paper");
    let bars = desk.broker.input(0);
    desk.host.graph_mut().disconnect(bars).unwrap();
    desk.ask(HandOrder::Place(LIMIT)).unwrap();
    let start = desk.now * SECOND;
    let steps = [
        (SECOND, true),
        (SECOND, false),
        (SECOND + 1, false),
        (2 * SECOND - 1, false),
        (2 * SECOND, true),
        (2 * SECOND + 1, false),
        // The clock goes back.
        (SECOND / 2, true),
        (SECOND / 2 + 1, false),
        (3 * SECOND / 2, true),
    ];
    for (step, (after, is_woken)) in steps.into_iter().enumerate() {
        let _failed = desk.host.step(Timestamp(start + after));
        let journal = desk.host.graph_mut().take_journal();
        let node = desk.broker;
        let edits = &journal.steps.last().unwrap().edits;
        assert_eq!(edits.contains(&HostEdit::Wake { node }), is_woken, "{step}");
    }
}

#[test]
fn one_undo_takes_back_the_broker_and_the_hosts_node() {
    let mut desk = Desk::without_node("hand-undo-both", "paper");
    desk.host
        .graph_mut()
        .begin_group_with_label("Paper account");
    let broker = add_broker(&mut desk.host, "paper");
    let bars = desk.bars.output(0);
    let graph = desk.host.graph_mut();
    graph.connect(bars, broker.input(0)).unwrap();
    let hand = desk.host.connect_hand_orders(broker).unwrap();
    desk.host.graph_mut().end_group();
    assert_eq!(desk.host.graph().owner(hand), Some(Owner::Node(broker)));
    let gone =
        |desk: &Desk| [broker, hand].map(|node| desk.host.graph().description(node).is_none());
    let _walked = desk.host.undo().unwrap();
    assert_eq!(gone(&desk), [true; 2]);
    let _walked = desk.host.redo().unwrap();
    assert_eq!(gone(&desk), [false; 2]);
    desk.broker = broker;
    desk.step();
    desk.step();
    desk.sent(HandOrder::Place(MARKET));
}

#[test]
fn an_undo_and_a_redo_of_the_hosts_node_send_nothing() {
    let mut desk = Desk::without_node("hand-undo", "paper");
    let (host, broker) = (&mut desk.host, desk.broker);
    let hand = host.connect_hand_orders(broker).unwrap();
    assert_eq!(host.connect_hand_orders(broker), Ok(hand), "it has one");
    desk.step();
    desk.step();
    desk.sent(HandOrder::Place(MARKET));
    let waiting = desk.ask(HandOrder::Place(MARKET)).unwrap();
    let _walked = desk.host.undo().unwrap();
    assert!(desk.host.graph().description(hand).is_none());
    desk.step();
    assert_eq!(
        desk.state(waiting),
        HandOrderState::NotSent(HandOrderError::NotConnected)
    );
    let _walked = desk.host.redo().unwrap();
    for _ in 0..3 {
        desk.step();
    }
    assert_eq!(desk.written(), [0; 0], "no row comes back");
    assert_eq!(desk.position().to_bits(), 1.0_f64.to_bits());
}

#[test]
fn removing_the_broker_takes_the_hosts_node_along_and_ends_what_waits() {
    let mut desk = Desk::new("hand-remove", "paper");
    let [hand] = desk.host.graph().owned_by(Owner::Node(desk.broker))[..] else {
        panic!("one node");
    };
    let resting = desk.sent(HandOrder::Place(LIMIT));
    let requests = [HandOrder::Place(MARKET), HandOrder::Cancel(resting)]
        .map(|order| desk.ask(order).unwrap());
    assert!(desk.host.graph_mut().remove(desk.broker));
    assert!(desk.host.graph().description(hand).is_none());
    desk.step();
    let gone = HandOrderState::NotSent(HandOrderError::BrokerGone);
    assert_eq!(requests.map(|request| desk.state(request)), [gone; 2]);
    assert_eq!(
        desk.ask(HandOrder::Place(MARKET)),
        Err(HandOrderError::NoSuchBroker)
    );
}

#[test]
fn a_node_that_feeds_a_second_reader_sends_nothing() {
    let mut desk = Desk::new("hand-second-reader", "paper");
    let request = desk.ask(HandOrder::Place(MARKET)).unwrap();
    let spy = add_broker(&mut desk.host, "forger");
    let wires = desk.host.graph().connections(desk.broker);
    let hand = wires.iter().find(|wire| wire.to == desk.broker.input(2));
    let from = hand.unwrap().from;
    let graph = desk.host.graph_mut();
    graph.connect(from, spy.input(0)).unwrap();
    desk.step();
    let refused = HandOrderError::FeedsOthers;
    assert_eq!(desk.state(request), HandOrderState::NotSent(refused));
    assert_eq!(desk.ask(HandOrder::Place(MARKET)), Err(refused));
    assert_eq!(desk.host.connect_hand_orders(desk.broker), Err(refused));
    assert_eq!(desk.written(), [0; 0]);
}

#[test]
fn a_panel_that_shows_the_orders_by_hand_is_no_second_reader() {
    let mut desk = Desk::new("hand-viewed", "paper");
    let wires = desk.host.graph().connections(desk.broker);
    let hand = wires.iter().find(|wire| wire.to == desk.broker.input(2));
    let from = hand.unwrap().from;
    let graph = desk.host.graph_mut();
    let panel = add_viewer(graph, &[from]);
    graph.connect_view(from, panel.input(0)).unwrap();
    let request = desk.ask(HandOrder::Place(MARKET)).unwrap();
    desk.step();
    assert!(matches!(desk.state(request), HandOrderState::Answered(_)));
}

const BY_HAND: &str = "orders-by-hand";

/// The tag for lack of which the graph refused a wire.
#[track_caller]
fn missing_tag(wired: Result<(), ConnectError>) -> String {
    let Err(ConnectError::Mismatch {
        mismatch: SchemaMismatch::MissingTag { tag },
        ..
    }) = wired
    else {
        panic!("{wired:?}");
    };
    tag
}

#[test]
fn no_plugin_can_feed_a_brokers_orders_by_hand() {
    let mut desk = Desk::without_node("hand-forged", "paper");
    let forger = add_broker(&mut desk.host, "forger");
    let input = desk.broker.input(2);
    let graph = desk.host.graph_mut();
    let tags = &graph.outputs(forger).unwrap()[0].tags;
    assert_eq!(tags, &["orders", "orders-live"], "what it was granted");
    // It does try: it has an order in the user's name to send.
    desk.step();
    let sent = desk.host.graph().output(forger.output(0)).unwrap();
    assert_eq!(number(sent, "quantity", 0), Some(1.0));
    let graph = desk.host.graph_mut();
    assert_eq!(missing_tag(graph.connect(forger.output(0), input)), BY_HAND);
    let wired = graph.connect_feedback(forger.output(0), input);
    assert_eq!(missing_tag(wired), BY_HAND);
    assert!(graph.connect(desk.bars.output(0), input).is_err());
    // Nor by passing on what the host's node writes.
    let hand = desk.host.connect_hand_orders(desk.broker).unwrap();
    let graph = desk.host.graph_mut();
    graph.disconnect(input).unwrap();
    graph.connect(hand.output(0), forger.input(0)).unwrap();
    let passed_on = &graph.outputs(forger).unwrap()[0];
    let has_all = passed_on.columns.iter().any(|own| own.name == "strategy");
    assert!(has_all, "it passes on every column, and every tag it can");
    assert_eq!(passed_on.tags, ["orders", "orders-live"]);
    assert_eq!(missing_tag(graph.connect(forger.output(0), input)), BY_HAND);
    assert_eq!(
        desk.ask(HandOrder::Place(MARKET)),
        Err(HandOrderError::NotConnected)
    );
}

#[test]
fn what_a_plugin_sends_counts_as_a_strategys_order_only() {
    let mut desk = Desk::new("hand-hostile", "paper");
    let forger = add_broker(&mut desk.host, "forger");
    let graph = desk.host.graph_mut();
    graph
        .connect(forger.output(0), desk.broker.input(1))
        .unwrap();
    desk.step();
    let before = desk.output(0).row_count();
    desk.host.graph_mut().wake(forger);
    desk.step();
    assert_eq!(desk.output(0).row_count(), before + 1, "its order arrives");
    assert_eq!(desk.position().to_bits(), 1.0_f64.to_bits());
    assert_eq!(desk.output(1).row_count(), 0, "and not as the user's");
    assert_eq!(desk.written(), [0; 0]);
}

/// A strategy that buys one in each step in which it is woken: at `limit`, or at the market.
#[derive(Debug)]
pub(crate) struct Strategy {
    pub(crate) limit: Option<f64>,
}

impl Node for Strategy {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        let columns = [
            ("time", ColumnType::Timestamp),
            ("id", ColumnType::I64),
            ("quantity", ColumnType::F64),
            ("limit", ColumnType::F64),
            ("stop", ColumnType::F64),
            ("until", ColumnType::Timestamp),
            ("cancels", ColumnType::Timestamp),
        ];
        vec![Schema {
            columns: (columns.into_iter())
                .map(|(name, kind)| ColumnSpec::new(name, kind))
                .collect(),
            key: Some(ColumnType::Timestamp),
            tags: vec!["orders".into()],
        }]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        if context.starting_over() {
            let none = Dataset::empty(&self.outputs()[0]).unwrap();
            return Ok(vec![vec![Change::Reset(none)]]);
        }
        let missing = || Validity::from_bools([false]);
        let no_price = || ColumnValues::F64(vec![0.0]);
        let no_time = || ColumnValues::Timestamp(vec![Timestamp(0)]);
        let columns = vec![
            Column::new("time", ColumnValues::Timestamp(vec![context.now()])),
            Column::new("id", ColumnValues::I64(vec![0])),
            Column::new("quantity", ColumnValues::F64(vec![1.0])),
            Column::with_validity(
                "limit",
                ColumnValues::F64(vec![self.limit.unwrap_or_default()]),
                Validity::from_bools([self.limit.is_some()]),
            ),
            Column::with_validity("stop", no_price(), missing()),
            Column::with_validity("until", no_time(), missing()),
            Column::with_validity("cancels", no_time(), missing()),
        ];
        let order = Dataset::new(columns, Some("time")).unwrap();
        Ok(vec![vec![Change::Append(order)]])
    }
}

#[test]
fn a_strategys_order_is_cancelled_by_hand_and_the_users_of_that_time_stays() {
    let mut desk = Desk::new("hand-strategy", "paper");
    let strategy = desk.strategy(Some(90.0));
    // Both are placed in one step, so only whose they are tells them apart.
    desk.host.graph_mut().wake(strategy);
    let own = desk.sent(HandOrder::Place(LIMIT));
    let theirs = OrderName {
        strategy: true,
        ..own
    };
    let mut open = desk.open();
    open.sort_unstable();
    assert_eq!(open, [own, theirs]);
    let change = HandOrder::Replace {
        order: theirs,
        with: MOVED,
    };
    assert_eq!(desk.ask(change), Err(HandOrderError::StrategyOrder));
    let answers = desk.output(1).row_count();
    assert_eq!(desk.sent(HandOrder::Cancel(theirs)), theirs);
    assert_eq!(desk.open(), [own]);
    assert_eq!(desk.output(1).row_count(), answers, "none by hand");
    assert_eq!(desk.sent(HandOrder::Cancel(own)), own);
    assert_eq!(desk.open(), []);
    assert_eq!(desk.output(1).row_count(), answers + 1);
}

#[test]
fn a_live_broker_gets_no_order_and_no_node_for_paper() {
    let mut desk = Desk::without_node("hand-live", "paper");
    let live = add_broker(&mut desk.host, "live");
    let bars = desk.bars.output(0);
    let graph = desk.host.graph_mut();
    graph.connect(bars, live.input(0)).unwrap();
    assert_eq!(
        desk.host.connect_hand_orders(live),
        Err(HandOrderError::Live)
    );
    let hand = desk.host.connect_hand_orders(desk.broker).unwrap();
    let wired = desk.host.graph_mut().connect(hand.output(0), live.input(2));
    assert!(wired.is_err(), "the tags don't fit");
    desk.step();
    desk.step();
    let refused = desk.host.order_by_hand(live, HandOrder::Place(MARKET));
    assert_eq!(refused, Err(HandOrderError::Live));
}

#[test]
fn a_node_that_is_no_broker_takes_no_orders() {
    let mut desk = Desk::without_node("hand-no-broker", "paper");
    let bars = desk.bars;
    assert_eq!(
        desk.host.connect_hand_orders(bars),
        Err(HandOrderError::TakesNone)
    );
    let forger = add_broker(&mut desk.host, "forger");
    desk.host.connect_hand_orders(forger).unwrap();
    assert_eq!(
        desk.host.order_by_hand(forger, HandOrder::Place(MARKET)),
        Err(HandOrderError::TakesNone),
        "it has the input, and no outputs to answer with"
    );
    assert_eq!(
        desk.ask(HandOrder::Place(MARKET)),
        Err(HandOrderError::NotConnected)
    );
    desk.host.connect_hand_orders(desk.broker).unwrap();
    assert_eq!(
        desk.ask(HandOrder::Place(MARKET)),
        Err(HandOrderError::NotReady),
        "it hasn't run yet"
    );
}

#[test]
fn a_workspace_opened_again_forgets_the_orders_and_takes_new_ones() {
    let mut desk = Desk::new("hand-restart", "paper");
    desk.sent(HandOrder::Place(MARKET));
    let waiting = desk.ask(HandOrder::Place(MARKET)).unwrap();
    let close = Rc::clone(&desk.close);
    let saved = desk.host.graph().save();
    let report = desk.host.run_loaded(&saved).unwrap();
    // No plugin makes the test's bars, so they come back as a node of the test's again.
    assert_eq!(report.unbuilt.len(), 1);
    desk.bars = desk
        .host
        .graph_mut()
        .add_node(Box::new(Bars::new(&close)), native("bars"));
    let (from, to) = (desk.bars.output(0), desk.broker.input(0));
    desk.host.graph_mut().connect(from, to).unwrap();
    assert_eq!(
        desk.state(waiting),
        HandOrderState::NotSent(HandOrderError::BrokerGone)
    );
    desk.step();
    desk.step();
    assert_eq!(desk.written(), [0; 0], "nothing from before");
    let name = desk.sent(HandOrder::Place(LIMIT));
    assert_eq!(desk.open(), [name], "and a new order arrives");
    assert_eq!(desk.sent(HandOrder::Cancel(name)), name);
    assert_eq!(desk.open(), []);
}

#[test]
fn the_host_remembers_a_bounded_number_of_requests() {
    let mut desk = Desk::new("hand-bounded", "mute");
    let first = desk.ask(HandOrder::Place(LIMIT)).unwrap();
    desk.step();
    let mut withdrawn = Vec::new();
    for _ in 0..=MAX_REMEMBERED {
        let request = desk.ask(HandOrder::Place(LIMIT)).unwrap();
        desk.host.withdraw_hand_order(request);
        withdrawn.push(request);
    }
    desk.step();
    assert_eq!(
        desk.host.hand_order_state(withdrawn[0]),
        None,
        "the oldest that is done"
    );
    let last = *withdrawn.last().unwrap();
    assert_eq!(desk.state(last), HandOrderState::Withdrawn);
    assert!(
        matches!(desk.state(first), HandOrderState::Sent(_)),
        "one the broker may still answer stays longer"
    );
    let waiting = [(); MAX_WAITING].map(|()| desk.ask(HandOrder::Place(LIMIT)).unwrap());
    assert_eq!(
        desk.ask(HandOrder::Place(LIMIT)),
        Err(HandOrderError::TooManyWaiting)
    );
    assert!(
        waiting
            .iter()
            .all(|&request| desk.state(request) == HandOrderState::Waiting)
    );
}

#[test]
fn a_shared_study_has_no_node_for_orders_by_hand() {
    let mut desk = Desk::new("hand-share", "paper");
    let hand = desk.host.connect_hand_orders(desk.broker).unwrap();
    let nodes = [("hand".to_owned(), hand)];
    let shared = desk
        .host
        .export_study_set(ChartId(1), &nodes, Some(desk.bars), About::default());
    assert!(
        matches!(shared, Err(ShareExportError::NoSuchNode(node)) if node == hand),
        "{shared:?}"
    );
}

#[test]
fn a_broker_that_asks_for_more_columns_says_so() {
    let mut desk = Desk::without_node("hand-greedy", "greedy");
    for undo_limit in [1000, 0] {
        desk.host.graph_mut().set_undo_limit(undo_limit);
        assert_eq!(
            desk.host.connect_hand_orders(desk.broker),
            Err(HandOrderError::OtherColumns)
        );
        let nodes = desk.host.graph().descriptions().count();
        assert_eq!(nodes, 2, "the graph is as it was");
    }
}

#[test]
fn a_cancel_that_waits_is_checked_again_before_it_goes() {
    let mut desk = Desk::new("hand-second-check", "paper");
    // As if the order had become a stop after the app asked to cancel it.
    desk.sent(HandOrder::Place(MARKET));
    let stop = desk.sent(HandOrder::Place(STOP));
    let late = desk.ask(HandOrder::Place(LIMIT)).unwrap();
    let request = desk.host.hand_orders.requests.get_mut(&late).unwrap();
    request.order = HandOrder::Cancel(stop);
    request.line = vec![stop];
    desk.step();
    let refused = HandOrderError::CancelsStop;
    assert_eq!(desk.state(late), HandOrderState::NotSent(refused));
    assert!(desk.open().contains(&stop));
}

#[test]
fn every_reason_has_words_of_its_own() {
    use HandOrderError as Error;
    let reasons = [
        Error::NoSuchBroker,
        Error::TakesNone,
        Error::Live,
        Error::InputTaken,
        Error::OtherColumns,
        Error::NotConnected,
        Error::FeedsOthers,
        Error::NotReady,
        Error::NotANumber,
        Error::NoSize,
        Error::WrongSide,
        Error::StopLossOnClosing,
        Error::TargetOnClosing,
        Error::UnknownOrder,
        Error::StrategyOrder,
        Error::NothingHeld,
        Error::PositionUnsure,
        Error::PositionNotTold,
        Error::CancelsStop,
        Error::ReplacesStop,
        Error::TooManyWaiting,
        Error::TooLate,
        Error::BrokerGone,
        Error::BrokerChanged,
        Error::PanelDisconnected,
        Error::QuestionOver,
    ];
    let words: BTreeSet<String> = reasons.iter().map(ToString::to_string).collect();
    assert_eq!(words.len(), reasons.len());
    assert!(words.iter().all(|words| !words.is_empty()));
}

/// `open_orders` with one order of time 3 and id 0, and `strategy` as given.
fn open_orders(strategy: Column) -> Dataset {
    let columns = vec![
        Column::new("time", ColumnValues::Timestamp(vec![Timestamp(3)])),
        Column::new("id", ColumnValues::I64(vec![0])),
        strategy,
    ];
    Dataset::new(columns, Some("time")).unwrap()
}

#[test]
fn orders_that_cant_be_read_are_not_taken_for_ended() {
    let name = OrderName {
        strategy: false,
        time: Timestamp(3),
        id: 0,
    };
    let flags = |value| ColumnValues::Bool(vec![value]);
    let read = open_orders(Column::new("strategy", flags(false)));
    assert_eq!(open_row(&read, name), Ok(Some(0)));
    let strategys = open_orders(Column::new("strategy", flags(true)));
    assert_eq!(open_row(&strategys, name), Ok(None));
    let another = OrderName { id: 1, ..name };
    assert_eq!(open_row(&read, another), Ok(None));
    let missing = Column::with_validity("strategy", flags(false), Validity::from_bools([false]));
    let not_a_flag = Column::new("strategy", ColumnValues::I64(vec![0]));
    for column in [missing, not_a_flag] {
        let unreadable = open_row(&open_orders(column), name);
        assert_eq!(unreadable, Err(HandOrderError::NotReady));
    }
}

/// Only the app may place an order in the user's name. Nothing in this crate calls the host for it:
/// not a command, the palette, a plan, the developer channel or what a plugin asks.
#[test]
fn nothing_in_the_crate_places_an_order_by_hand() {
    let found = sources();
    let callers: Vec<&str> = found
        .iter()
        .filter(|(_, text)| {
            ["order_by_hand(", "remove_stop(", "HandOrdersOutbox"]
                .iter()
                .any(|call| text.contains(call))
        })
        .map(|(path, _)| path.as_str())
        .collect();
    assert!(!callers.is_empty(), "the definition itself");
    for path in callers {
        let may = ["/src/host/hand_orders", "/order_tests.rs"];
        assert!(may.iter().any(|part| path.contains(part)), "{path}");
    }
}
