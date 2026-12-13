//! History reaching a live broker through a strategy ↔ broker loop (ADR 0042, ADR 0044, ADR
//! 0047).
//!
//! A strategy reads bars and, over a feedback edge, its broker's fills. The broker stands in for
//! a live one: its gate passes only an append's rows, each dated at or after the last it saw, as
//! the host's order gate does. Each test brings history into the loop in one way and checks which
//! orders the gate passed, and that orders made from live data after it still pass.

use super::replay_tests::describe;
use super::tests::{bar, bars_at, bars_output, needs_close, time_column};
use super::{Context, Graph, Input, Node, NodeError, NodeId};
use crate::change::Change;
use crate::column::Timestamp;
use crate::description::NodeDescription;
use crate::schema::Schema;
use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

/// A bar at each step's time.
#[derive(Debug)]
struct Clock;

impl Node for Clock {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let bar = bar(context.now().0, 1.0);
        let change = if context.starting_over() {
            Change::Reset(bar)
        } else {
            Change::Append(bar)
        };
        Ok(vec![vec![change]])
    }
}

/// A source that loads its history over a host call, as a plugin does (ADR 0014): it answers
/// starting over with an empty reset, and appends each page of older bars in the step it
/// arrives, at the time `pages` gives. In every other step it appends a bar at the step's time.
#[derive(Debug)]
struct Fetching {
    pages: Vec<(i64, Vec<i64>)>,
}

impl Node for Fetching {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        if context.starting_over() {
            return Ok(vec![vec![Change::Reset(bars_at(&[], &[]))]]);
        }
        let now = context.now().0;
        let page = self.pages.iter().find(|(at, _)| *at == now);
        let times: Vec<Timestamp> = match page {
            Some((_, times)) => times.iter().copied().map(Timestamp).collect(),
            None => vec![Timestamp(now)],
        };
        let closes = vec![1.0; times.len()];
        Ok(vec![vec![Change::Append(bars_at(&times, &closes))]])
    }
}

/// The pages a [`Fetching`] source gets. A source started at 10 gets pages in steps 11 and 12,
/// ending at bar 10; one started at 20 gets pages in steps 21 and 22, ending at bar 20.
fn fetched_pages() -> Vec<(i64, Vec<i64>)> {
    vec![
        (11, vec![1, 2, 3]),
        (12, vec![4, 5, 10]),
        (21, vec![14, 15, 16]),
        (22, vec![17, 20]),
    ]
}

/// How far apart the bars of a [`Reconnecting`] source are.
const BAR: i64 = 10;

/// How long before the step a [`Reconnecting`] source's feed delivers a bar.
const FEED_DELAY: i64 = 2;

/// The most bars a [`Reconnecting`] source appends in one step.
const MOST_BARS_A_STEP: i64 = 100;

/// A live feed that drops its connection and, when it is back, appends every bar it missed
/// without starting over (#220). Each step it appends every bar after its last dated up to
/// [`FEED_DELAY`] before the step: one bar when steps are [`BAR`] apart, several after a longer
/// gap. It is journaled, as a source reading the outside world
/// is, so a replay feeds back what it sent.
#[derive(Debug)]
struct Reconnecting {
    window: u64,
    last: i64,
}

impl Node for Reconnecting {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let newest = context.now().0 - FEED_DELAY;
        if context.starting_over() {
            self.last = newest;
            return Ok(vec![vec![Change::Reset(bar(newest, 1.0))]]);
        }
        // No test misses anywhere near this many bars; the cap keeps the loop finite.
        let times: Vec<Timestamp> = (1..=MOST_BARS_A_STEP)
            .map(|bars| self.last + bars * BAR)
            .take_while(|&time| time <= newest)
            .map(Timestamp)
            .collect();
        self.last = times.last().map_or(self.last, |time| time.0);
        let closes = vec![1.0; times.len()];
        Ok(vec![vec![Change::Append(bars_at(&times, &closes))]])
    }

    fn journaled(&self) -> bool {
        true
    }

    fn live_window(&self) -> u64 {
        self.window
    }
}

