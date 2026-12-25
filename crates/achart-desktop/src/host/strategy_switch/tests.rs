//! A broker's strategy switched off and on, with the test broker (`achart-test-plugin-broker`) and
//! a strategy that sends what the test tells it. What a broker does with a reset of the strategy is
//! the test broker's own doing, so the rules for that are tested in `achart-trading`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node,
    NodeDescription, NodeError, NodeFactory, NodeId, Schema, Timestamp, Validity,
};
use achart_host::{RecordConfig, StrategySwitch, read_manifest};
use achart_host_wasmtime::testing::replay;

use super::{StrategySwitchError, SwitchedOff};
use crate::host::loading::tests::{finish_after_wakes, rings};
use crate::host::tests::test_broker::{
    Bars, SECOND, add_broker, broker_settings, load_broker, native, sent,
};
use crate::host::tests::{host, sources, wasm};
use crate::tests::empty_folder;
use crate::{Approval, DesktopError, Host};

/// An order of the strategy: when it was placed, for how much, and at which limit or stop.
#[derive(Clone, Copy, Debug)]
struct Order {
    time: i64,
    quantity: f64,
    limit: Option<f64>,
    stop: Option<f64>,
}

/// A strategy that sends the orders the test gives it. When it starts over, it sends all of them
/// again as its history.
#[derive(Debug)]
struct Strategy {
    orders: Rc<RefCell<Vec<Order>>>,
    sent: usize,
    /// Whether it starts over by itself in its next update.
    again: Rc<Cell<bool>>,
}

impl Strategy {
    fn new(orders: &Rc<RefCell<Vec<Order>>>) -> Self {
        Self {
            orders: Rc::clone(orders),
            sent: 0,
            again: Rc::default(),
        }
    }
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
        let starts_over = self.again.take() || context.starting_over();
        if starts_over {
            self.sent = 0;
        }
        let orders = self.orders.borrow();
        let rows = orders.get(self.sent..).unwrap_or_default();
        self.sent = orders.len();
        if rows.is_empty() && !starts_over {
            return Ok(vec![Vec::new()]);
        }
        let times = |time: fn(&Order) -> i64| {
            ColumnValues::Timestamp(rows.iter().map(|row| Timestamp(time(row))).collect())
        };
        let numbers =
            |number: fn(&Order) -> f64| ColumnValues::F64(rows.iter().map(number).collect());
        let price = |name, price: fn(&Order) -> Option<f64>| {
            let set = Validity::from_bools(rows.iter().map(|row| price(row).is_some()));
            let values = rows.iter().map(|row| price(row).unwrap_or_default());
            Column::with_validity(name, ColumnValues::F64(values.collect()), set)
        };
        let unset = || Validity::from_bools(rows.iter().map(|_| false));
        let columns = vec![
            Column::new("time", times(|row| row.time)),
            Column::new("id", ColumnValues::I64(vec![0; rows.len()])),
            Column::new("quantity", numbers(|row| row.quantity)),
            price("limit", |row| row.limit),
            price("stop", |row| row.stop),
            Column::with_validity("until", times(|_| 0), unset()),
            Column::with_validity("cancels", times(|_| 0), unset()),
        ];
        let rows = Dataset::new(columns, Some("time")).unwrap();
        Ok(vec![vec![sent(starts_over, rows)]])
    }
}

/// A broker of the app's own, which takes a strategy's orders and does nothing with them.
#[derive(Debug)]
struct NativeBroker(Vec<Schema>);

impl Node for NativeBroker {
    fn inputs(&self) -> Vec<Schema> {
        self.0.clone()
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        _: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(Vec::new())
    }
}

/// Adds a broker of the app's own, which has no gate and no switch.
fn native_broker(host: &mut Host) -> NodeId {
    let orders = Strategy::new(&Rc::default()).outputs();
    let broker = NativeBroker(orders);
    assert!(!broker.journaled());
    let graph = host.graph_mut();
    graph.add_node(Box::new(broker), native("native-broker"))
}

/// The description of a test broker of `kind`.
fn description(kind: &str) -> NodeDescription {
    NodeDescription {
        kind: "test.broker".into(),
        settings: broker_settings(kind),
        settings_version: 1,
    }
}

/// Builds the strategy `node`, and every other node with `plugins`.
struct WithStrategy<'a> {
    node: NodeId,
    orders: Rc<RefCell<Vec<Order>>>,
    plugins: &'a mut dyn NodeFactory,
}

