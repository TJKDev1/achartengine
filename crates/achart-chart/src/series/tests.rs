use achart_core::{
    Change, ChartId, Column, ColumnValues, Context, Dataset, Graph, HostEdit, Input, Node,
    NodeDescription, NodeError, Schema, SeriesId, Timestamp,
};
use achart_series::{Drawn, Line};
use achart_view::{ChartRange, Frame, LinearScale, Span, TimeScale, XScale, YScale};
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

use super::{
    FRAMES_OVER_BUDGET, NativeSeries, Problem, SeriesInstance, SeriesInstances, SeriesKinds,
    SeriesProblem,
};
use crate::testing::{Kinds, chart, decode, graph, rows};

/// What the [`Counting`] instances of one test were asked to do, in order.
#[derive(Debug, Default)]
pub(crate) struct Log {
    /// The settings of each Bind.
    pub(crate) binds: Vec<String>,
    /// The changes of each Feed.
    pub(crate) feeds: Vec<Vec<Vec<Change>>>,
    /// The settings of each Draw.
    pub(crate) draws: Vec<String>,
}

/// A line that logs each call, which keeps rows as a plugin does if `keeps_rows`, and fails
/// its Feeds while `fail_feeds` is set.
pub(crate) struct Counting {
    line: NativeSeries,
    log: Rc<RefCell<Log>>,
    keeps_rows: bool,
    fail_feeds: Rc<Cell<bool>>,
}

impl SeriesInstance for Counting {
    fn bind(
        &mut self,
        settings: &[u8],
        outputs: &[Schema],
    ) -> Result<achart_series::Bound, String> {
        self.log.borrow_mut().binds.push(text(settings));
        self.line.bind(settings, outputs)
    }

    fn keeps_rows(&self) -> bool {
        self.keeps_rows
    }

    fn feed(&mut self, changes: &[Vec<Change>]) -> Result<(), String> {
        self.log.borrow_mut().feeds.push(changes.to_vec());
        if self.fail_feeds.get() {
            return Err("the copy is full".into());
        }
        Ok(())
    }

    fn draw(
        &mut self,
        settings: &[u8],
        inputs: &[&Dataset],
        frame: &Frame,
    ) -> Result<Drawn, String> {
        self.log.borrow_mut().draws.push(text(settings));
        self.line.draw(settings, inputs, frame)
    }
}

/// Starts [`Counting`] lines for the kind `line`, all logging to one [`Log`].
#[derive(Default)]
pub(crate) struct CountingKinds {
    pub(crate) log: Rc<RefCell<Log>>,
    pub(crate) keeps_rows: bool,
    pub(crate) fail_feeds: Rc<Cell<bool>>,
}

impl CountingKinds {
    /// Kinds whose instances keep rows as plugins do.
    pub(crate) fn keeping_rows() -> Self {
        Self {
            keeps_rows: true,
            ..Self::default()
        }
    }

    pub(crate) fn binds(&self) -> usize {
        self.log.borrow().binds.len()
    }

    pub(crate) fn draws(&self) -> usize {
        self.log.borrow().draws.len()
    }
}

