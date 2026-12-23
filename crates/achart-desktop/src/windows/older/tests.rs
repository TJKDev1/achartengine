use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use achart_abi::{Settings, SettingsCodec};
use achart_chart::ChartView;
use achart_chart::testing::{self, pointer};
use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input as NodeInput,
    Node, NodeDescription, NodeError, NodeId, Schema, Timestamp,
};
use achart_draw::Command;
use achart_draw::input::{Button, PointerAction};
use achart_view::{Chart, ChartId, ChartRange, Latest, PaneLayout, Viewport};
use winit::dpi::LogicalSize;

use crate::storage::FileStorage;
use crate::tests::{deliver_all, empty_folder};
use crate::{Host, MAX_LOADED_ROWS, NewChart, WindowKey, Windows, YourDefaults};

/// A window of one chart, whose plot is 200 pixels wide.
const SIZE: LogicalSize<u32> = LogicalSize::new(248, 148);

/// The time between a feed's bars, in nanoseconds.
const BAR: i64 = 10;

/// How a [`Feed`] answers a request for older rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    /// In the update that reads the request.
    AtOnce,
    /// In the update after the one that reads it.
    Later,
    /// Not at all, like a source that can't load any.
    Never,
    /// With an error for times before this one, and at once for others.
    FailsBefore(i64),
    /// With the 500 newest of the bars, and an error in the update after.
    PartThenFails,
}

/// A source of a bar every [`BAR`] ns in `bars`, which starts with those of `held`.
#[derive(Debug)]
struct Feed {
    /// Every bar's time there is, ascending.
    bars: Vec<i64>,
    /// The bars it has sent.
    held: Range<usize>,
    /// The oldest bar it sends when it starts over.
    start: usize,
    answer: Rc<RefCell<Answer>>,
    /// The time each request asked for rows from.
    requests: Rc<RefCell<Vec<i64>>>,
    /// A request to answer in the next update.
    waiting: Option<i64>,
    /// Whether the next update fails.
    fails_next: bool,
    /// The bars to append in the next update, as live ones.
    live: Rc<RefCell<usize>>,
}

fn dataset(times: &[i64]) -> Dataset {
    #[expect(clippy::cast_precision_loss, reason = "the tests' times are small")]
    let closes = times.iter().map(|&time| time as f64).collect();
    let times = times.iter().copied().map(Timestamp).collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(closes)),
        ],
        Some("time"),
    )
    .unwrap()
}

fn schema() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("time", ColumnType::Timestamp),
            ColumnSpec::new("close", ColumnType::F64),
        ],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

impl Feed {
    /// The revise that adds the bars from `from` on, or nothing if there are none.
    fn older(&mut self, from: i64) -> Option<Change> {
        let start = self.bars.partition_point(|&time| time < from);
        let before = self.bars.get(start..self.held.start)?;
        self.held.start = start;
        (!before.is_empty()).then(|| Change::Revise {
            rows: 0..0,
            with: dataset(before),
        })
    }
}

impl Node for Feed {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![schema()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[NodeInput<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        if context.starting_over() {
            self.held.start = self.start;
            let held = dataset(&self.bars[self.held.clone()]);
            return Ok(vec![vec![Change::Reset(held)]]);
        }
        if std::mem::take(&mut self.fails_next) {
            return Err(NodeError {
                message: "the feed refused the rest".into(),
            });
        }
        let mut changes = Vec::new();
        if let Some(from) = self.waiting.take() {
            changes.extend(self.older(from));
        }
        if let Some(from) = context.load_older() {
            self.requests.borrow_mut().push(from.0);
            let answer = *self.answer.borrow();
            match answer {
                Answer::FailsBefore(time) if from.0 < time => {
                    return Err(NodeError {
                        message: "the feed is down".into(),
                    });
                }
                Answer::AtOnce | Answer::FailsBefore(_) => changes.extend(self.older(from.0)),
                Answer::PartThenFails => {
                    let part = self.bars[self.held.start.saturating_sub(500)];
                    changes.extend(self.older(from.0.max(part)));
                    self.fails_next = true;
                }
                Answer::Later => self.waiting = Some(from.0),
                Answer::Never => {}
            }
        }
        let live = self.live.take();
        if live > 0 {
            let end = self.held.end + live;
            changes.push(Change::Append(dataset(&self.bars[self.held.end..end])));
            self.held.end = end;
        }
        Ok(vec![changes])
    }

    fn live_window(&self) -> u64 {
        // The tests step at the time of the newest bar.
        BAR.unsigned_abs()
    }
}

/// Passes input 0's changes on and records them. It ignores its other inputs, which only connect
/// more sources.
#[derive(Debug)]
struct Pass {
    inputs: usize,
    seen: Rc<RefCell<Vec<Change>>>,
}

impl Node for Pass {
    fn inputs(&self) -> Vec<Schema> {
        vec![schema(); self.inputs]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![schema()]
    }

    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[NodeInput<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.seen.borrow_mut().extend_from_slice(inputs[0].changes);
        Ok(vec![inputs[0].changes.to_vec()])
    }
}

fn describe(kind: &str) -> NodeDescription {
    NodeDescription {
        kind: kind.into(),
        settings: Vec::new(),
        settings_version: 1,
    }
}

/// A feed in an [`App`], and what the test reads and sets of it.
#[derive(Clone)]
struct FeedHandle {
    node: NodeId,
    answer: Rc<RefCell<Answer>>,
    requests: Rc<RefCell<Vec<i64>>>,
    live: Rc<RefCell<usize>>,
}

impl FeedHandle {
    fn requests(&self) -> Vec<i64> {
        self.requests.borrow().clone()
    }
}

struct App {
    host: Host,
    windows: Windows,
    /// The time of the next step, if it's after the feed's newest bar.
    now: i64,
}

impl App {
    fn new(test: &str) -> Self {
        let folder = empty_folder(test);
        let host = crate::host::tests::cached_host(
            1,
            FileStorage::new(&folder, 1000),
            FileStorage::new(folder.with_extension("catalogs"), 1000),
        );
        let windows = Windows::new(host.bus());
        Self {
            host,
            windows,
            now: 0,
        }
    }

    /// Adds a feed of `bars` that starts with those of `held`.
    fn feed(&mut self, bars: Vec<i64>, held: Range<usize>, answer: Answer) -> FeedHandle {
        let answer = Rc::new(RefCell::new(answer));
        let requests = Rc::new(RefCell::new(Vec::new()));
        let live = Rc::new(RefCell::new(0));
        let feed = Feed {
            bars,
            start: held.start,
            held,
            answer: Rc::clone(&answer),
            requests: Rc::clone(&requests),
            waiting: None,
            fails_next: false,
            live: Rc::clone(&live),
        };
        let node = self
            .host
            .graph_mut()
            .add_node(Box::new(feed), describe("feed"));
        FeedHandle {
            node,
            answer,
            requests,
            live,
        }
    }