impl NodeFactory for WithStrategy<'_> {
    fn build(
        &mut self,
        node: NodeId,
        description: &NodeDescription,
    ) -> Result<Box<dyn Node>, NodeError> {
        if node == self.node {
            Ok(Box::new(Strategy::new(&self.orders)))
        } else {
            self.plugins.build(node, description)
        }
    }
}

/// A host with a broker, fed by bars and a strategy, and by the user.
pub(in crate::host) struct Desk {
    pub(in crate::host) host: Host,
    bars: NodeId,
    strategy: NodeId,
    pub(in crate::host) broker: NodeId,
    /// The close of the next bars.
    close: Rc<Cell<f64>>,
    orders: Rc<RefCell<Vec<Order>>>,
    /// Whether the strategy starts over by itself in the next step.
    again: Rc<Cell<bool>>,
    /// The step's clock, in seconds.
    pub(in crate::host) now: i64,
}

impl Desk {
    /// The desk after two steps, so the broker runs.
    pub(in crate::host) fn new(test: &str) -> Self {
        let mut desk = Self::before_its_first_step(test, "paper", Vec::new());
        desk.step();
        desk.step();
        desk
    }

    /// The desk with a broker of `kind` and a strategy that has sent `history` already.
    fn before_its_first_step(test: &str, kind: &str, history: Vec<Order>) -> Self {
        let mut host = host(&empty_folder(test));
        load_broker(&mut host);
        let orders = Rc::new(RefCell::new(history));
        let strategy = Strategy::new(&orders);
        let again = Rc::clone(&strategy.again);
        let broker = add_broker(&mut host, kind);
        let close = Rc::new(Cell::new(100.0));
        let graph = host.graph_mut();
        let bars = graph.add_node(Box::new(Bars::new(&close)), native("bars"));
        let strategy = graph.add_node(Box::new(strategy), native("strategy"));
        let mut desk = Self {
            host,
            bars,
            strategy,
            broker,
            close,
            orders,
            again,
            now: 0,
        };
        desk.feed(broker);
        if kind != "plain" {
            desk.host.connect_hand_orders(broker).unwrap();
        }
        desk
    }

    /// Feeds `broker` with the bars and the strategy.
    fn feed(&mut self, broker: NodeId) {
        let (bars, strategy) = (self.bars.output(0), self.strategy.output(0));
        let graph = self.host.graph_mut();
        graph.connect(bars, broker.input(0)).unwrap();
        graph.connect(strategy, broker.input(1)).unwrap();
    }

    /// Adds another broker of `kind`, which the same bars and strategy feed, and steps twice.
    fn another(&mut self, kind: &str) -> NodeId {
        let broker = add_broker(&mut self.host, kind);
        self.feed(broker);
        self.step();
        self.step();
        broker
    }

    /// Builds `broker` again with the settings of `kind`, and steps twice.
    fn rebuild(&mut self, broker: NodeId, kind: &str) {
        self.host.replace(broker, description(kind)).unwrap();
        self.step();
        self.step();
    }

    /// Loads the test broker's plugin again, as when its file changed, and steps twice.
    fn reload_the_broker(&mut self) {
        let wasm = wasm("achart-test-plugin-broker");
        let permissions = read_manifest(&wasm).unwrap().permissions;
        let approval = Approval {
            asked: permissions.clone(),
            approved: permissions,
        };
        let rings = rings(&self.host);
        self.host
            .begin_reload("test.broker", wasm, &approval)
            .unwrap();
        let finished = finish_after_wakes(&mut self.host, &rings, 1);
        assert!(finished[0].result.is_ok(), "{finished:?}");
        self.step();
        self.step();
    }

    /// Builds the strategy again, and with it the brokers it feeds, as a reload of its plugin does,
    /// and steps twice.
    fn build_the_strategy_again(&mut self) {
        let node = self.strategy;
        let orders = Rc::clone(&self.orders);
        let restarted = self.host.with_factory(|graph, plugins| {
            let mut factory = WithStrategy {
                node,
                orders,
                plugins,
            };
            graph.restart(node, &mut factory)
        });
        restarted.unwrap();
        self.step();
        self.step();
    }

    /// Steps a second later, with a new bar.
    pub(in crate::host) fn step(&mut self) {
        self.try_step().unwrap();
    }