impl SeriesKinds for CountingKinds {
    fn start(&mut self, kind: &str) -> Option<Result<Box<dyn SeriesInstance>, String>> {
        if kind == "broken" {
            return Some(Err("the module doesn't start".into()));
        }
        let mut native = Kinds;
        native.start(kind)?.ok()?;
        Some(Ok(Box::new(Counting {
            line: NativeSeries::new(Box::new(Line), decode),
            log: Rc::clone(&self.log),
            keeps_rows: self.keeps_rows,
            fail_feeds: Rc::clone(&self.fail_feeds),
        })))
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A graph of ten rows with a chart of a line of `close`.
fn one_line() -> (Graph, ChartId, SeriesId) {
    let (mut graph, rows) = graph(10, true).unwrap();
    let (chart, series) = chart(&mut graph, rows, &["close"]).unwrap();
    (graph, chart, series[0])
}

/// A frame over the rows of [`one_line`]: 0 to 90 ns across 100 pixels, values 0 to 10.
fn frame() -> Frame {
    Frame {
        x: XScale::Time(
            TimeScale::new(Timestamp(0), Timestamp(90), Span::new(0.0, 100.0)).unwrap(),
        ),
        y: YScale::Linear(LinearScale::new(Span::new(0.0, 10.0), Span::new(100.0, 0.0)).unwrap()),
    }
}

/// Whether every change in `feed` is a reset.
fn resets(feed: &[Vec<Change>]) -> bool {
    feed.iter()
        .flatten()
        .all(|change| matches!(change, Change::Reset(_)))
        && feed.iter().any(|changes| !changes.is_empty())
}

#[test]
fn a_new_series_is_bound_once() {
    let (mut graph, chart, id) = one_line();
    let mut kinds = CountingKinds::default();
    let mut series = SeriesInstances::new();
    assert_eq!(series.bound(id), None, "nothing before the first frame");
    series.before_frame(&mut graph, &mut kinds, &[chart]);
    series.before_frame(&mut graph, &mut kinds, &[chart]);
    assert_eq!(kinds.log.borrow().binds, ["close"], "one Bind");
    let bound = series.bound(id).unwrap();
    assert_eq!(bound.legend[0].column, "close", "what it read");
    assert!(series.take_problems().is_empty());
}

#[test]
fn native_series_queues_are_drained_on_screen_or_not() {
    let (mut graph, _, id) = one_line();
    let mut kinds = CountingKinds::default();
    let mut series = SeriesInstances::new();
    series.before_frame(&mut graph, &mut kinds, &[]);
    assert!(
        kinds.log.borrow().feeds.is_empty(),
        "a native series isn't fed"
    );
    let left = graph.take_series_changes(id).unwrap();
    assert!(
        left.iter().all(Vec::is_empty),
        "the host took and dropped the reset: {left:?}"
    );
}

#[test]
fn a_series_that_keeps_rows_is_fed_only_on_screen() {
    let (mut graph, chart, _) = one_line();
    let mut kinds = CountingKinds::keeping_rows();
    let mut series = SeriesInstances::new();
    series.before_frame(&mut graph, &mut kinds, &[ChartId(chart.0 + 1)]);
    assert!(kinds.log.borrow().feeds.is_empty(), "not on screen");
    series.before_frame(&mut graph, &mut kinds, &[chart]);
    series.before_frame(&mut graph, &mut kinds, &[chart]);
    let log = kinds.log.borrow();
    assert_eq!(log.feeds.len(), 1, "one Feed, of the queue it kept");
    assert!(resets(&log.feeds[0]), "a reset: {:?}", log.feeds[0]);
}

#[test]
fn a_failed_feed_makes_the_next_one_a_reset() {
    let (mut graph, chart, _) = one_line();
    let mut kinds = CountingKinds::keeping_rows();
    kinds.fail_feeds.set(true);
    let mut series = SeriesInstances::new();
    series.before_frame(&mut graph, &mut kinds, &[chart]);
    assert_eq!(
        series.take_problems(),
        [SeriesProblem {
            series: SeriesId(0),
            kind: Problem::Feed("the copy is full".into()),
        }]
    );
    kinds.fail_feeds.set(false);
    series.before_frame(&mut graph, &mut kinds, &[chart]);
    let log = kinds.log.borrow();
    assert_eq!(log.feeds.len(), 2, "fed again without a new row");
    assert!(resets(&log.feeds[1]), "a reset: {:?}", log.feeds[1]);
}

#[test]
fn a_bind_that_reads_other_inputs_resets_them() {
    let (mut graph, chart, id) = one_line();
    let mut kinds = CountingKinds::keeping_rows();
    let mut series = SeriesInstances::new();
    series.before_frame(&mut graph, &mut kinds, &[chart]);
    let mut half = graph.series(id).unwrap().clone();
    half.settings = b"half".to_vec();
    graph.set_series(id, half).unwrap();
    series.before_frame(&mut graph, &mut kinds, &[chart]);
    let log = kinds.log.borrow();
    assert_eq!(log.binds, ["close", "half"]);
    assert_eq!(log.feeds.len(), 2, "the new column crossed");
    assert!(resets(&log.feeds[1]), "a reset: {:?}", log.feeds[1]);
}

/// A source of one row with a time and no other column.
#[derive(Debug)]
struct Times;

impl Times {
    fn dataset() -> Dataset {
        let times = ColumnValues::Timestamp(vec![Timestamp(0)]);
        Dataset::new(vec![Column::new("time", times)], Some("time")).unwrap()
    }
}

impl Node for Times {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Self::dataset().schema()]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![vec![Change::Reset(Self::dataset())]])
    }
}