/// The steps of a [`Reconnecting`] source's session: live at 10, 20 and 30, disconnected from
/// 40 to 70, and back from 80, when it appends the bars at 38 to 78 it missed.
fn reconnecting_steps() -> impl Iterator<Item = i64> {
    [10, 20, 30, 80, 90, 100].into_iter()
}

/// Orders at each new bar, one more unit than there are fills. Starting over, it sends an order
/// for every bar it has, as a strategy run over history does.
#[derive(Debug)]
struct OnBars;

impl Node for OnBars {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close(), Schema::default()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [bars, fills] = inputs else {
            panic!("OnBars has two inputs, got {}", inputs.len());
        };
        let quantity = f64::from(u32::try_from(fills.dataset.row_count()).unwrap()) + 1.0;
        if context.starting_over() {
            let times = time_column(bars.dataset);
            let quantities = vec![quantity; times.len()];
            return Ok(vec![vec![Change::Reset(bars_at(times, &quantities))]]);
        }
        let orders = bars
            .changes
            .iter()
            .filter_map(|change| match change {
                Change::Append(rows) => Some(rows),
                Change::Reset(_) | Change::UpdateLast(_) | Change::Revise { .. } => None,
            })
            .flat_map(|rows| time_column(rows).to_vec())
            .map(|time| Change::Append(bar(time.0, quantity)))
            .collect();
        Ok(vec![orders])
    }
}

/// An [`OnBars`] that, starting over, sends its order for the last bar as an append after the
/// reset of the others. The graph passes that append on as a revise, since the node is starting
/// over (ADR 0037), so a gate that has seen orders up to that bar mustn't pass it.
#[derive(Debug)]
struct AppendsLastOnStart;

impl Node for AppendsLastOnStart {
    fn inputs(&self) -> Vec<Schema> {
        OnBars.inputs()
    }

    fn outputs(&self) -> Vec<Schema> {
        OnBars.outputs()
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let orders = OnBars.update(context, inputs)?;
        if !context.starting_over() {
            return Ok(orders);
        }
        let [bars, fills] = inputs else {
            panic!("AppendsLastOnStart has two inputs, got {}", inputs.len());
        };
        let quantity = f64::from(u32::try_from(fills.dataset.row_count()).unwrap()) + 1.0;
        let times = time_column(bars.dataset);
        let Some((last, older)) = times.split_last() else {
            return Ok(orders);
        };
        let quantities = vec![quantity; older.len()];
        Ok(vec![vec![
            Change::Reset(bars_at(older, &quantities)),
            Change::Append(bar(last.0, quantity)),
        ]])
    }
}

/// Orders at the time of its second-to-last fill whenever that's later than its last order: a
/// strategy that dates its orders by its fills, and so can date one in the fills' history.
#[derive(Debug, Default)]
struct EchoFills {
    last_order: Option<i64>,
}

impl Node for EchoFills {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close(), Schema::default()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [_, fills] = inputs else {
            panic!("EchoFills has two inputs, got {}", inputs.len());
        };
        if context.starting_over() {
            self.last_order = None;
            return Ok(vec![vec![Change::Reset(bars_at(&[], &[]))]]);
        }
        let times = time_column(fills.dataset);
        let echoed = times.len().checked_sub(2).and_then(|row| times.get(row));
        match echoed {
            Some(&time) if self.last_order.is_none_or(|last| time.0 > last) => {
                self.last_order = Some(time.0);
                Ok(vec![vec![Change::Append(bar(time.0, 1.0))]])
            }
            Some(_) | None => Ok(vec![Vec::new()]),
        }
    }
}