    /// As [`step`](Self::step), for one in which a node may fail.
    fn try_step(&mut self) -> Result<(), DesktopError> {
        self.now += 1;
        let graph = self.host.graph_mut();
        graph.wake(self.bars);
        graph.wake(self.strategy);
        self.host.step(Timestamp(self.now * SECOND))
    }

    /// The strategy places an order for `quantity` in the next step, which this runs. Returns when
    /// it was placed.
    pub(in crate::host) fn strategy_places(
        &mut self,
        quantity: f64,
        limit: Option<f64>,
        stop: Option<f64>,
    ) -> Timestamp {
        let time = self.strategy_will_place(quantity, limit, stop);
        self.step();
        time
    }

    /// The strategy places an order for `quantity` in the next step. Returns when it will be
    /// placed.
    fn strategy_will_place(
        &mut self,
        quantity: f64,
        limit: Option<f64>,
        stop: Option<f64>,
    ) -> Timestamp {
        let time = (self.now + 1) * SECOND;
        self.orders.borrow_mut().push(Order {
            time,
            quantity,
            limit,
            stop,
        });
        Timestamp(time)
    }

    /// The desk after the strategy bought a unit, with its stop and another buy that rest. Returns
    /// when those were placed.
    fn with_a_stop_and_a_buy(test: &str) -> (Self, Timestamp, Timestamp) {
        let mut desk = Self::new(test);
        desk.strategy_places(1.0, None, None);
        let stop = desk.strategy_places(-1.0, None, Some(95.0));
        let buy = desk.strategy_places(1.0, Some(90.0), None);
        assert_eq!(desk.open(), [(true, stop), (true, buy)]);
        (desk, stop, buy)
    }

    /// The strategy sends its history as a reset, as after its data was loaded again.
    fn strategy_starts_over(&mut self) {
        self.again.set(true);
        self.step();
    }

    /// Whose the orders are that rest, a strategy's or not, and when they were placed.
    pub(in crate::host) fn open(&self) -> Vec<(bool, Timestamp)> {
        self.open_at(self.broker)
    }

    /// As [`open`](Self::open), at `broker`.
    fn open_at(&self, broker: NodeId) -> Vec<(bool, Timestamp)> {
        let open = self.host.graph().output(broker.output(2)).unwrap();
        let column = |name| &open.column(name).unwrap().values;
        let (ColumnValues::Timestamp(times), ColumnValues::Bool(strategys)) =
            (column("time"), column("strategy"))
        else {
            panic!("{open:?}");
        };
        strategys
            .iter()
            .copied()
            .zip(times.iter().copied())
            .collect()
    }

    pub(in crate::host) fn off(&mut self) -> Result<SwitchedOff, StrategySwitchError> {
        self.host.switch_strategy_off(self.broker)
    }

    pub(in crate::host) fn on(&mut self) -> Result<(), StrategySwitchError> {
        self.host.switch_strategy_on(self.broker)
    }

    pub(in crate::host) fn is_on(&self) -> Result<bool, StrategySwitchError> {
        self.host.strategy_is_on(self.broker)
    }

    /// The orders that `broker` hasn't answered: when each was placed, and whether the broker has
    /// started over since.
    fn unanswered(&self) -> Vec<(Timestamp, bool)> {
        let link = &self.host.links[&self.broker].link;
        let orders = link.unanswered_orders().list().into_iter();
        orders
            .map(|order| (order.name.time, order.is_unknown))
            .collect()
    }

    /// The desk with a broker that says nothing new, after the strategy placed an order. Returns
    /// when it did.
    fn with_an_unanswered_order(test: &str) -> (Self, Timestamp) {
        let mut desk = Self::before_its_first_step(test, "mute", Vec::new());
        desk.step();
        desk.step();
        let order = desk.strategy_places(1.0, Some(90.0), None);
        assert_eq!(desk.unanswered(), [(order, false)]);
        (desk, order)
    }

    /// The switch of the instance that runs `broker` now.
    fn switch_of(&self, broker: NodeId) -> Option<StrategySwitch> {
        self.host.links[&broker].link.strategy_switch()
    }
}

#[test]
fn a_strategy_that_starts_over_while_it_is_off_keeps_its_stop_and_loses_its_buy() {
    let (mut desk, stop, _) = Desk::with_a_stop_and_a_buy("switch-off-reset");
    desk.off().unwrap();
    desk.strategy_starts_over();
    assert_eq!(desk.open(), [(true, stop)]);
    desk.strategy_places(1.0, Some(90.5), None);
    assert_eq!(desk.open(), [(true, stop)], "it is off after the reset too");
    desk.on().unwrap();
    let next = desk.strategy_places(1.0, Some(91.0), None);
    let left = [(true, stop), (true, next)];
    assert_eq!(desk.open(), left, "nothing of its history");
}