    /// Opens a window with a chart of `node`'s closes, showing `range` or every row.
    fn open(&mut self, node: NodeId, range: Option<(i64, i64)>) -> (WindowKey, ChartId) {
        self.open_on(node, range.map_or(ChartRange::All, fixed))
    }

    fn open_on(&mut self, node: NodeId, range: ChartRange) -> (WindowKey, ChartId) {
        let new = NewChart {
            view: ChartView::new(),
            chart: Chart {
                range,
                panes: PaneLayout::default(),
                link: None,
            },
            symbol: String::new(),
            timeframe: String::new(),
        };
        let (key, chart) = self.windows.open(&mut self.host, new).unwrap();
        let line = testing::line(node, "close", chart);
        self.host.graph_mut().add_series(line).unwrap();
        (key, chart)
    }

    /// Delivers the bus and lets the windows read it, as an app does after each step and input.
    fn deliver(&mut self) {
        deliver_all(self.host.bus());
        self.windows.receive(&mut self.host, &mut |_, _| {});
    }

    /// Steps with `feed` as [`step`](Self::step) does, 2 seconds after the step before.
    fn step_later(&mut self, feed: &FeedHandle) {
        self.now += 2_000_000_000;
        self.step(feed);
    }

    /// Wakes `feed` and steps at the time of its newest bar, or at the time of the step before if
    /// that's later.
    fn step(&mut self, feed: &FeedHandle) {
        self.host.graph_mut().wake(feed.node);
        let newest = self.times(feed.node).last().copied().unwrap_or(0);
        self.now = self.now.max(newest);
        // A feed that fails says so here, and the app carries on.
        let _failed = self.host.step(Timestamp(self.now));
        self.deliver();
    }

    /// Drags the chart in the window `key` `pixels` to the right in `moves` moves, so it shows
    /// earlier times.
    fn drag(&mut self, key: WindowKey, pixels: f32, moves: u16) {
        let from = 20.0;
        self.input(key, PointerAction::Moved, from);
        self.input(key, PointerAction::Pressed(Button::Primary), from);
        for step in 1..=moves {
            let x = from + pixels * f32::from(step) / f32::from(moves);
            self.input(key, PointerAction::Moved, x);
        }
        self.input(key, PointerAction::Released(Button::Primary), from + pixels);
    }

    fn input(&mut self, key: WindowKey, action: PointerAction, x: f32) {
        let input = pointer(action, x, 50.0);
        self.windows
            .input(&mut self.host, key, &input, SIZE)
            .unwrap();
        self.deliver();
    }

    /// The times of `node`'s rows.
    fn times(&self, node: NodeId) -> Vec<i64> {
        let key = self
            .host
            .graph()
            .output(node.output(0))
            .and_then(Dataset::key);
        match key.map(|key| &key.values) {
            Some(ColumnValues::Timestamp(times)) => times.iter().map(|time| time.0).collect(),
            _ => Vec::new(),
        }
    }

    fn range(&self, (key, chart): (WindowKey, ChartId)) -> Option<(i64, i64)> {
        let layout = self.windows.window(key).unwrap().layout().unwrap();
        match layout.chart(chart).unwrap().range {
            ChartRange::Fixed(viewport) => testing::range(Some(viewport)),
            ChartRange::All | ChartRange::Latest(_) => None,
        }
    }