#[test]
fn outputs_are_checked_after_each_edit_that_changes_them() {
    let (mut graph, chart, id) = one_line();
    let mut kinds = CountingKinds::default();
    let mut series = SeriesInstances::new();
    series.before_frame(&mut graph, &mut kinds, &[chart]);
    assert!(series.draw(&graph, id, &frame()).is_some(), "drawn");
    let description = NodeDescription {
        kind: "times".into(),
        settings: Vec::new(),
        settings_version: 1,
    };
    let other = graph.add_node(Box::new(Times), description);
    graph.step(Timestamp(1)).unwrap();
    let mut moved = graph.series(id).unwrap().clone();
    let bound_to = moved.inputs[0];
    moved.inputs = vec![other.output(0)];
    graph.set_series(id, moved.clone()).unwrap();
    series.before_frame(&mut graph, &mut kinds, &[chart]);
    let problems = series.take_problems();
    assert!(
        matches!(
            &problems[..],
            [SeriesProblem {
                kind: Problem::Unfit(_),
                ..
            }]
        ),
        "{problems:?}"
    );
    assert_eq!(series.bound(id), None, "unfit");
    assert!(series.draw(&graph, id, &frame()).is_none(), "not drawn");
    moved.inputs = vec![bound_to];
    graph.set_series(id, moved).unwrap();
    series.before_frame(&mut graph, &mut kinds, &[chart]);
    assert!(series.bound(id).is_some(), "fits again");
    assert_eq!(kinds.binds(), 1, "checked without binding again");
    assert!(series.take_problems().is_empty());
}

#[test]
fn problems_are_reported_once() {
    let (mut graph, rows_node) = graph(10, true).unwrap();
    let (chart, ids) = chart(&mut graph, rows_node, &["close", "close", "close"]).unwrap();
    let mut broken_kind = graph.series(ids[2]).unwrap().clone();
    broken_kind.kind = "broken".into();
    graph.set_series(ids[2], broken_kind).unwrap();
    let mut unknown = graph.series(ids[0]).unwrap().clone();
    unknown.kind = "candles".into();
    graph.set_series(ids[0], unknown).unwrap();
    let mut broken = graph.series(ids[1]).unwrap().clone();
    broken.settings = vec![0xff];
    graph.set_series(ids[1], broken).unwrap();
    let mut series = SeriesInstances::new();
    let mut kinds = CountingKinds::default();
    series.before_frame(&mut graph, &mut kinds, &[chart]);
    series.before_frame(&mut graph, &mut kinds, &[chart]);
    let problems: Vec<String> = series
        .take_problems()
        .iter()
        .map(|problem| problem.kind.to_string())
        .collect();
    assert_eq!(
        problems,
        [
            "the app has no series of kind `candles`",
            "couldn't bind: invalid utf-8 sequence of 1 bytes from index 0",
            "couldn't start: the module doesn't start",
        ]
    );
    assert!(series.take_problems().is_empty(), "taken");
}

#[test]
fn a_settings_drag_draws_with_the_draft_and_sets_once_on_release() {
    let (mut graph, chart, id) = one_line();
    let mut kinds = CountingKinds::default();
    let mut series = SeriesInstances::new();
    series.before_frame(&mut graph, &mut kinds, &[chart]);
    series.drag(id, b"half".to_vec());
    series.before_frame(&mut graph, &mut kinds, &[chart]);
    series.draw(&graph, id, &frame()).unwrap().unwrap();
    assert_eq!(
        kinds.log.borrow().binds,
        ["close", "half"],
        "bound with the draft"
    );
    assert_eq!(kinds.log.borrow().draws, ["half"], "drawn with the draft");
    assert_eq!(
        graph.series(id).unwrap().settings,
        b"close",
        "the graph waits"
    );
    graph.step(Timestamp(1)).unwrap();
    drop(graph.take_journal());
    assert!(series.release(&mut graph, id).unwrap(), "released");
    assert!(
        !series.release(&mut graph, id).unwrap(),
        "nothing left to release"
    );
    assert_eq!(graph.series(id).unwrap().settings, b"half");
    graph.step(Timestamp(2)).unwrap();
    let journal = graph.take_journal();
    let sets = journal
        .steps
        .iter()
        .flat_map(|step| &step.edits)
        .filter(|edit| matches!(edit, HostEdit::SetSeries { .. }))
        .count();
    assert_eq!(sets, 1, "one set_series");
    series.before_frame(&mut graph, &mut kinds, &[chart]);
    assert_eq!(kinds.binds(), 2, "the release needs no Bind");

    series.drag(id, b"close".to_vec());
    series.before_frame(&mut graph, &mut kinds, &[chart]);
    series.cancel_drag(id);
    series.before_frame(&mut graph, &mut kinds, &[chart]);
    assert_eq!(
        kinds.log.borrow().binds,
        ["close", "half", "close", "half"],
        "a cancelled drag binds the graph's settings again"
    );
    assert!(
        !series.release(&mut graph, id).unwrap(),
        "no drag after a cancel"
    );
}