#[test]
fn a_broker_that_is_built_again_keeps_the_switch() {
    let mut desk = Desk::new("switch-rebuilt");
    let broker = desk.broker;
    desk.rebuild(broker, "slow");
    assert_eq!(desk.switch_of(broker), Some(StrategySwitch::NeverOff));
    desk.off().unwrap();
    desk.rebuild(broker, "paper");
    assert_eq!(desk.is_on(), Ok(false));
    desk.strategy_places(1.0, Some(90.0), None);
    assert_eq!(desk.open(), []);

    desk.on().unwrap();
    desk.rebuild(broker, "slow");
    let next = desk.strategy_places(1.0, Some(91.0), None);
    assert_eq!(desk.open(), [(true, next)], "without the old order");
    assert_eq!(desk.switch_of(broker), Some(StrategySwitch::OnAgain));
}

#[test]
fn a_broker_that_takes_no_orders_by_hand_keeps_the_switch_through_an_undo() {
    let mut desk = Desk::new("switch-plain-undo");
    let broker = desk.another("paper");
    desk.rebuild(broker, "plain");
    assert_eq!(desk.switch_of(broker), Some(StrategySwitch::NeverOff));
    desk.host.switch_strategy_off(broker).unwrap();
    desk.strategy_places(1.0, Some(90.0), None);
    assert_eq!(desk.open_at(broker), []);

    assert!(desk.host.undo().unwrap().is_step(), "to paper");
    desk.step();
    assert_eq!(desk.host.strategy_is_on(broker), Ok(false));
    desk.host.switch_strategy_on(broker).unwrap();
    assert!(desk.host.redo().unwrap().is_step(), "to plain");
    desk.step();
    assert_eq!(desk.switch_of(broker), Some(StrategySwitch::OnAgain));
    let next = desk.strategy_places(1.0, Some(91.0), None);
    assert_eq!(desk.open_at(broker), [(true, next)]);
}

#[test]
fn a_plain_broker_stays_off_when_its_plugin_or_its_strategy_is_built_again() {
    let mut desk = Desk::new("switch-plain-reload");
    let broker = desk.another("plain");
    let answers = desk.host.switch_all_strategies_off();
    assert!(answers.contains(&(broker, Ok(SwitchedOff::Now))));
    desk.reload_the_broker();
    assert_eq!(desk.host.strategy_is_on(broker), Ok(false));
    desk.build_the_strategy_again();
    assert_eq!(desk.host.strategy_is_on(broker), Ok(false));
    desk.strategy_places(1.0, Some(90.0), None);
    assert_eq!(desk.open_at(broker), []);

    desk.host.switch_strategy_on(broker).unwrap();
    desk.reload_the_broker();
    desk.build_the_strategy_again();
    let next = desk.strategy_places(1.0, Some(91.0), None);
    assert_eq!(desk.open_at(broker), [(true, next)]);
}

#[test]
fn a_recording_of_a_plain_broker_replays_across_the_switch() {
    let mut desk = Desk::before_its_first_step("switch-plain-recorded", "plain", Vec::new());
    let broker = desk.broker;
    let link = desk.host.links[&broker].link.clone();
    link.start_recording(RecordConfig::for_kind("test.broker"))
        .unwrap();
    desk.step();
    desk.step();
    let before = desk.strategy_places(1.0, Some(90.0), None);
    desk.host.switch_strategy_off(broker).unwrap();
    desk.strategy_places(1.0, Some(91.0), None);
    desk.host.switch_strategy_on(broker).unwrap();
    let after = desk.strategy_places(1.0, Some(92.0), None);
    let recording = link.stop_recording().unwrap();
    assert_eq!(desk.open_at(broker), [(true, before), (true, after)]);
    let report = replay(&recording, &wasm("achart-test-plugin-broker")).unwrap();
    assert_eq!(report.steps, 5);
}