    fn draw(&mut self, key: WindowKey) -> Vec<Command> {
        super::super::tests::draw(&mut self.windows, &mut self.host, key, SIZE)
    }
}

fn fixed((start, end): (i64, i64)) -> ChartRange {
    ChartRange::Fixed(Viewport::new(Timestamp(start), Timestamp(end)).unwrap())
}

/// The newest bars, `bar_width` pixels apart, with no room after them.
fn latest(bar_width: f64) -> ChartRange {
    ChartRange::Latest(Latest::new(bar_width, 0.0).unwrap())
}

/// The times of `count` bars from time 0.
fn bars(count: i64) -> Vec<i64> {
    (0..count).map(|bar| bar * BAR).collect()
}

#[test]
fn a_pan_past_the_first_bar_brings_the_bars_before_it() {
    let mut app = App::new("older-pan");
    // 5,000 bars, of which it starts with the last 100.
    let feed = app.feed(bars(5_000), 4_900..5_000, Answer::Later);
    let chart = app.open(feed.node, Some((49_500, 49_990)));
    app.step(&feed);
    assert_eq!(
        app.times(feed.node).first(),
        Some(&49_000),
        "it starts here"
    );
    assert_eq!(feed.requests(), [], "the chart shows bars it has");

    app.drag(chart.0, 180.0, 1);
    app.drag(chart.0, 180.0, 1);
    let (start, end) = app.range(chart).unwrap();
    assert!(start < 49_000, "the chart shows times before the first bar");
    let drawn = app.draw(chart.0);
    app.step(&feed);
    assert_eq!(feed.requests(), [39_000], "1,000 bars before the first");
    assert_eq!(app.times(feed.node).len(), 100, "they are on their way");
    app.step(&feed);
    assert_eq!(app.times(feed.node), bars(5_000)[3_900..], "they arrived");
    assert_eq!(
        app.range(chart),
        Some((start, end)),
        "the chart shows the same times"
    );
    assert_ne!(app.draw(chart.0), drawn, "with the older bars in them");
    for _ in 0..3 {
        app.step(&feed);
    }
    assert_eq!(feed.requests().len(), 1, "the chart has all it shows");
}

#[test]
fn a_drag_with_steps_between_its_moves_makes_one_request_at_a_time() {
    let mut app = App::new("older-frames");
    let feed = app.feed(bars(5_000), 4_900..5_000, Answer::Later);
    let chart = app.open(feed.node, Some((49_000, 49_990)));
    app.step(&feed);
    for frame in 0..10 {
        app.drag(chart.0, 10.0, 5);
        app.step(&feed);
        assert!(feed.requests().len() <= 1, "frame {frame}");
    }
    assert_eq!(feed.requests(), [39_000], "a page covers the whole drag");
    assert_eq!(app.times(feed.node).len(), 1_100);
}

#[test]
fn charts_on_one_source_share_its_request_and_keep_their_view() {
    let mut app = App::new("older-shared");
    let feed = app.feed(bars(5_000), 4_900..5_000, Answer::AtOnce);
    let near = app.open(feed.node, Some((49_500, 49_800)));
    let left = app.open(feed.node, Some((48_990, 49_300)));
    let further = app.open(feed.node, Some((48_000, 49_300)));
    app.step(&feed);
    let drawn = app.draw(near.0);
    app.step(&feed);
    assert_eq!(
        feed.requests(),
        [39_000],
        "one request for all three charts"
    );
    assert_eq!(app.times(feed.node).len(), 1_100, "a page more");
    assert_eq!(app.range(near), Some((49_500, 49_800)));
    assert_eq!(app.range(left), Some((48_990, 49_300)));
    assert_eq!(app.range(further), Some((48_000, 49_300)));
    assert_eq!(
        app.draw(near.0),
        drawn,
        "a chart of bars that were there draws the same"
    );
}

#[test]
fn a_chart_far_before_the_rows_loads_page_after_page() {
    let mut app = App::new("older-pages");
    let feed = app.feed(bars(5_000), 4_900..5_000, Answer::Later);
    app.open(feed.node, Some((20_000, 49_990)));
    for _ in 0..12 {
        app.step(&feed);
    }
    assert_eq!(
        feed.requests(),
        [39_000, 29_000, 19_000],
        "each page after the one before arrived, up to the chart's start"
    );
}

#[test]
fn a_chart_of_every_row_asks_for_none() {
    let mut app = App::new("older-all");
    let feed = app.feed(bars(200), 100..200, Answer::AtOnce);
    app.open(feed.node, None);
    app.step(&feed);
    app.step(&feed);
    assert_eq!(feed.requests(), []);
}

#[test]
fn requests_reach_past_a_gap_in_the_bars() {
    let mut app = App::new("older-gap");
    // 100 bars, 2,500 bars' time without any, then 100 more.
    let gap = 2_500 * BAR;
    let times = bars(100)
        .into_iter()
        .chain(bars(100).into_iter().map(|time| 990 + gap + time))
        .collect();
    let feed = app.feed(times, 100..200, Answer::AtOnce);
    let first = 990 + gap;
    app.open(feed.node, Some((first - 5, first + 500)));
    app.step(&feed);
    app.step(&feed);
    app.step(&feed);
    assert_eq!(
        feed.requests(),
        [first - 10_000],
        "the source may still answer"
    );
    for _ in 0..6 {
        app.step_later(&feed);
    }
    assert_eq!(
        feed.requests(),
        [first - 10_000, first - 20_000, first - 40_000],
        "each span twice as long"
    );
    assert_eq!(app.times(feed.node).len(), 200, "the bars before the gap");
}

#[test]
fn a_source_with_no_more_rows_is_left_alone_until_the_user_pans_a_minute_later() {
    let mut app = App::new("older-none");
    let feed = app.feed(bars(100), 0..100, Answer::Never);
    let chart = app.open(feed.node, Some((-100, 500)));
    for _ in 0..50 {
        app.step_later(&feed);
    }
    // 1,000 rows, then twice as many each time, up to the 19,900 there is room for.
    assert_eq!(
        feed.requests(),
        [-10_000, -20_000, -40_000, -80_000, -160_000, -199_000]
    );
    app.drag(chart.0, 20.0, 1);
    app.step_later(&feed);
    assert_eq!(feed.requests().len(), 7, "the user panned on");
    app.drag(chart.0, 20.0, 1);
    app.step_later(&feed);
    assert_eq!(feed.requests().len(), 7, "less than a minute later");
    for _ in 0..50 {
        app.step_later(&feed);
    }
    assert_eq!(feed.requests().len(), 8, "a minute later");
}

#[test]
fn a_source_that_answers_late_sends_no_more_than_there_is_room_for() {
    let mut app = App::new("older-late");
    let feed = app.feed(bars(50_000), 49_900..50_000, Answer::Never);
    app.open(feed.node, Some((0, 499_990)));
    for _ in 0..20 {
        app.step_later(&feed);
    }
    let unanswered = feed.requests().len();
    *feed.answer.borrow_mut() = Answer::AtOnce;
    let chart = app.windows.keys()[0];
    app.now += 60_000_000_000;
    app.step(&feed);
    app.drag(chart, 20.0, 1);
    app.step(&feed);
    assert_eq!(feed.requests().len(), unanswered + 1);
    assert_eq!(
        app.times(feed.node).len(),
        MAX_LOADED_ROWS,
        "the longest span holds the rows there is room for"
    );
}

#[test]
fn a_source_that_fails_is_asked_again_only_when_the_chart_moves_further() {
    let mut app = App::new("older-failure");
    // It has the newest 100 bars when it starts, and refuses times before 20,000. After it
    // fails, the graph makes it start over.
    let feed = app.feed(bars(5_000), 4_900..5_000, Answer::FailsBefore(20_000));
    let chart = app.open(feed.node, Some((10_000, 49_990)));
    for _ in 0..40 {
        app.step_later(&feed);
    }
    let until_it_failed = [39_000, 29_000, 19_000];
    assert_eq!(feed.requests(), until_it_failed, "none after the failure");
    assert_eq!(app.times(feed.node).len(), 100, "it started over");
    *feed.answer.borrow_mut() = Answer::AtOnce;
    app.drag(chart.0, 20.0, 1);
    for _ in 0..10 {
        app.step_later(&feed);
    }
    assert!(
        app.times(feed.node)[0] < 10_000,
        "the user panned on, so it tries again"
    );
}

#[test]
fn a_source_holds_about_the_cap_at_most() {
    let mut app = App::new("older-cap");
    // It starts with 19,500 bars, 500 short of the cap.
    let feed = app.feed(bars(25_000), 5_500..25_000, Answer::AtOnce);
    app.open(feed.node, Some((0, 100_000)));
    for _ in 0..4 {
        app.step(&feed);
    }
    assert_eq!(feed.requests(), [50_000], "the 500 rows there is room for");
    assert_eq!(app.times(feed.node).len(), MAX_LOADED_ROWS);
}

/// A source whose outputs each send their bars from the oldest time it was asked for on.
#[derive(Debug)]
struct TwoOutputs {
    outputs: [Vec<i64>; 2],
    from: i64,
    requests: Rc<RefCell<Vec<i64>>>,
}

impl Node for TwoOutputs {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![schema(); 2]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[NodeInput<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        if let Some(from) = context.load_older() {
            self.requests.borrow_mut().push(from.0);
            self.from = self.from.min(from.0);
        }
        let outputs = self.outputs.iter().map(|bars| {
            let start = bars.partition_point(|&time| time < self.from);
            vec![Change::Reset(dataset(&bars[start..]))]
        });
        Ok(outputs.collect())
    }
}

#[test]
fn a_source_with_two_outputs_gets_one_request_by_its_densest() {
    let mut app = App::new("older-two-outputs");
    let requests = Rc::new(RefCell::new(Vec::new()));
    let source = TwoOutputs {
        outputs: [bars(50_000), (0..500).map(|bar| bar * 1_000).collect()],
        from: 490_000,
        requests: Rc::clone(&requests),
    };
    let pass = Pass {
        inputs: 1,
        seen: Rc::default(),
    };
    let graph = app.host.graph_mut();
    let source = graph.add_node(Box::new(source), describe("two"));
    let sparse = graph.add_node(Box::new(pass), describe("pass"));
    graph.connect(source.output(1), sparse.input(0)).unwrap();
    let range = Some((489_000, 499_990));
    app.open(sparse, range);
    app.open(source, range);
    app.host.step(Timestamp(499_990)).unwrap();
    app.deliver();
    app.host.step(Timestamp(499_990)).unwrap();
    app.deliver();
    assert_eq!(*requests.borrow(), [480_000], "1,000 of output 0's bars");
    assert_eq!(app.times(source).len(), 2_000);
}

#[test]
fn every_source_behind_a_chart_is_asked() {
    let mut app = App::new("older-behind");
    let feed = app.feed(bars(5_000), 4_900..5_000, Answer::AtOnce);
    let other = app.feed(bars(5_000), 4_900..5_000, Answer::AtOnce);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let pass = Pass {
        inputs: 2,
        seen: Rc::clone(&seen),
    };
    let graph = app.host.graph_mut();
    let node = graph.add_node(Box::new(pass), describe("pass"));
    graph.connect(feed.node.output(0), node.input(0)).unwrap();
    graph.connect(other.node.output(0), node.input(1)).unwrap();
    app.open(node, Some((48_990, 49_500)));
    app.step(&feed);
    app.step(&feed);
    assert_eq!(feed.requests(), [39_000], "the source of input 0");
    assert_eq!(other.requests(), [39_000], "the source of input 1");
    assert_eq!(app.times(node).len(), 1_100, "the older rows come through");
}

#[test]
fn older_rows_arrive_as_history_and_bars_after_them_as_live() {
    let mut app = App::new("older-live");
    let feed = app.feed(bars(5_010), 4_900..5_000, Answer::AtOnce);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let pass = Pass {
        inputs: 1,
        seen: Rc::clone(&seen),
    };
    let graph = app.host.graph_mut();
    let node = graph.add_node(Box::new(pass), describe("pass"));
    graph.connect(feed.node.output(0), node.input(0)).unwrap();
    app.open(node, Some((48_990, 49_990)));
    app.step(&feed);
    seen.borrow_mut().clear();
    // A bar comes in the same update as the older ones, and another in the next. An alert or an
    // order needs an append (ADR 0037).
    *feed.live.borrow_mut() = 1;
    app.step(&feed);
    let kinds = |changes: &[Change]| -> Vec<&'static str> {
        changes
            .iter()
            .map(|change| match change {
                Change::Reset(_) => "reset",
                Change::Append(_) => "append",
                Change::UpdateLast(_) => "update",
                Change::Revise { .. } => "revise",
            })
            .collect()
    };
    let loaded = kinds(&seen.take());
    assert_eq!(app.times(node).len(), 1_101, "a page and a bar");
    assert_eq!(loaded, ["revise", "revise"], "nothing in it counts as live");
    *feed.live.borrow_mut() = 1;
    app.step(&feed);
    assert_eq!(kinds(&seen.take()), ["append"], "the next bar is live");
}