#[test]
fn a_series_over_its_budget_for_sixty_frames_running_is_reported_once() {
    let (mut graph, chart, id) = one_line();
    let mut series = SeriesInstances::new();
    let now = Rc::new(Cell::new(0_u64));
    let clock = Rc::clone(&now);
    // Each read is 3 ticks after the one before, so each Draw takes 3.
    series.set_clock(
        Rc::new(move || {
            clock.set(clock.get() + 3);
            clock.get()
        }),
        2,
    );
    let mut frames = |series: &mut SeriesInstances, count: u32| {
        for _ in 0..count {
            series.before_frame(&mut graph, &mut Kinds, &[chart]);
            series.draw(&graph, id, &frame()).unwrap().unwrap();
            series.end_frame();
        }
        series.take_problems()
    };
    assert_eq!(frames(&mut series, FRAMES_OVER_BUDGET - 1), [], "59 frames");
    assert_eq!(
        frames(&mut series, 1),
        [SeriesProblem {
            series: id,
            kind: Problem::OverBudget { ticks: 3 },
        }],
        "the 60th"
    );
    assert_eq!(frames(&mut series, 100), [], "reported once");
    assert!(now.get() > 0, "the clock was read");
}

#[test]
fn a_draw_within_budget_starts_the_count_again() {
    let (mut graph, chart, id) = one_line();
    let mut series = SeriesInstances::new();
    let ticks = Rc::new(Cell::new(3_u64));
    let step = Rc::clone(&ticks);
    let now = Rc::new(Cell::new(0_u64));
    series.set_clock(
        Rc::new(move || {
            now.set(now.get() + step.get());
            now.get()
        }),
        2,
    );
    // Frame 58 is within budget, so frame 118 is the 60th over it in a row.
    let quick = FRAMES_OVER_BUDGET - 2;
    let mut run = |series: &mut SeriesInstances, frames: core::ops::Range<u32>| {
        for frame_number in frames {
            ticks.set(if frame_number == quick { 1 } else { 3 });
            series.before_frame(&mut graph, &mut Kinds, &[chart]);
            series.draw(&graph, id, &frame()).unwrap().unwrap();
            series.end_frame();
        }
        series.take_problems().len()
    };
    assert_eq!(
        run(&mut series, 0..118),
        0,
        "59 frames over since the quick one"
    );
    assert_eq!(run(&mut series, 118..119), 1, "the 60th");
}

#[test]
fn a_frame_counts_once_however_many_windows_draw_in_it() {
    let (mut graph, chart, id) = one_line();
    let mut series = SeriesInstances::new();
    let now = Rc::new(Cell::new(0_u64));
    let clock = Rc::clone(&now);
    series.set_clock(
        Rc::new(move || {
            clock.set(clock.get() + 3);
            clock.get()
        }),
        2,
    );
    // Two windows draw the series in each frame, each getting it ready first.
    for _ in 0..FRAMES_OVER_BUDGET - 1 {
        for _ in 0..2 {
            series.before_frame(&mut graph, &mut Kinds, &[chart]);
            series.draw(&graph, id, &frame()).unwrap().unwrap();
        }
        series.end_frame();
    }
    assert_eq!(series.take_problems(), [], "59 frames, though 118 Draws");
    // A frame in which the series didn't draw doesn't count, either way.
    series.end_frame();
    series.draw(&graph, id, &frame()).unwrap().unwrap();
    series.end_frame();
    assert_eq!(series.take_problems().len(), 1, "the 60th frame");
}