#[test]
fn a_broker_whose_plugin_stops_keeps_the_switch() {
    let mut desk = Desk::new("switch-unloaded");
    desk.off().unwrap();
    desk.host.unload_plugin_keeping("test.broker").unwrap();
    assert_eq!(desk.is_on(), Ok(false));
    desk.strategy_places(1.0, Some(90.0), None);
    assert_eq!(desk.on(), Ok(()));
    assert_eq!(desk.is_on(), Ok(true));
    load_broker(&mut desk.host);
    desk.step();
    desk.step();
    let on_again = Some(StrategySwitch::OnAgain);
    assert_eq!(desk.switch_of(desk.broker), on_again);
    let next = desk.strategy_places(1.0, Some(91.0), None);
    assert_eq!(desk.open(), [(true, next)], "without the old order");
}

#[test]
fn a_broker_that_fails_while_its_strategy_is_off_keeps_the_switch() {
    let mut desk = Desk::new("switch-failed");
    desk.off().unwrap();
    desk.strategy_will_place(1.0, Some(90.0), None);
    desk.close.set(-1.0);
    assert!(desk.try_step().is_err());
    assert_eq!(desk.is_on(), Ok(false));
    desk.close.set(100.0);
    desk.strategy_places(1.0, Some(91.0), None);
    assert_eq!(desk.is_on(), Ok(false));
    assert_eq!(desk.open(), []);
    desk.strategy_places(1.0, Some(91.5), None);
    assert_eq!(desk.open(), [], "nor an order after it started over");
    desk.on().unwrap();
    let next = desk.strategy_places(1.0, Some(92.0), None);
    assert_eq!(desk.open(), [(true, next)]);
}

#[test]
fn each_broker_of_one_strategy_has_its_own_switch() {
    let mut desk = Desk::new("switch-two-brokers");
    let other = desk.another("paper");
    desk.off().unwrap();
    assert_eq!(desk.host.strategy_is_on(other), Ok(true));
    let order = desk.strategy_places(1.0, Some(90.0), None);
    assert_eq!(desk.open(), []);
    assert_eq!(desk.open_at(other), [(true, order)]);
}

#[test]
fn a_broker_that_isnt_running_can_be_switched_off_for_later() {
    let mut desk = Desk::new("switch-off-later");
    desk.host.unload_plugin_keeping("test.broker").unwrap();
    assert_eq!(desk.is_on(), Ok(true), "as it was");
    assert_eq!(desk.on(), Ok(()));
    assert_eq!(desk.off(), Ok(SwitchedOff::NotRunning));
    assert_eq!(desk.is_on(), Ok(false));
    load_broker(&mut desk.host);
    desk.step();
    assert_eq!(desk.is_on(), Ok(false));
}

#[test]
fn a_broker_that_hasnt_run_yet_can_be_switched_off_for_later() {
    let folder = empty_folder("switch-not-run");
    let mut before = host(&folder.join("before"));
    load_broker(&mut before);
    let broker = add_broker(&mut before, "paper");
    let workspace = folder.join("workspace");
    before.save_workspace(&workspace, &[]).unwrap();

    let mut host = host(&folder.join("after"));
    host.open_workspace(&workspace).unwrap();
    let not_running = StrategySwitchError::NotRunning;
    assert_eq!(host.strategy_is_on(broker), Err(not_running));
    assert_eq!(host.switch_strategy_on(broker), Err(not_running));
    let done = host.switch_strategy_off(broker);
    assert_eq!(done, Ok(SwitchedOff::NotRunning));
    assert_eq!(host.strategy_is_on(broker), Ok(false));
}

#[test]
fn an_undo_of_the_removal_brings_the_switch_back() {
    for left in [
        StrategySwitch::NeverOff,
        StrategySwitch::Off,
        StrategySwitch::OnAgain,
    ] {
        let mut desk = Desk::new("switch-removed");
        if left != StrategySwitch::NeverOff {
            desk.off().unwrap();
        }
        if left == StrategySwitch::OnAgain {
            desk.on().unwrap();
        }
        assert!(desk.host.graph_mut().remove(desk.broker));
        desk.step();
        let gone = StrategySwitchError::NoSuchBroker;
        assert_eq!(desk.is_on(), Err(gone));
        assert_eq!(desk.off(), Err(gone));
        assert_eq!(desk.on(), Err(gone));
        let _walked = desk.host.undo().unwrap();
        assert_eq!(desk.switch_of(desk.broker), Some(left));
    }
}

#[test]
fn an_order_has_no_answer_until_the_broker_lists_it() {
    let (mut desk, _) = Desk::with_an_unanswered_order("unanswered-listed");
    desk.close.set(1000.0);
    desk.step();
    assert_eq!(desk.unanswered(), []);
}