/// How the test broker answers.
#[derive(Clone, Debug, Default)]
struct Answers {
    /// The fills it starts with, as a broker that connects to an account with a history does.
    reset_fills: Vec<i64>,
    /// Whether it adds a fill at the step's time each step its orders input changes.
    fills: bool,
    /// The step at which it rewrites its first fill, as a broker that corrects a report does.
    rewrite_at: Option<i64>,
    /// The step at which it rewrites its last fill, keeping its date.
    rewrite_last_at: Option<i64>,
}

/// A live broker. Its gate passes to `passed` the times of an append's rows dated at or after the
/// last it saw, and nothing else; a new broker's gate has seen nothing. It answers as `answers`
/// says, and loads one fill at the time asked for when [`Graph::load_older`] asks.
#[derive(Debug)]
struct Broker {
    answers: Answers,
    passed: Rc<RefCell<Vec<i64>>>,
    last_seen: Option<i64>,
    fill_times: Vec<i64>,
}

impl Broker {
    fn gate(&mut self, orders: &[Change]) {
        for change in orders {
            let rows = match change {
                Change::Append(rows) => rows,
                Change::Reset(_) | Change::UpdateLast(_) | Change::Revise { .. } => continue,
            };
            for time in time_column(rows) {
                if self.last_seen.is_none_or(|last| time.0 >= last) {
                    self.last_seen = Some(time.0);
                    self.passed.borrow_mut().push(time.0);
                }
            }
        }
    }

    fn answer(&mut self, context: &Context<'_>, orders: &Input<'_>) -> Vec<Change> {
        let now = context.now().0;
        let first = self.fill_times.first().copied();
        if let Some(from) = context.load_older()
            && first.is_none_or(|first| from.0 < first)
        {
            self.fill_times.insert(0, from.0);
            return vec![Change::Revise {
                rows: 0..0,
                with: bar(from.0, 1.0),
            }];
        }
        if self.answers.rewrite_at == Some(now)
            && let Some(first) = first
        {
            return vec![Change::Revise {
                rows: 0..1,
                with: bar(first, 2.0),
            }];
        }
        if self.answers.rewrite_last_at == Some(now)
            && let Some(&last) = self.fill_times.last()
        {
            let row = self.fill_times.len() - 1;
            return vec![Change::Revise {
                rows: row..row + 1,
                with: bar(last, 2.0),
            }];
        }
        let later = self.fill_times.last().is_none_or(|&last| now > last);
        if self.answers.fills && !orders.changes.is_empty() && later {
            self.fill_times.push(now);
            return vec![Change::Append(bar(now, 1.0))];
        }
        Vec::new()
    }
}

impl Node for Broker {
    fn inputs(&self) -> Vec<Schema> {
        vec![needs_close()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_output()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [orders] = inputs else {
            panic!("Broker has one input, got {}", inputs.len());
        };
        self.gate(orders.changes);
        if context.starting_over() {
            self.fill_times.clone_from(&self.answers.reset_fills);
            let quantities = vec![1.0; self.fill_times.len()];
            let times: Vec<Timestamp> = self.fill_times.iter().copied().map(Timestamp).collect();
            return Ok(vec![vec![Change::Reset(bars_at(&times, &quantities))]]);
        }
        Ok(vec![self.answer(context, orders)])
    }
}

/// Builds `clock`, `fetching`, `reconnecting`, `reconnecting-at-now`, `on-bars`, `appends-last`,
/// `echo` and `broker` nodes, and `reconnecting-trusted`. `reconnecting` has a live window of 5,
/// `reconnecting-at-now` the default of 0, and `reconnecting-trusted` the widest there is. Every broker answers as `answers` says and records into `passed`.
fn factory(
    answers: Answers,
    passed: Rc<RefCell<Vec<i64>>>,
) -> impl FnMut(&NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    move |description| match description.kind.as_str() {
        "clock" => Ok(Box::new(Clock)),
        "fetching" => Ok(Box::new(Fetching {
            pages: fetched_pages(),
        })),
        "reconnecting" => Ok(Box::new(Reconnecting { window: 5, last: 0 })),
        "reconnecting-at-now" => Ok(Box::new(Reconnecting { window: 0, last: 0 })),
        "reconnecting-trusted" => Ok(Box::new(Reconnecting {
            window: u64::MAX,
            last: 0,
        })),
        "on-bars" => Ok(Box::new(OnBars)),
        "appends-last" => Ok(Box::new(AppendsLastOnStart)),
        "echo" => Ok(Box::<EchoFills>::default()),
        "broker" => Ok(Box::new(Broker {
            answers: answers.clone(),
            passed: Rc::clone(&passed),
            last_seen: None,
            fill_times: Vec::new(),
        })),
        other => Err(NodeError {
            message: format!("there is no {other} node"),
        }),
    }
}

/// `source → strategy → broker`, with the broker's fills fed back into the strategy's input 1.
/// The source is a [`Clock`] unless [`fed_by`](Self::fed_by) gives another.
struct Loop {
    graph: Graph,
    source: NodeId,
    strategy: NodeId,
    broker: NodeId,
    answers: Answers,
    passed: Rc<RefCell<Vec<i64>>>,
}

impl Loop {
    /// A loop with a strategy of kind `strategy` and a broker that answers as `answers` says.
    fn new(strategy: &str, answers: Answers) -> Self {
        Self::fed_by("clock", strategy, answers)
    }