#[test]
fn a_draw_that_fails_again_is_reported_once() {
    let (mut graph, chart, id) = one_line();
    let mut series = SeriesInstances::new();
    series.before_frame(&mut graph, &mut Kinds, &[chart]);
    series.drag(id, vec![0xff]);
    // Two views draw it on two frames each, as two windows panning do.
    for _ in 0..4 {
        assert!(series.draw(&graph, id, &frame()).unwrap().is_err());
    }
    assert_eq!(series.take_problems().len(), 1, "one report");
    // The bad byte at another index fails with another message.
    series.drag(id, vec![b'a', 0xff]);
    assert!(series.draw(&graph, id, &frame()).unwrap().is_err());
    assert_eq!(series.take_problems().len(), 1, "another message");
    series.cancel_drag(id);
    series.draw(&graph, id, &frame()).unwrap().unwrap();
    series.drag(id, vec![b'a', 0xff]);
    assert!(series.draw(&graph, id, &frame()).unwrap().is_err());
    assert_eq!(
        series.take_problems().len(),
        1,
        "the same message after a Draw that worked"
    );
}

#[test]
fn a_native_series_keeps_no_rows() {
    let line = NativeSeries::new(Box::new(Line), decode);
    assert!(!line.keeps_rows(), "it reads the graph's datasets");
    assert_eq!(alloc::format!("{line:?}"), "NativeSeries { .. }");
}

#[test]
fn the_host_tells_which_series_it_runs() {
    let (mut graph, chart, _) = one_line();
    let mut series = SeriesInstances::new();
    series.before_frame(&mut graph, &mut Kinds, &[chart]);
    let text = alloc::format!("{series:?}");
    assert!(
        text.starts_with("SeriesInstances { series: {SeriesId(0): \"line\"}, budget: 0"),
        "{text}"
    );
}

#[test]
fn an_input_with_no_rows_draws_nothing() {
    let mut graph = Graph::new();
    let empty = rows(&mut graph, Vec::new()).unwrap();
    graph.step(Timestamp(0)).unwrap();
    assert_eq!(
        graph.output(empty.output(0)).map(Dataset::row_count),
        Some(0)
    );
    let (chart, ids) = chart(&mut graph, empty, &["close"]).unwrap();
    let mut series = SeriesInstances::new();
    series.before_frame(&mut graph, &mut Kinds, &[chart]);
    assert!(series.bound(ids[0]).is_some(), "bound");
    assert!(
        series.draw(&graph, ids[0], &frame()).is_none(),
        "no rows to draw"
    );
}

#[test]
fn a_removed_series_is_dropped() {
    let (mut graph, chart, id) = one_line();
    let mut series = SeriesInstances::new();
    series.before_frame(&mut graph, &mut Kinds, &[chart]);
    let version = series.version(id);
    assert!(version.is_some(), "running");
    let removed = graph.remove_series(id).unwrap();
    series.before_frame(&mut graph, &mut Kinds, &[chart]);
    assert_eq!(series.version(id), None, "dropped");
    assert!(series.draw(&graph, id, &frame()).is_none());
    let back = graph.add_series(removed).unwrap();
    series.before_frame(&mut graph, &mut Kinds, &[chart]);
    assert_ne!(
        series.version(back),
        version,
        "a new version for the new series"
    );
}

#[test]
fn versions_change_with_rows_and_settings() {
    let (mut graph, chart, id) = one_line();
    let mut series = SeriesInstances::new();
    series.before_frame(&mut graph, &mut Kinds, &[chart]);
    let first = series.version(id);
    series.before_frame(&mut graph, &mut Kinds, &[chart]);
    assert_eq!(series.version(id), first, "nothing changed");
    graph.reset_series(id);
    series.before_frame(&mut graph, &mut Kinds, &[chart]);
    let reset = series.version(id);
    assert_ne!(reset, first, "the rows came again");
    let mut half = graph.series(id).unwrap().clone();
    half.settings = b"half".to_vec();
    graph.set_series(id, half).unwrap();
    series.before_frame(&mut graph, &mut Kinds, &[chart]);
    assert_ne!(series.version(id), reset, "new settings");
}

#[test]
fn a_series_with_an_input_without_rows_draws_nothing() {
    let (mut graph, rows_node) = graph(10, false).unwrap();
    let (chart, ids) = chart(&mut graph, rows_node, &["close"]).unwrap();
    let mut series = SeriesInstances::new();
    series.before_frame(&mut graph, &mut Kinds, &[chart]);
    assert!(
        series.bound(ids[0]).is_some(),
        "bound to the declared schema"
    );
    assert!(
        series.draw(&graph, ids[0], &frame()).is_none(),
        "no rows yet"
    );
}