#[test]
fn a_broker_that_is_built_again_as_it_was_takes_over_what_has_no_answer() {
    let again: [fn(&mut Desk); 4] = [
        |desk| desk.rebuild(desk.broker, "mute"),
        Desk::reload_the_broker,
        Desk::build_the_strategy_again,
        |desk| {
            assert!(desk.host.graph_mut().remove(desk.broker));
            desk.step();
            let _walked = desk.host.undo().unwrap();
            desk.step();
        },
    ];
    for (case, build_again) in again.into_iter().enumerate() {
        let (mut desk, order) = Desk::with_an_unanswered_order("unanswered-again");
        build_again(&mut desk);
        assert_eq!(desk.unanswered(), [(order, true)], "case {case}");
    }
}

/// The load can't build the strategy and the bars, which are no plugins, but it builds the broker.
#[test]
fn a_broker_of_another_workspace_with_the_same_id_starts_without_orders() {
    let (mut desk, _) = Desk::with_an_unanswered_order("unanswered-workspace");
    let saved = desk.host.graph().save();
    desk.host.run_loaded(&saved).unwrap();
    assert_eq!(desk.unanswered(), []);
}

#[test]
fn a_broker_with_other_settings_starts_without_orders() {
    let (mut desk, _) = Desk::with_an_unanswered_order("unanswered-settings");
    desk.rebuild(desk.broker, "paper");
    assert_eq!(desk.unanswered(), []);
    desk.rebuild(desk.broker, "mute");
    assert_eq!(desk.unanswered(), [], "nor when it has the old ones again");
}

/// A load keeps the undo history only if it can build every node, so there are only brokers here.
#[test]
fn a_broker_that_comes_back_from_before_the_workspace_was_opened_is_off() {
    for off in [false, true] {
        let mut host = host(&empty_folder("switch-from-history"));
        load_broker(&mut host);
        let kept = add_broker(&mut host, "paper");
        let removed = add_broker(&mut host, "paper");
        if off {
            host.switch_strategy_off(removed).unwrap();
        }
        assert!(host.graph_mut().remove(removed));
        let saved = host.graph().save();
        let report = host.run_loaded(&saved).unwrap();
        assert_eq!(report.history_dropped, None);
        assert_eq!(host.strategy_is_on(kept), Ok(true));

        let new = add_broker(&mut host, "paper");
        assert_eq!(host.strategy_is_on(new), Ok(true), "a new one");
        let _added = host.undo().unwrap();
        let _removed = host.undo().unwrap();
        assert_eq!(host.strategy_is_on(removed), Ok(false), "off before: {off}");
        host.switch_strategy_on(removed).unwrap();
        assert_eq!(host.strategy_is_on(removed), Ok(true));
    }
}

#[test]
fn switching_all_off_answers_for_each_broker_and_reaches_a_removed_one() {
    for kind in ["paper", "plain"] {
        switch_all_off_after_removing(kind);
    }
}

fn switch_all_off_after_removing(kind: &str) {
    let mut desk = Desk::new("switch-all");
    let (removed, on, live, plain) = (
        desk.another(kind),
        desk.broker,
        add_broker(&mut desk.host, "armed"),
        desk.another("plain"),
    );
    let native_broker = native_broker(&mut desk.host);
    let _no_broker = add_broker(&mut desk.host, "forger");
    assert!(desk.host.links[&live].link.arm());
    assert!(desk.host.graph_mut().remove(removed));
    desk.step();
    let answers = |done| {
        let no_switch = Err(StrategySwitchError::NoSwitch);
        [
            (on, Ok(done)),
            (live, Ok(done)),
            (plain, Ok(done)),
            (native_broker, no_switch),
        ]
    };
    let host = &mut desk.host;
    assert_eq!(
        host.switch_all_strategies_off(),
        answers(SwitchedOff::Now),
        "none for a node that takes no strategy's orders"
    );
    assert_eq!(
        host.switch_all_strategies_off(),
        answers(SwitchedOff::Already)
    );
    let _walked = host.undo().unwrap();
    for broker in [removed, on, live, plain] {
        assert_eq!(host.strategy_is_on(broker), Ok(false), "{broker:?}");
    }
}

/// A load keeps the undo history only if it can build every node, so there are only plugins here.
#[test]
fn switching_all_off_holds_for_a_node_that_becomes_a_paper_broker_later() {
    let cases = [(false, false), (false, true), (true, false), (true, true)];
    for before in ["forger", "armed"] {
        for (opened, all_off) in cases {
            becomes_a_paper_broker(before, opened, all_off);
        }
    }
}