    /// A loop as [`new`](Self::new) makes, with a source of kind `source`.
    fn fed_by(source: &str, strategy: &str, answers: Answers) -> Self {
        let passed = Rc::default();
        let mut nodes = factory(answers.clone(), Rc::clone(&passed));
        let mut graph = Graph::with_seed(5);
        let [source, strategy, broker] = [source, strategy, "broker"]
            .map(|kind| graph.add_described(describe(kind), &mut nodes).unwrap());
        graph.connect(source.output(0), strategy.input(0)).unwrap();
        graph.connect(strategy.output(0), broker.input(0)).unwrap();
        graph
            .connect_feedback(broker.output(0), strategy.input(1))
            .unwrap();
        Self {
            graph,
            source,
            strategy,
            broker,
            answers,
            passed,
        }
    }

    fn nodes(&self) -> impl FnMut(&NodeDescription) -> Result<Box<dyn Node>, NodeError> + use<> {
        factory(self.answers.clone(), Rc::clone(&self.passed))
    }

    /// Steps at each of `times`, waking the source before each.
    fn step(&mut self, times: impl IntoIterator<Item = i64>) {
        for now in times {
            self.graph.wake(self.source);
            self.graph.step(Timestamp(now)).unwrap();
        }
    }

    fn passed(&self) -> Vec<i64> {
        self.passed.borrow().clone()
    }
}

/// A broker that fills each order it gets, starting with none.
fn filling() -> Answers {
    Answers {
        fills: true,
        ..Answers::default()
    }
}

#[test]
fn a_live_loop_passes_every_new_order_after_the_first_fills_arrive() {
    let mut live = Loop::new("on-bars", filling());
    live.step(1..=6);
    // Step 1 starts every node over. In step 2 the strategy gets the broker's first reset of
    // its fills, so its order at 2 carries history, and the broker's fill for it goes on as a
    // revise of no rows at the end. Fed back, that fill carries only the history the broker's
    // inputs did, which doesn't count over a feedback edge, so from step 3 on every order
    // passes. If it counted, it would go round the loop and none would.
    assert_eq!(live.passed(), [3, 4, 5, 6]);
}

#[test]
fn a_fill_rewritten_for_an_old_order_holds_back_the_next_order() {
    let mut rewritten = Loop::new(
        "on-bars",
        Answers {
            rewrite_at: Some(4),
            ..filling()
        },
    );
    rewritten.step(1..=6);
    // The broker rewrites its fill at 2 in step 4, which the strategy sees in step 5.
    assert_eq!(rewritten.passed(), [3, 4, 6]);
}

#[test]
fn a_live_fill_rewritten_holds_back_the_next_order() {
    let mut rewritten = Loop::new(
        "on-bars",
        Answers {
            rewrite_last_at: Some(4),
            ..filling()
        },
    );
    rewritten.step(1..=6);
    // The fill at 3 arrived live, so rewriting it keeps the live rows and carries no history
    // of the broker's own (ADR 0044). Over a feedback edge it still counts, since it does more
    // than add rows at the end (ADR 0042).
    assert_eq!(rewritten.passed(), [3, 4, 6]);
}

#[test]
fn older_fills_loaded_into_the_loop_hold_back_the_next_order() {
    let mut loaded = Loop::new("on-bars", filling());
    loaded.step(1..=3);
    assert!(loaded.graph.load_older(loaded.broker, Timestamp(-10)));
    loaded.step(4..=6);
    // The broker loads a fill at -10 in front of its others in step 4, after the strategy sent
    // its order at 4. The strategy sees it in step 5.
    assert_eq!(loaded.passed(), [3, 4, 6]);
}

#[test]
fn older_fills_loaded_into_an_empty_fills_output_hold_back_the_next_order() {
    // A broker with no fills yet that loads an older one sends a revise at row 0 of an empty
    // output, which only adds rows at the end. It still carries history of its own, since it
    // keeps no live rows (ADR 0044), so it counts over the feedback edge.
    let mut loaded = Loop::new("on-bars", Answers::default());
    loaded.step(1..=3);
    assert!(loaded.graph.load_older(loaded.broker, Timestamp(-10)));
    loaded.step(4..=6);
    assert_eq!(loaded.passed(), [3, 4, 6]);
}

#[test]
fn a_broker_restart_holds_back_the_orders_until_its_new_fills_are_live() {
    let mut restarted = Loop::new("on-bars", filling());
    restarted.step(1..=3);
    let mut nodes = restarted.nodes();
    restarted
        .graph
        .restart(restarted.broker, &mut nodes)
        .unwrap();
    restarted.step(4..=7);
    // The restart builds the strategy again with its broker, so step 4 starts both over and
    // step 5 brings the new broker's reset of the fills, as steps 1 and 2 did.
    assert_eq!(restarted.passed(), [3, 6, 7]);
}

#[test]
fn a_strategy_that_dates_an_order_in_its_fills_history_never_passes_it() {
    let mut echo = Loop::new(
        "echo",
        Answers {
            reset_fills: vec![-5, -4],
            ..filling()
        },
    );
    // The bars start long before the fills, so only the fills' history can hold the orders
    // back.
    echo.step([-100]);
    echo.step(1..=6);
    let orders = echo.graph.output(echo.strategy.output(0)).unwrap();
    assert_eq!(
        time_column(orders),
        [-5, -4, 1, 2, 3, 4].map(Timestamp),
        "the strategy sent an order for each fill but the last"
    );
    // Its order at -5 comes with the fills' reset. The others are dated at fills that came after
    // history on the broker's inputs, so none of them is live.
    assert_eq!(echo.passed(), Vec::<i64>::new());
}

#[test]
fn a_loaded_workspace_holds_back_the_first_orders_as_a_new_loop_does() {
    let mut saved = Loop::new("on-bars", filling());
    saved.step(1..=4);
    let mut nodes = saved.nodes();
    let loaded = Graph::load(&saved.graph.save(), &mut nodes).unwrap();
    assert!(loaded.unconnected.is_empty(), "{:?}", loaded.unconnected);
    saved.graph = loaded.graph;
    saved.step(5..=8);
    assert_eq!(saved.passed(), [3, 4, 7, 8]);
}

#[test]
fn undoing_a_feedback_disconnect_holds_back_the_orders_it_resets() {
    let mut rewired = Loop::new("on-bars", filling());
    rewired.step(1..=3);
    let fills = rewired.graph.disconnect(rewired.strategy.input(1));
    assert_eq!(fills, Some(rewired.broker.output(0)));
    rewired.step([4]);
    let mut nodes = rewired.nodes();
    assert!(rewired.graph.undo(&mut nodes).unwrap().is_step());
    rewired.step(5..=7);
    // The strategy waits in step 4, and starts over in step 5 once its input is back.
    assert_eq!(rewired.passed(), [3, 6, 7]);
}

#[test]
fn a_replay_of_a_loop_passes_the_same_orders() {
    let mut recorded = Loop::new(
        "on-bars",
        Answers {
            rewrite_at: Some(6),
            ..filling()
        },
    );
    recorded.step(1..=3);
    assert!(recorded.graph.load_older(recorded.broker, Timestamp(-10)));
    recorded.step(4..=8);
    let passed = Rc::default();
    let mut nodes = factory(recorded.answers.clone(), Rc::clone(&passed));
    let mut replayed = Graph::with_seed(recorded.graph.journal().seed);
    for step in &recorded.graph.journal().steps {
        replayed.replay(step, &mut nodes).unwrap();
    }
    assert_eq!(recorded.passed(), [3, 4, 6, 8]);
    assert_eq!(*passed.borrow(), recorded.passed());
}

#[test]
fn bars_a_source_fetches_after_starting_over_never_pass_as_orders() {
    // By step 12 the strategy is past the history its fills' reset brings, so only the source's
    // start time holds back the page appended then (ADR 0047): the graph sends it on as a
    // revise, and the strategy orders only on appended bars.
    let mut fetched = Loop::fed_by("fetching", "on-bars", filling());
    fetched.step(10..=15);
    let bars = fetched.graph.output(fetched.source.output(0)).unwrap();
    assert_eq!(
        time_column(bars),
        [1, 2, 3, 4, 5, 10, 13, 14, 15].map(Timestamp),
        "the source sent every bar"
    );
    assert_eq!(fetched.passed(), [13, 14, 15]);
}

#[test]
fn a_source_restart_holds_back_the_bars_it_fetches_again() {
    let mut fetched = Loop::fed_by("fetching", "on-bars", filling());
    fetched.step(10..=13);
    let mut nodes = fetched.nodes();
    fetched.graph.restart(fetched.source, &mut nodes).unwrap();
    // The restart rebuilds the strategy and the broker too. Page two arrives in step 22, after
    // the step the fills' reset holds back, and is dated after the first start (10), so only
    // the second start (20) holds it back.
    fetched.step(20..=24);
    assert_eq!(fetched.passed(), [13, 23, 24]);
}

#[test]
fn a_replay_holds_back_the_same_fetched_bars() {
    let mut recorded = Loop::fed_by("fetching", "on-bars", filling());
    recorded.step(10..=15);
    let passed = Rc::default();
    let mut nodes = factory(recorded.answers.clone(), Rc::clone(&passed));
    let mut replayed = Graph::with_seed(recorded.graph.journal().seed);
    for step in &recorded.graph.journal().steps {
        replayed.replay(step, &mut nodes).unwrap();
    }
    assert_eq!(*passed.borrow(), [13, 14, 15]);
}

#[test]
fn undoing_a_feedback_disconnect_after_a_reload_keeps_history_from_the_armed_gate() {
    let mut reloaded = Loop::new("appends-last", filling());
    reloaded.step(1..=3);
    let mut nodes = reloaded.nodes();
    reloaded.graph.disconnect(reloaded.strategy.input(1));
    assert!(reloaded.graph.undo(&mut nodes).unwrap().is_step());
    // The redo now holds the disconnect, and the save keeps it.
    let loaded = Graph::load(&reloaded.graph.save(), &mut nodes).unwrap();
    assert!(loaded.history_dropped.is_none(), "the history fits");
    reloaded.graph = loaded.graph;
    reloaded.step(4..=7);
    // The loaded loop starts over as a new one does, and its gate has seen the order at 7.
    assert_eq!(reloaded.passed(), [3, 6, 7]);
    assert!(reloaded.graph.redo(&mut nodes).unwrap().is_step());
    reloaded.step([8]);
    assert!(reloaded.graph.undo(&mut nodes).unwrap().is_step());
    reloaded.step(9..=11);
    // The undo starts the strategy over in step 9. It resends its orders for bars 1 to 8 as a
    // reset and the order at 9 as an append, which the graph passes on as a revise, so the gate
    // that saw the order at 7 doesn't pass it. The broker isn't rewired, so it stays live and
    // the order at 10 passes.
    assert_eq!(reloaded.passed(), [3, 6, 7, 10, 11]);

    let passed = Rc::default();
    let mut replay_nodes = factory(reloaded.answers.clone(), Rc::clone(&passed));
    let mut replayed = Graph::with_seed(reloaded.graph.journal().seed);
    for step in &reloaded.graph.journal().steps {
        replayed.replay(step, &mut replay_nodes).unwrap();
    }
    assert_eq!(
        *passed.borrow(),
        [6, 7, 10, 11],
        "the replay passes the orders the loaded graph passed"
    );
    assert_eq!(replayed.can_undo(), reloaded.graph.can_undo());
    assert_eq!(replayed.can_redo(), reloaded.graph.can_redo());
}

#[test]
fn bars_a_source_appends_after_a_reconnect_never_pass_as_orders() {
    let mut reconnected = Loop::fed_by("reconnecting", "on-bars", filling());
    reconnected.step(reconnecting_steps());
    let bars = reconnected
        .graph
        .output(reconnected.source.output(0))
        .unwrap();
    assert_eq!(
        time_column(bars),
        [8, 18, 28, 38, 48, 58, 68, 78, 88, 98].map(Timestamp),
        "the source sent every bar"
    );
    // The bars at 38 to 78 come in step 80, and the first is dated more than the source's
    // window of 5 before it, so the append carries history (ADR 0050). They are dated after the
    // source started, at 10, so ADR 0047 alone passed every one of them. Bars dated 2 before
    // their step are inside the window and pass.
    assert_eq!(reconnected.passed(), [28, 88, 98]);
}

#[test]
fn a_source_with_the_default_window_has_only_rows_dated_at_the_step_pass() {
    // Every bar of this source is dated 2 before its step, and the default window is 0.
    let mut late = Loop::fed_by("reconnecting-at-now", "on-bars", filling());
    late.step(reconnecting_steps());
    assert_eq!(late.passed(), Vec::<i64>::new());
    // A bar dated at its step passes with the default window.
    let mut on_time = Loop::new("on-bars", filling());
    on_time.step([10, 20, 30]);
    assert_eq!(on_time.passed(), [30]);
}

#[test]
fn a_replay_holds_back_the_same_bars_after_a_reconnect() {
    let mut recorded = Loop::fed_by("reconnecting", "on-bars", filling());
    recorded.step(reconnecting_steps());
    let passed = Rc::default();
    let mut nodes = factory(recorded.answers.clone(), Rc::clone(&passed));
    let mut replayed = Graph::with_seed(recorded.graph.journal().seed);
    for step in &recorded.graph.journal().steps {
        replayed.replay(step, &mut nodes).unwrap();
    }
    // The source is journaled, so the replay feeds back the bars it sent and dates them by the
    // recorded step times.
    assert_eq!(*passed.borrow(), [28, 88, 98]);
    assert_eq!(replayed.outputs_hash(), recorded.graph.outputs_hash());
}

#[test]
fn the_widest_live_window_turns_the_check_off() {
    // The bound saturates at the earliest time instead of wrapping round to a late one.
    let mut trusted = Loop::fed_by("reconnecting-trusted", "on-bars", filling());
    trusted.step(reconnecting_steps());
    assert_eq!(trusted.passed(), [28, 38, 48, 58, 68, 78, 88, 98]);
}