#[test]
fn a_source_with_other_settings_is_asked_afresh() {
    let mut app = App::new("older-settings");
    let feed = app.feed(bars(100), 0..100, Answer::Never);
    app.open(feed.node, Some((-100, 500)));
    for _ in 0..20 {
        app.step_later(&feed);
    }
    assert_eq!(feed.requests().len(), 6, "it has no more");
    // Another symbol whose first bar has the same time.
    let requests = Rc::new(RefCell::new(Vec::new()));
    let other = Feed {
        bars: (-500..100).map(|bar| bar * BAR).collect(),
        held: 500..600,
        start: 500,
        answer: Rc::new(RefCell::new(Answer::AtOnce)),
        requests: Rc::clone(&requests),
        waiting: None,
        fails_next: false,
        live: Rc::new(RefCell::new(0)),
    };
    let description = NodeDescription {
        settings: vec![1],
        ..describe("feed")
    };
    let mut other = Some(other);
    let mut build = |_: &NodeDescription| -> Result<Box<dyn Node>, NodeError> {
        Ok(Box::new(other.take().unwrap()))
    };
    app.host
        .graph_mut()
        .replace(feed.node, description, &mut build)
        .unwrap();
    app.step(&feed);
    app.step(&feed);
    assert_eq!(requests.borrow().len(), 1, "the new symbol is asked");
    assert_eq!(app.times(feed.node).len(), 600, "and has older bars");
}

#[test]
fn a_source_of_one_bar_is_asked_for_a_little_first() {
    let mut app = App::new("older-one-bar");
    let feed = app.feed(bars(100), 99..100, Answer::AtOnce);
    app.open(feed.node, Some((500, 1_500)));
    for _ in 0..12 {
        app.step_later(&feed);
    }
    // The chart starts 490 ns back. A 1024th of that is less than 1 ns, so a 256th comes first.
    assert_eq!(
        feed.requests(),
        [989, 983, 960, -9_040],
        "a small part of the way to the chart's start, four times as far until bars come, then a page"
    );
    assert_eq!(app.times(feed.node).len(), 100);
}

#[test]
fn a_pan_far_back_never_runs_an_indicator_out_of_fuel() {
    let mut app = App::new("older-indicator");
    let wasm = crate::host::tests::wasm("achart-plugin-sma");
    let plugin = app.host.load_plugin(&wasm, &[]).unwrap();
    let settings = Settings::new()
        .with("column", "close")
        .with("period", 200_i64);
    let sma = app
        .host
        .add_node(&plugin, settings.encode().unwrap(), YourDefaults::none())
        .unwrap();
    let feed = app.feed(bars(50_000), 49_280..50_000, Answer::AtOnce);
    app.host
        .graph_mut()
        .connect(feed.node.output(0), sma.input(0))
        .unwrap();
    app.open(feed.node, Some((0, 499_990)));
    for _ in 0..20 {
        app.host.graph_mut().wake(feed.node);
        app.now = 499_990;
        app.host.step(Timestamp(app.now)).unwrap();
        app.deliver();
    }
    let rows = app.times(feed.node).len();
    assert!(
        (2_000..=MAX_LOADED_ROWS).contains(&rows),
        "it stopped at {rows} rows"
    );
    let averages = app.host.graph().output(sma.output(0)).unwrap();
    assert_eq!(averages.row_count(), rows - 199, "one for each full window");
}