/// Makes paper brokers of nodes that were a `before`, by an undo and by a new setting, after the
/// workspace was `opened` again or not and the strategies were `all_off` or not.
fn becomes_a_paper_broker(before: &str, opened: bool, all_off: bool) {
    let about = format!("{before}, opened: {opened}, all off: {all_off}");
    let mut host = host(&empty_folder("switch-all-later"));
    load_broker(&mut host);
    let still_paper = add_broker(&mut host, "paper");
    host.replace(still_paper, description("slow")).unwrap();
    let by_undo = add_broker(&mut host, "paper");
    host.replace(by_undo, description(before)).unwrap();
    let by_setting = add_broker(&mut host, before);
    if opened {
        let saved = host.graph().save();
        let report = host.run_loaded(&saved).unwrap();
        assert_eq!(report.history_dropped, None);
    }
    if all_off {
        let _answers = host.switch_all_strategies_off();
    }
    let new = add_broker(&mut host, before);
    host.replace(new, description("paper")).unwrap();
    assert_eq!(host.strategy_is_on(new), Ok(true), "a new one: {about}");
    host.replace(by_setting, description("paper")).unwrap();
    assert_eq!(host.strategy_is_on(by_setting), Ok(!all_off), "{about}");
    // The last three edits, the add of `by_setting`, and the change of `by_undo`.
    for _edit in 0..5 {
        assert!(host.undo().unwrap().is_step());
    }
    let on = !all_off && !opened;
    assert_eq!(host.strategy_is_on(by_undo), Ok(on), "{about}");
    // The add of `by_undo` and the change of `still_paper`.
    for _edit in 0..2 {
        assert!(host.undo().unwrap().is_step());
    }
    assert_eq!(host.strategy_is_on(still_paper), Ok(!all_off), "{about}");
}

/// The host can't tell how the user left the switch before the workspace was opened, so a new
/// setting that gives the broker its `orders` input back starts it off, as an undo does.
#[test]
fn a_new_setting_starts_a_broker_that_the_opened_history_names_off() {
    for before in ["forger", "armed"] {
        for opened in [false, true] {
            let mut host = host(&empty_folder("switch-new-setting"));
            load_broker(&mut host);
            let broker = add_broker(&mut host, "paper");
            host.replace(broker, description(before)).unwrap();
            if opened {
                let saved = host.graph().save();
                let report = host.run_loaded(&saved).unwrap();
                assert_eq!(report.history_dropped, None);
            }
            host.replace(broker, description("paper")).unwrap();
            let on = host.strategy_is_on(broker);
            assert_eq!(on, Ok(!opened), "{before}, opened: {opened}");
        }
    }
}

#[test]
fn switching_all_off_reaches_a_broker_that_isnt_running() {
    let mut desk = Desk::new("switch-all-unloaded");
    desk.host.unload_plugin_keeping("test.broker").unwrap();
    let not_running = (desk.broker, Ok(SwitchedOff::NotRunning));
    let answers = desk.host.switch_all_strategies_off();
    assert!(answers.contains(&not_running), "{answers:?}");
    load_broker(&mut desk.host);
    desk.step();
    assert_eq!(desk.is_on(), Ok(false));
}

#[test]
fn another_workspace_starts_with_every_strategy_on() {
    let mut desk = Desk::new("switch-other-workspace");
    desk.off().unwrap();
    let saved = desk.host.graph().save();
    let _report = desk.host.run_loaded(&saved).unwrap();
    assert_eq!(desk.is_on(), Ok(true), "the same id in a new graph");
}

#[test]
fn a_broker_switched_off_before_its_first_step_gets_none_of_the_history() {
    let history = vec![Order {
        time: 0,
        quantity: 1.0,
        limit: Some(90.0),
        stop: None,
    }];
    for (kind, off) in [
        ("paper", false),
        ("paper", true),
        ("plain", false),
        ("plain", true),
    ] {
        let mut desk = Desk::before_its_first_step("switch-first-step", kind, history.clone());
        if off {
            assert_eq!(desk.off(), Ok(SwitchedOff::Now));
        }
        let link = desk.host.links[&desk.broker].link.clone();
        link.start_recording(RecordConfig::for_kind("test.broker"))
            .unwrap();
        desk.step();
        desk.step();
        let recording = link.stop_recording().unwrap();
        let rows: usize = (recording.steps.iter())
            .flat_map(|step| &step.inputs[1])
            .map(|change| match change {
                Change::Reset(rows) | Change::Append(rows) => rows.row_count(),
                Change::UpdateLast(_) | Change::Revise { .. } => panic!("{change:?}"),
            })
            .sum();
        assert_eq!(rows, usize::from(!off), "{kind}, off: {off}");
    }
}