#[test]
fn problems_explain_themselves() {
    let cases = [
        (Problem::Draw("no".into()), "couldn't draw: no"),
        (Problem::Feed("no".into()), "couldn't feed: no"),
        (
            Problem::OverBudget { ticks: 7 },
            "drawing took over its budget 60 frames running, the last 7 ticks",
        ),
    ];
    for (problem, message) in cases {
        assert_eq!(problem.to_string(), message);
    }
}

#[test]
fn a_draw_that_fails_is_reported() {
    let (mut graph, chart, id) = one_line();
    let mut series = SeriesInstances::new();
    series.before_frame(&mut graph, &mut Kinds, &[chart]);
    // A drag's settings bind at the next frame, and a Draw before it reads them already. These
    // don't decode.
    series.drag(id, vec![0xff]);
    let drawn = series.draw(&graph, id, &frame()).unwrap();
    assert!(drawn.is_err(), "{drawn:?}");
    assert!(matches!(
        &series.take_problems()[..],
        [SeriesProblem {
            kind: Problem::Draw(_),
            ..
        }]
    ));
}

#[test]
fn a_series_bound_to_another_output_of_the_same_schema_draws_it() {
    let (mut graph, chart, id) = one_line();
    let later = rows(&mut graph, vec![40, 50, 60]).unwrap();
    graph.step(Timestamp(1)).unwrap();
    let mut series = SeriesInstances::new();
    series.before_frame(&mut graph, &mut Kinds, &[chart]);
    let before = series.draw(&graph, id, &frame()).unwrap().unwrap();
    let mut moved = graph.series(id).unwrap().clone();
    moved.inputs = vec![later.output(0)];
    graph.set_series(id, moved).unwrap();
    series.before_frame(&mut graph, &mut Kinds, &[chart]);
    let after = series.draw(&graph, id, &frame()).unwrap().unwrap();
    assert_ne!(after, before, "drawn from the other output's rows");
    assert_eq!(after.shapes.len(), 2, "three rows, two segments");
}

#[test]
fn separate_instances_never_share_versions_and_bound_with_version_requires_fit() {
    let (mut first_graph, first_chart, first_id) = one_line();
    let (mut second_graph, second_chart, second_id) = one_line();
    let mut first = SeriesInstances::new();
    let mut second = SeriesInstances::new();
    first.before_frame(&mut first_graph, &mut Kinds, &[first_chart]);
    second.before_frame(&mut second_graph, &mut Kinds, &[second_chart]);
    assert_ne!(
        first.version(first_id),
        second.version(second_id),
        "two SeriesInstances must not hand out colliding versions"
    );
    let (bound, version) = first.bound_with_version(first_id).unwrap();
    assert_eq!(bound, first.bound(first_id).unwrap(), "same Bound");
    assert_eq!(Some(version), first.version(first_id), "same version");
    assert_eq!(
        first.bound_with_version(SeriesId(99)),
        None,
        "unknown series is not bound"
    );

    let mut unfit = first_graph.series(first_id).unwrap().clone();
    unfit.settings = b"missing_column".to_vec();
    first_graph.set_series(first_id, unfit).unwrap();
    first.before_frame(&mut first_graph, &mut Kinds, &[first_chart]);
    assert_eq!(
        first.bound_with_version(first_id),
        None,
        "unfit series returns None"
    );
}

#[test]
fn installing_a_prepared_series_feeds_the_replacement_all_rows_without_rebinding() {
    let (mut graph, chart, id) = one_line();
    let mut instances = SeriesInstances::new();
    let mut old = CountingKinds::keeping_rows();
    instances.before_frame(&mut graph, &mut old, &[chart]);
    let mut next = CountingKinds::keeping_rows();
    let replacement = next.start("line").unwrap().unwrap();
    let prepared = super::PreparedSeries::bind(&graph, id, b"close", replacement).unwrap();
    prepared.install(&mut graph, &mut instances);
    instances.before_frame(&mut graph, &mut old, &[chart]);
    let log = next.log.borrow();
    assert_eq!(log.binds, ["close"]);
    assert_eq!(log.feeds.len(), 1);
    assert!(resets(&log.feeds[0]));
    assert_eq!(old.log.borrow().feeds.len(), 1);
}