#[test]
fn a_source_that_fails_after_part_of_an_answer_isnt_asked_again_by_itself() {
    let mut app = App::new("older-part");
    let feed = app.feed(bars(5_000), 4_900..5_000, Answer::PartThenFails);
    let chart = app.open(feed.node, Some((48_900, 49_990)));
    for _ in 0..30 {
        app.step_later(&feed);
    }
    assert_eq!(feed.requests(), [39_000]);
    assert_eq!(app.times(feed.node).len(), 100, "it started over");
    app.drag(chart.0, 20.0, 1);
    app.step_later(&feed);
    assert_eq!(feed.requests().len(), 2, "the user panned on");
}

#[test]
fn a_chart_that_moves_left_again_counts_after_one_further_left_is_gone() {
    let mut app = App::new("older-far-chart");
    let feed = app.feed(bars(5_000), 4_900..5_000, Answer::FailsBefore(49_000));
    let far = app.open(feed.node, Some((10_000, 49_990)));
    let near = app.open(feed.node, Some((49_100, 49_990)));
    for _ in 0..4 {
        app.step_later(&feed);
    }
    assert_eq!(feed.requests().len(), 1, "it failed for the far chart");
    app.windows.close(&mut app.host, far.0);
    *feed.answer.borrow_mut() = Answer::AtOnce;
    app.step_later(&feed);
    app.drag(near.0, 60.0, 3);
    app.step_later(&feed);
    assert!(app.range(near).unwrap().0 < 49_000, "past the first bar");
    assert_eq!(feed.requests().len(), 2, "the near chart panned on");
    assert_eq!(app.times(feed.node).len(), 1_100);
}

#[test]
fn a_weekend_in_the_bars_doesnt_lengthen_a_request() {
    let mut app = App::new("older-weekend");
    // It starts with 50 bars on each side of a gap of 4,000 bars' time.
    let monday = 19_999 * BAR + 4_000 * BAR;
    let times = bars(20_000)
        .into_iter()
        .chain(bars(50).into_iter().map(|time| monday + time))
        .collect();
    let feed = app.feed(times, 19_950..20_050, Answer::AtOnce);
    app.open(feed.node, Some((199_000, monday + 490)));
    app.step(&feed);
    app.step(&feed);
    assert_eq!(app.times(feed.node).len(), 1_100, "1,000 rows came");
}

/// A source that keeps only its newest 100 bars: each update adds one and drops the oldest.
#[derive(Debug)]
struct Rolling {
    end: i64,
    requests: Rc<RefCell<usize>>,
}