#[test]
fn switching_on_what_was_never_off_keeps_the_strategys_history() {
    let mut desk = Desk::new("switch-never-off");
    assert_eq!(desk.on(), Ok(()));
    let link = &desk.host.links[&desk.broker].link;
    assert_eq!(link.strategy_switch(), Some(StrategySwitch::NeverOff));
}

#[test]
fn a_live_broker_is_disarmed_and_only_the_user_arms_it() {
    let mut desk = Desk::new("switch-live");
    let live = add_broker(&mut desk.host, "armed");
    assert_eq!(desk.host.strategy_is_on(live), Ok(false), "not armed");
    let already = Ok(SwitchedOff::Already);
    assert_eq!(desk.host.switch_strategy_off(live), already);
    let error = Err(StrategySwitchError::Live);
    assert_eq!(desk.host.switch_strategy_on(live), error);

    let link = desk.host.links[&live].link.clone();
    assert!(link.arm());
    assert_eq!(desk.host.strategy_is_on(live), Ok(true));
    assert_eq!(desk.host.switch_strategy_on(live), error);
    let now = Ok(SwitchedOff::Now);
    assert_eq!(desk.host.switch_strategy_off(live), now);
    assert_eq!(desk.host.strategy_is_on(live), Ok(false), "disarmed");
}

#[test]
fn a_broker_that_was_switched_off_is_so_on_paper_and_for_real() {
    let mut desk = Desk::new("switch-live-paper");
    let broker = add_broker(&mut desk.host, "armed");
    desk.host.switch_strategy_off(broker).unwrap();
    desk.rebuild(broker, "paper");
    assert_eq!(desk.host.strategy_is_on(broker), Ok(false));

    desk.host.switch_strategy_on(broker).unwrap();
    desk.rebuild(broker, "armed");
    assert_eq!(desk.host.strategy_is_on(broker), Ok(false), "not armed");
    desk.rebuild(broker, "paper");
    let on_again = Some(StrategySwitch::OnAgain);
    assert_eq!(desk.switch_of(broker), on_again, "without the old orders");
}

#[test]
fn a_node_without_a_strategy_to_switch_off_says_so() {
    let mut desk = Desk::new("switch-none");
    let forger = add_broker(&mut desk.host, "forger");
    let error = StrategySwitchError::NoSwitch;
    let native_broker = native_broker(&mut desk.host);
    for node in [desk.bars, forger, native_broker] {
        assert_eq!(desk.host.switch_strategy_off(node), Err(error));
        assert_eq!(desk.host.switch_strategy_on(node), Err(error));
        assert_eq!(desk.host.strategy_is_on(node), Err(error));
    }
}

#[test]
fn each_error_says_what_is_wrong() {
    let errors = [
        (StrategySwitchError::NoSuchBroker, "no such broker"),
        (StrategySwitchError::NoSwitch, "no strategy to switch off"),
        (StrategySwitchError::Live, "has to be armed"),
        (StrategySwitchError::NotRunning, "isn't running"),
    ];
    for (error, said) in errors {
        assert!(error.to_string().contains(said), "{error}");
    }
}

/// Only the app may switch a strategy. Nothing in this crate calls the host for it: not a command,
/// the palette, a plan, the developer channel or what a plugin asks.
#[test]
fn nothing_in_the_crate_switches_a_strategy() {
    let calls = [
        "switch_strategy_on(",
        "switch_strategy_off(",
        "switch_all_strategies_off(",
    ];
    let found = sources();
    let callers: Vec<&str> = found
        .iter()
        .filter(|(_, text)| calls.iter().any(|call| text.contains(call)))
        .map(|(path, _)| path.as_str())
        .collect();
    assert!(!callers.is_empty(), "the definition itself");
    for path in callers {
        let may = [
            "/src/host/strategy_switch",
            "/src/windows/panels/order_tests.rs",
        ];
        assert!(may.iter().any(|part| path.contains(part)), "{path}");
    }
}