#[test]
fn prepared_series_debug_shows_only_the_series_id() {
    let (graph, _, id) = one_line();
    let line = Box::new(NativeSeries::new(Box::new(Line), decode));
    let prepared = super::PreparedSeries::bind(&graph, id, b"close", line).unwrap();
    assert_eq!(
        alloc::format!("{prepared:?}"),
        alloc::format!("PreparedSeries {{ id: {id:?}, .. }}")
    );
}

#[test]
fn series_version_debug_is_opaque_and_chart_view_debug_is_deterministic() {
    let (mut first_graph, first_chart, first_id) = one_line();
    let (mut second_graph, second_chart, second_id) = one_line();
    let mut first_series = SeriesInstances::new();
    let mut second_series = SeriesInstances::new();
    first_series.before_frame(&mut first_graph, &mut Kinds, &[first_chart]);
    second_series.before_frame(&mut second_graph, &mut Kinds, &[second_chart]);
    let first_version = first_series.version(first_id).unwrap();
    let second_version = second_series.version(second_id).unwrap();
    assert_ne!(first_version, second_version);
    assert_eq!(alloc::format!("{first_version:?}"), "SeriesVersion(..)");
    assert_eq!(alloc::format!("{second_version:?}"), "SeriesVersion(..)");

    let chart_state = achart_view::Chart {
        range: ChartRange::All,
        panes: achart_view::PaneLayout::default(),
        link: None,
    };
    let size = crate::Size::new(280, 120);
    let mut first_view = crate::ChartView::new();
    let mut second_view = crate::ChartView::new();
    first_view
        .draw(
            &first_graph,
            &mut first_series,
            (first_chart, &chart_state),
            size,
        )
        .unwrap();
    second_view
        .draw(
            &second_graph,
            &mut second_series,
            (second_chart, &chart_state),
            size,
        )
        .unwrap();
    let first_debug = alloc::format!("{first_view:?}");
    let second_debug = alloc::format!("{second_view:?}");
    assert!(
        first_debug.contains("SeriesVersion(..)"),
        "kept series versions use opaque Debug: {first_debug}"
    );
    assert!(
        first_debug.contains("OutputVersion(..)"),
        "kept output versions use opaque Debug: {first_debug}"
    );
    assert_eq!(
        first_debug, second_debug,
        "ChartView Debug must not expose process-wide version counters"
    );
}

/// Starts `line` only while `enabled` is true, to model unloading and reloading a series kind.
struct ToggleKinds {
    enabled: bool,
    inner: CountingKinds,
}

impl SeriesKinds for ToggleKinds {
    fn start(&mut self, kind: &str) -> Option<Result<Box<dyn SeriesInstance>, String>> {
        if kind == "line" && !self.enabled {
            return None;
        }
        self.inner.start(kind)
    }
}

#[test]
fn drop_kind_drops_only_that_kind_and_restarts_on_next_frame() {
    let (mut g, chart_id, line_id) = one_line();
    let mut other = g.series(line_id).unwrap().clone();
    other.kind = "other".into();
    let other_id = g.add_series(other).unwrap();
    let mut series = SeriesInstances::new();
    let mut kinds = ToggleKinds {
        enabled: true,
        inner: CountingKinds::keeping_rows(),
    };
    series.before_frame(&mut g, &mut kinds, &[chart_id]);
    assert_eq!(kinds.inner.binds(), 1, "line bound once");
    assert_eq!(
        series.take_problems(),
        vec![SeriesProblem {
            series: other_id,
            kind: Problem::UnknownKind("other".into()),
        }]
    );

    series.drop_kind("unrelated");
    series.before_frame(&mut g, &mut kinds, &[chart_id]);
    assert_eq!(kinds.inner.binds(), 1, "unrelated drop keeps line");

    kinds.enabled = false;
    series.drop_kind("line");
    assert_eq!(series.bound(line_id), None, "dropped immediately");
    series.before_frame(&mut g, &mut kinds, &[chart_id]);
    assert_eq!(
        series.take_problems(),
        vec![SeriesProblem {
            series: line_id,
            kind: Problem::UnknownKind("line".into()),
        }]
    );

    kinds.enabled = true;
    series.drop_kind("line");
    series.before_frame(&mut g, &mut kinds, &[chart_id]);
    assert_eq!(kinds.inner.binds(), 2, "restarted and rebound");
    assert!(series.bound(line_id).is_some(), "bound again");
    assert!(series.take_problems().is_empty(), "no new problems");
}