impl Node for Rolling {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![schema()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[NodeInput<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        *self.requests.borrow_mut() += usize::from(context.load_older().is_some());
        self.end += 1;
        let times: Vec<i64> = (self.end - 100..self.end).map(|bar| bar * BAR).collect();
        Ok(vec![vec![Change::Reset(dataset(&times))]])
    }
}

#[test]
fn a_source_whose_first_row_moves_later_isnt_asked_on_each_step() {
    let mut app = App::new("older-rolling");
    let requests = Rc::new(RefCell::new(0));
    let rolling = Rolling {
        end: 1_000,
        requests: Rc::clone(&requests),
    };
    let node = app
        .host
        .graph_mut()
        .add_node(Box::new(rolling), describe("rolling"));
    app.open(node, Some((0, 10_000)));
    for step in 0..100 {
        app.host.graph_mut().wake(node);
        app.host.step(Timestamp(step * 2_000_000_000)).unwrap();
        app.deliver();
    }
    assert_eq!(*requests.borrow(), 6, "each longer than the one before");
}

#[test]
fn bars_with_nights_between_them_load_without_a_wait_each_night() {
    let mut app = App::new("older-nights");
    // 40 days of 390 one-minute bars, at 10 ns a minute.
    let times: Vec<i64> = (0..40)
        .flat_map(|day| (0..390).map(move |minute| (day * 1_440 + minute) * BAR))
        .collect();
    let count = times.len();
    let feed = app.feed(times, count - 390..count, Answer::AtOnce);
    app.open(feed.node, Some((20 * 1_440 * BAR, 40 * 1_440 * BAR)));
    // Only the first night costs a wait.
    app.step(&feed);
    app.step(&feed);
    app.step_later(&feed);
    for _ in 0..30 {
        app.step(&feed);
    }
    assert!(
        app.times(feed.node)[0] <= 20 * 1_440 * BAR,
        "{} rows from {} requests",
        app.times(feed.node).len(),
        feed.requests().len()
    );
}

#[test]
fn trades_in_bursts_load_by_the_time_between_the_bursts() {
    let mut app = App::new("older-bursts");
    // Three trades in 3 ns, every 10,000 ns.
    let times: Vec<i64> = (0..5_000)
        .flat_map(|burst| (0..3).map(move |trade| burst * 10_000 + trade))
        .collect();
    let feed = app.feed(times, 12_000..15_000, Answer::AtOnce);
    app.open(feed.node, Some((39_000_000, 49_000_000)));
    app.step(&feed);
    app.step(&feed);
    let came = app.times(feed.node).len() - 3_000;
    assert!((800..1_200).contains(&came), "{came} rows came");
}

#[test]
fn a_chart_that_follows_its_newest_bars_loads_until_they_fill_its_plot() {
    let mut app = App::new("older-latest");
    let feed = app.feed(bars(5_000), 4_990..5_000, Answer::AtOnce);
    // The plot is 200 pixels wide, so it shows 200 bars of the 10 there are.
    let chart = app.open_on(feed.node, latest(1.0));
    app.step(&feed);
    app.step(&feed);
    assert_eq!(feed.requests(), [], "nothing says how wide its plot is yet");
    app.draw(chart.0);
    app.step(&feed);
    app.step(&feed);
    assert_eq!(feed.requests(), [39_900], "1,000 bars before the first");
    assert_eq!(app.times(feed.node).len(), 1_010);
    for _ in 0..5 {
        app.draw(chart.0);
        app.step_later(&feed);
    }
    assert_eq!(feed.requests().len(), 1, "the plot is full");
    app.windows
        .set_range(chart.0, chart.1, latest(0.1))
        .unwrap();
    app.deliver();
    app.step(&feed);
    assert_eq!(
        feed.requests(),
        [39_900, 29_900],
        "zoomed out, it shows 2,000"
    );
}

#[test]
fn a_chart_whose_newest_bars_fill_its_plot_asks_for_none() {
    let mut app = App::new("older-latest-full");
    let feed = app.feed(bars(5_000), 4_900..5_000, Answer::AtOnce);
    let chart = app.open_on(feed.node, latest(4.0));
    app.step(&feed);
    app.draw(chart.0);
    app.step(&feed);
    app.step(&feed);
    assert_eq!(feed.requests(), [], "it shows 50 of its 100 bars");
}

#[test]
fn a_chart_that_follows_a_source_with_no_more_rows_stops_asking() {
    let mut app = App::new("older-latest-none");
    let feed = app.feed(bars(300), 0..10, Answer::Never);
    let chart = app.open_on(feed.node, latest(1.0));
    app.step(&feed);
    for _ in 0..100 {
        // A new bar moves the start of the range right.
        *feed.live.borrow_mut() = 1;
        app.draw(chart.0);
        app.step_later(&feed);
    }
    assert_eq!(
        feed.requests(),
        [-10_000, -20_000, -40_000, -80_000, -160_000, -199_790],
        "each span twice as long, up to the 19,979 rows there is room for"
    );
    app.windows
        .set_range(chart.0, chart.1, latest(0.5))
        .unwrap();
    app.deliver();
    app.step(&feed);
    assert_eq!(feed.requests().len(), 7, "the user zoomed out");
}

#[test]
fn a_following_chart_that_starts_earlier_by_itself_doesnt_ask_a_failed_source() {
    let mut app = App::new("older-latest-failure");
    let feed = app.feed(bars(5_000), 4_990..5_000, Answer::FailsBefore(49_000));
    let chart = app.open_on(feed.node, latest(1.0));
    app.step(&feed);
    app.draw(chart.0);
    app.step(&feed);
    app.step(&feed);
    assert_eq!(feed.requests(), [39_900], "it failed");
    // A wider plot shows earlier times at the same bar width.
    let wider = LogicalSize::new(SIZE.width * 2, SIZE.height);
    super::super::tests::draw(&mut app.windows, &mut app.host, chart.0, wider);
    for _ in 0..5 {
        app.step_later(&feed);
    }
    assert_eq!(feed.requests().len(), 1, "the user didn't move the chart");
    app.windows
        .set_range(chart.0, chart.1, latest(0.5))
        .unwrap();
    app.step_later(&feed);
    app.step_later(&feed);
    assert_eq!(feed.requests().len(), 2, "the user zoomed out");
}

#[test]
fn a_zoom_in_doesnt_ask_a_failed_source_again() {
    let mut app = App::new("older-latest-zoom-in");
    let feed = app.feed(bars(5_000), 4_990..5_000, Answer::FailsBefore(49_000));
    let chart = app.open_on(feed.node, latest(1.0));
    app.step(&feed);
    app.draw(chart.0);
    app.step_later(&feed);
    app.step_later(&feed);
    assert_eq!(feed.requests().len(), 1, "it failed");
    app.windows
        .set_range(chart.0, chart.1, latest(2.0))
        .unwrap();
    for _ in 0..3 {
        app.step_later(&feed);
    }
    assert_eq!(feed.requests().len(), 1, "it shows fewer bars than before");
}

#[test]
fn a_new_symbol_is_asked_by_the_starting_range() {
    let mut app = App::new("older-starting-range");
    app.windows.set_starting_range(latest(1.0));
    let feed = app.feed(bars(5_000), 4_990..5_000, Answer::AtOnce);
    let chart = app.open(feed.node, Some((49_900, 49_990)));
    app.step(&feed);
    app.draw(chart.0);
    app.windows
        .set_range(chart.0, chart.1, fixed((20_000, 30_000)))
        .unwrap();
    // It notes the symbol the range was picked for.
    app.draw(chart.0);
    app.host.set_chart_symbol(chart.1, "OTHER".into()).unwrap();
    for _ in 0..6 {
        app.step(&feed);
    }
    assert_eq!(
        feed.requests(),
        [39_900],
        "enough for the newest 200 bars, and none for the old times"
    );
}

#[test]
fn a_source_whose_outputs_take_turns_being_the_longest_stays_under_the_cap() {
    let mut app = App::new("older-uneven");
    let requests = Rc::new(RefCell::new(Vec::new()));
    // Output 0 has a bar every 10 ns since 480,000. Output 1 has one every 5 ns until then, and
    // one every 100 ns after.
    let source = TwoOutputs {
        outputs: [
            (48_000..50_000).map(|bar| bar * 10).collect(),
            (0..96_000)
                .map(|bar| bar * 5)
                .chain((4_800..5_000).map(|bar| bar * 100))
                .collect(),
        ],
        from: 490_000,
        requests: Rc::clone(&requests),
    };
    let node = app
        .host
        .graph_mut()
        .add_node(Box::new(source), describe("uneven"));
    app.open(node, Some((0, 499_990)));
    for step in 0..40 {
        app.host.graph_mut().wake(node);
        app.host.step(Timestamp(step * 2_000_000_000)).unwrap();
        app.deliver();
    }
    let graph = app.host.graph();
    let rows = |port| graph.output(node.output(port)).unwrap().row_count();
    assert_eq!(rows(0), 2_000, "all of output 0");
    // Requests go back from the first row of output 0, which has no more after the first. From
    // the third on, spans go by output 1's 5 ns a bar. The sixth is that of the 11,800 rows there
    // is room for, and the last that of the 8,000 left, which it has already.
    assert_eq!(
        *requests.borrow(),
        [
            480_000, 470_000, 470_000, 460_000, 440_000, 421_000, 440_000
        ]
    );
    assert_eq!(rows(1), 12_000, "none past the cap");
}

#[test]
fn an_output_no_chart_reads_neither_brings_nor_blocks_requests() {
    // Output 0 has 2,000 dense bars, and output 1 a bar every 1,000 ns.
    for (case, first, start, asked) in [
        ("the chart shows bars it has", 100_000, 100_000, 0),
        ("output 0 starts before the chart", 400_000, 450_000, 1),
    ] {
        let mut app = App::new("older-unread-output");
        let requests = Rc::new(RefCell::new(Vec::new()));
        let source = TwoOutputs {
            outputs: [
                (0..2_000).map(|bar| first + bar * 10).collect(),
                (100..500).map(|bar| bar * 1_000).collect(),
            ],
            from: if asked == 0 { 0 } else { 490_000 },
            requests: Rc::clone(&requests),
        };
        let pass = Pass {
            inputs: 1,
            seen: Rc::default(),
        };
        let graph = app.host.graph_mut();
        let source = graph.add_node(Box::new(source), describe("two"));
        let sparse = graph.add_node(Box::new(pass), describe("pass"));
        graph.connect(source.output(1), sparse.input(0)).unwrap();
        app.open(sparse, Some((start, 499_000)));
        for step in 0..3 {
            app.host.graph_mut().wake(source);
            app.host.step(Timestamp(step)).unwrap();
            app.deliver();
        }
        assert_eq!(requests.borrow().len().min(1), asked, "{case}");
    }
}

#[test]
fn long_bursts_of_trades_load_too() {
    let mut app = App::new("older-long-bursts");
    // 30 trades 1 us apart, every 10 s.
    let times: Vec<i64> = (0..500)
        .flat_map(|burst| (0..30).map(move |trade| burst * 10_000_000_000 + trade * 1_000))
        .collect();
    let feed = app.feed(times, 12_000..15_000, Answer::AtOnce);
    app.open(feed.node, Some((3_900_000_000_000, 5_000_000_000_000)));
    app.step(&feed);
    app.step(&feed);
    let came = app.times(feed.node).len() - 3_000;
    assert!((900..1_100).contains(&came), "{came} rows came");
}

#[test]
fn two_bars_around_a_weekend_dont_bring_every_row_there_is() {
    let mut app = App::new("older-friday-monday");
    let friday = 29_999 * BAR;
    let monday = friday + 3_900 * BAR;
    let times = bars(30_000).into_iter().chain([monday]).collect();
    let feed = app.feed(times, 29_999..30_001, Answer::AtOnce);
    // The chart shows 300 bars before Friday's last.
    app.open(feed.node, Some((friday - 300 * BAR, monday)));
    for _ in 0..12 {
        app.step_later(&feed);
    }
    let first = app.times(feed.node)[0];
    assert!(first <= friday - 300 * BAR, "the chart is full");
    let rows = app.times(feed.node).len();
    assert!(rows <= 1_100, "{rows} rows, about a page");
}

#[test]
fn bars_that_say_how_far_apart_they_are_start_the_spans_over() {
    // How many requests one bar gets before two live ones say how far apart bars are. After 6
    // the span reached the chart's start.
    for unanswered in [3, 6] {
        let mut app = App::new("older-spacing");
        let feed = app.feed(bars(6_000), 5_000..5_001, Answer::Never);
        app.open(feed.node, Some((0, 50_000)));
        app.step(&feed);
        // Each takes a step to read it and one to wait.
        for _ in 1..2 * unanswered {
            app.step_later(&feed);
        }
        assert_eq!(feed.requests().len(), unanswered);
        *feed.live.borrow_mut() = 2;
        app.step_later(&feed);
        app.step_later(&feed);
        assert_eq!(
            feed.requests().last(),
            Some(&40_000),
            "a page before 50,000, after {unanswered}"
        );
    }
}

#[test]
fn a_retry_counts_from_where_a_zoom_in_left_the_chart() {
    let mut app = App::new("older-latest-zooms");
    let feed = app.feed(bars(5_000), 4_990..5_000, Answer::FailsBefore(49_000));
    let (window, chart) = app.open_on(feed.node, latest(1.0));
    app.step(&feed);
    app.draw(window);
    app.step_later(&feed);
    app.step_later(&feed);
    assert_eq!(feed.requests().len(), 1, "it failed");
    app.windows.set_range(window, chart, latest(2.0)).unwrap();
    app.step_later(&feed);
    let wider = LogicalSize::new(SIZE.width * 2, SIZE.height);
    super::super::tests::draw(&mut app.windows, &mut app.host, window, wider);
    app.step_later(&feed);
    app.step_later(&feed);
    assert_eq!(feed.requests().len(), 1, "only the window got wider");
    app.draw(window);
    app.step_later(&feed);
    app.windows.set_range(window, chart, latest(1.0)).unwrap();
    app.step_later(&feed);
    app.step_later(&feed);
    assert_eq!(feed.requests().len(), 2, "back out to the first range");
}

#[test]
fn only_the_source_of_a_chart_past_its_bars_is_asked() {
    let mut app = App::new("older-two-sources");
    let past = app.feed(bars(5_000), 4_900..5_000, Answer::Later);
    let full = app.feed(bars(5_000), 4_900..5_000, Answer::Later);
    app.open(past.node, Some((48_000, 49_990)));
    app.open(full.node, Some((49_000, 49_990)));
    app.host.step(Timestamp(49_990)).unwrap();
    assert!(app.windows.load_older_rows(&mut app.host), "one is asked");
    assert!(!app.windows.load_older_rows(&mut app.host), "it was asked");
    app.step(&full);
    assert_eq!((past.requests().len(), full.requests().len()), (1, 0));
}

#[test]
fn two_sources_are_asked_at_once() {
    let mut app = App::new("older-both-sources");
    for _ in 0..2 {
        let feed = app.feed(bars(5_000), 4_900..5_000, Answer::Later);
        app.open(feed.node, Some((48_000, 49_990)));
    }
    app.host.step(Timestamp(49_990)).unwrap();
    assert!(app.windows.load_older_rows(&mut app.host));
    assert!(!app.windows.load_older_rows(&mut app.host), "both were");
}

#[test]
fn trades_at_one_time_dont_lift_the_cap() {
    let mut app = App::new("older-one-time");
    // Half of the rows it starts with share the time of the last one.
    let mut times = bars(41_000);
    let last = 40_999 * BAR;
    times.extend(std::iter::repeat_n(last, 1_100));
    let feed = app.feed(times, 40_000..42_100, Answer::AtOnce);
    app.open(feed.node, Some((0, last)));
    app.step(&feed);
    app.step(&feed);
    let came = app.times(feed.node).len() - 2_100;
    assert!((400..=1_000).contains(&came), "{came} rows came");
    for _ in 0..60 {
        app.step_later(&feed);
    }
    let rows = app.times(feed.node).len();
    assert!((19_900..=MAX_LOADED_ROWS).contains(&rows), "{rows} rows");
}

#[test]
fn a_long_burst_of_trades_doesnt_end_the_search() {
    let mut app = App::new("older-one-burst");
    // Trades a second apart, then 600 of them 1 us apart.
    let second = 1_000_000_000;
    let burst = 5_000 * second;
    let times = (0..5_000).map(|trade| trade * second);
    let times = times.chain((0..600).map(|trade| burst + trade * 1_000));
    let feed = app.feed(times.collect(), 4_500..5_600, Answer::AtOnce);
    app.open(feed.node, Some((0, burst)));
    for _ in 0..40 {
        app.step_later(&feed);
    }
    assert_eq!(app.times(feed.node).len(), 5_600, "every trade");
}

/// Opens a chart of each output of `charts` of a source of `outputs`, from the time given with
/// it, and steps 60 times. Returns the rows of each output, and the number of requests.
fn load_outputs(
    test: &str,
    outputs: [Vec<i64>; 2],
    from: i64,
    charts: &[(usize, i64)],
) -> ([usize; 2], usize) {
    let mut app = App::new(test);
    let requests = Rc::new(RefCell::new(Vec::new()));
    let source = TwoOutputs {
        outputs,
        from,
        requests: Rc::clone(&requests),
    };
    let graph = app.host.graph_mut();
    let source = graph.add_node(Box::new(source), describe("two"));
    for &(port, start) in charts {
        let pass = Pass {
            inputs: 1,
            seen: Rc::default(),
        };
        let graph = app.host.graph_mut();
        let chart = graph.add_node(Box::new(pass), describe("pass"));
        graph.connect(source.output(port), chart.input(0)).unwrap();
        app.open(chart, Some((start, 10_000_000)));
    }
    for step in 0..60 {
        app.host.graph_mut().wake(source);
        app.host.step(Timestamp(step * 2_000_000_000)).unwrap();
        app.deliver();
    }
    let graph = app.host.graph();
    let rows = |port| graph.output(source.output(port)).unwrap().row_count();
    let asked = requests.borrow().len();
    ([rows(0), rows(1)], asked)
}

#[test]
fn an_output_loads_on_after_another_has_no_more_rows() {
    // Output 0 has nothing before 480,000. Output 1 goes back to 0, and starts far before it.
    let outputs = [
        (48_000..50_000).map(|bar| bar * 10).collect(),
        (0..200).map(|bar| bar * 1_000).collect(),
    ];
    let (rows, _) = load_outputs("older-one-ends", outputs, 190_000, &[(0, 0), (1, 0)]);
    assert_eq!(rows, [2_000, 200]);
}

#[test]
fn dense_trades_dont_hold_back_the_bars_beside_them() {
    // 2,000 trades 1 ns apart with none before them, and a chart of the bars alone.
    for (gap, most) in [(100_000, 10), (1_000, 25)] {
        let bars: Vec<i64> = (0..1_000).map(|bar| bar * gap).collect();
        let last = 999 * gap;
        let trades = (0..2_000).map(|trade| last + trade).collect();
        let from = last - 10 * gap;
        let (rows, asked) = load_outputs("older-dense", [trades, bars], from, &[(1, 0)]);
        assert_eq!(rows, [2_000, 1_000], "bars {gap} ns apart");
        assert!(asked <= most, "{asked} requests for bars {gap} ns apart");
    }
}

#[test]
fn trades_that_go_on_after_the_bars_end_stay_under_the_cap() {
    let trades = (0..100_000).map(|trade| trade * 10).collect();
    let bars = (900..1_000).map(|bar| bar * 1_000).collect();
    let (rows, _) = load_outputs("older-bars-end", [trades, bars], 990_000, &[(1, 0)]);
    assert_eq!(rows[1], 100, "there are no bars before those");
    assert!((10_000..=MAX_LOADED_ROWS).contains(&rows[0]), "{rows:?}");
}

#[test]
fn rows_past_a_pause_from_another_outputs_request_are_followed_on() {
    // Output 0 pauses from 185,000 to 480,000, longer than its search goes. Output 1 has a row
    // every 340 ns, so its requests get past that before its own chart, from 190,000, is full.
    let outputs = [
        (10_000..18_500)
            .chain(48_000..50_000)
            .map(|bar| bar * 10)
            .collect(),
        (0..1_470).map(|bar| bar * 340).collect(),
    ];
    let charts = [(0, 0), (1, 190_000)];
    let (rows, _) = load_outputs("older-past-pause", outputs, 490_000, &charts);
    assert_eq!(rows[0], 10_500, "all of output 0");
}

#[test]
fn two_bars_beside_dense_trades_load_the_bars_before_them() {
    let bars: Vec<i64> = (0..1_000).map(|bar| bar * 100_000).collect();
    let last = 99_900_000;
    let trades = (0..2_000).map(|trade| last + trade).collect();
    let (rows, _) = load_outputs("older-two-bars", [trades, bars], last - 100_000, &[(1, 0)]);
    assert_eq!(rows, [2_000, 1_000]);
}

#[test]
fn a_source_that_drops_its_older_rows_without_failing_is_left_alone() {
    /// Answers each request, and starts over with its newest bars in the update after.
    #[derive(Debug)]
    struct Forgets {
        requests: Rc<RefCell<Vec<i64>>>,
    }
    impl Node for Forgets {
        fn inputs(&self) -> Vec<Schema> {
            Vec::new()
        }
        fn outputs(&self) -> Vec<Schema> {
            vec![schema()]
        }
        fn update(
            &mut self,
            context: &mut Context<'_>,
            _: &[NodeInput<'_>],
        ) -> Result<Vec<Vec<Change>>, NodeError> {
            let from = context.load_older().map(|from| from.0);
            self.requests.borrow_mut().extend(from);
            let mut times = bars(5_000);
            times.retain(|&time| time >= from.unwrap_or(49_000));
            Ok(vec![vec![Change::Reset(dataset(&times))]])
        }
    }
    let mut app = App::new("older-forgets");
    let requests = Rc::new(RefCell::new(Vec::new()));
    let source = Forgets {
        requests: Rc::clone(&requests),
    };
    let graph = app.host.graph_mut();
    let node = graph.add_node(Box::new(source), describe("forgets"));
    app.open(node, Some((38_000, 49_990)));
    for step in 0..100 {
        // It reads a request in the update it is asked in, and drops the rows in the next.
        app.host.graph_mut().wake(node);
        app.host.step(Timestamp(step * 2_000_000_000)).unwrap();
        if step % 2 == 0 {
            app.deliver();
        }
    }
    assert_eq!(*requests.borrow(), [39_000]);
}

#[test]
fn moving_another_chart_doesnt_ask_a_failed_source_again() {
    let mut app = App::new("older-other-chart");
    let feed = app.feed(bars(5_000), 4_990..5_000, Answer::FailsBefore(49_000));
    let left = app.open_on(feed.node, latest(1.0));
    let other = app.open(feed.node, Some((49_950, 49_990)));
    app.step(&feed);
    app.draw(left.0);
    app.step_later(&feed);
    app.step_later(&feed);
    assert_eq!(feed.requests().len(), 1, "it failed");
    app.windows
        .set_range(other.0, other.1, fixed((49_960, 49_990)))
        .unwrap();
    app.step_later(&feed);
    let wider = LogicalSize::new(SIZE.width * 2, SIZE.height);
    super::super::tests::draw(&mut app.windows, &mut app.host, left.0, wider);
    for _ in 0..3 {
        app.step_later(&feed);
    }
    assert_eq!(feed.requests().len(), 1, "no chart was moved further left");
}
