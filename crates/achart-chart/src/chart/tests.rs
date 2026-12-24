use achart_core::{
    Change, ChartId, ChartState, Column, ColumnMeta, ColumnValues, Context, Dataset, Graph,
    Input as NodeInput, Node, NodeDescription, NodeError, Placement, Precision, Schema, Series,
    SeriesId, Timestamp, Validity, WindowId,
};
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, TouchEvent,
    TouchPhase, WheelDelta,
};
use achart_draw::text::{Measure, Metrics, Run};
use achart_draw::theme::{ColorToken, FontToken, Layer, LengthToken, Theme, Value, WeightToken};
use achart_draw::{Command, Paint, Point, Rect, Weight};
use achart_series::{Bound, Drawn, LegendValue};
use achart_view::{
    Area, AxisFit, AxisMargins, AxisScale, AxisSide, ChangeDirection, ChangeSince, Chart,
    ChartRange, FitColumn, Frame, Hit, Locale, LogScale, Pane, PaneLayout, Readout, Session, Span,
    Target, Viewport, YAxis, YRange, ZoneOffsets,
};
use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::{ChartView, MARGIN};
use crate::series::tests::CountingKinds;
use crate::testing::{
    AXIS, PANE, chart, graph, key, leaves, line, pointer, range, rows, touch, wheel, wheel_by,
};
use crate::{
    ChartError, LastValues, LegendTitle, SeriesInstance, SeriesInstances, SeriesKinds, Size,
};

mod crosshair_marks;
mod grid;
mod last_values;
mod latest;
mod legend_room;

/// A window 280 pixels wide, so the plot spans pixels 24 to 224, with the right axis' labels
/// beside it: 200 pixels for the 90 ns from the first row to the last. It is 148 pixels tall,
/// so the plot runs from 24 to 124.
const SIZE: Size = Size::new(280, 148);

/// A view with the layout's chart it draws and the series it runs, as a host holds them.
struct ShownChart {
    view: ChartView,
    /// The graph's chart it shows.
    id: ChartId,
    chart: Chart,
    series: SeriesInstances,
    kinds: CountingKinds,
    /// The range of times it showed after the last input, for [`moved_range`](Self::moved_range).
    moved_to: Option<Viewport>,
}

/// A view that draws no last values.
fn without_last_values() -> ChartView {
    let mut view = ChartView::new();
    view.set_last_values(LastValues {
        line: false,
        tags: false,
    });
    view
}

impl ShownChart {
    /// A view of the graph's chart `chart` that shows every row. It draws no last values, whose
    /// texts would count as the axes' or the legends'; the tests of them turn them on.
    fn new(chart: ChartId) -> Self {
        Self::with_panes(chart, PaneLayout::default())
    }

    fn with_panes(chart: ChartId, panes: PaneLayout) -> Self {
        Self {
            view: without_last_values(),
            id: chart,
            chart: Chart {
                range: ChartRange::All,
                panes,
                link: None,
            },
            series: SeriesInstances::new(),
            kinds: CountingKinds::default(),
            moved_to: None,
        }
    }

    /// The range the last input left, or `None` if the chart shows every row. Rows that came in
    /// since don't change it; [`shown`](Self::shown) gives the range now.
    fn moved_range(&self) -> Option<Viewport> {
        match self.chart.range {
            ChartRange::All => None,
            ChartRange::Fixed(viewport) => Some(viewport),
            ChartRange::Latest(_) => self.moved_to,
        }
    }

    /// The range of times it shows in a window of [`SIZE`].
    fn shown(&self, graph: &Graph) -> Option<Viewport> {
        self.view
            .viewport(graph, (self.id, &self.chart), SIZE.area())
    }

    fn input(&mut self, graph: &Graph, input: &Input, size: Size) -> Result<bool, ChartError> {
        let changed = self
            .view
            .input(graph, (self.id, &mut self.chart), input, size)?;
        self.moved_to = self
            .view
            .viewport(graph, (self.id, &self.chart), size.area());
        Ok(changed)
    }

    /// Gets the series ready and draws, as a host does each frame.
    fn draw(&mut self, graph: &mut Graph, size: Size) -> Result<Vec<Command>, ChartError> {
        let charts = [self.id];
        self.series.before_frame(graph, &mut self.kinds, &charts);
        self.view
            .draw(graph, &mut self.series, (self.id, &self.chart), size)
    }

    fn draw_in(&mut self, graph: &mut Graph, area: Area) -> Result<Vec<Command>, ChartError> {
        let charts = [self.id];
        self.series.before_frame(graph, &mut self.kinds, &charts);
        self.view
            .draw_in(graph, &mut self.series, (self.id, &self.chart), area)
    }

    fn draw_measured(
        &mut self,
        graph: &mut Graph,
        size: Size,
        theme: &Theme,
        measure: &dyn Measure,
    ) -> Result<Vec<Command>, ChartError> {
        let charts = [self.id];
        self.series.before_frame(graph, &mut self.kinds, &charts);
        self.view.draw_measured(
            (graph, &mut self.series),
            (self.id, &self.chart),
            size,
            (theme, measure),
        )
    }

    /// How many Draws the series made.
    fn draws(&self) -> usize {
        self.kinds.draws()
    }
}

/// A graph of `count` rows and a chart showing a line of each of `columns`.
fn shown(count: i32, columns: &[&str]) -> (Graph, ShownChart, Vec<SeriesId>) {
    let (mut graph, rows) = graph(count, true).unwrap();
    let (chart, series) = chart(&mut graph, rows, columns).unwrap();
    (graph, ShownChart::new(chart), series)
}

/// A graph of ten rows and a chart with a line of their `close`.
fn one_chart() -> (Graph, ChartId) {
    let (mut graph, rows) = graph(10, true).unwrap();
    let (chart, _) = chart(&mut graph, rows, &["close"]).unwrap();
    (graph, chart)
}

/// The legends' lines: the text that isn't an axis label.
fn legend(commands: &[Command]) -> Vec<&str> {
    texts(commands)
        .filter(|&(_, color, _)| color != super::LABEL_COLOR)
        .map(|(content, _, _)| content)
        .collect()
}

/// The axes' labels.
fn labels(commands: &[Command]) -> Vec<&str> {
    texts(commands)
        .filter(|&(_, color, _)| color == super::LABEL_COLOR)
        .map(|(content, _, _)| content)
        .collect()
}

/// Each text of `commands`, with its colour and where it starts.
fn texts(commands: &[Command]) -> impl Iterator<Item = (&str, Paint, Point)> {
    commands.iter().filter_map(|command| {
        if let Command::Text {
            content,
            color,
            origin,
            ..
        } = command
        {
            Some((content.as_str(), *color, *origin))
        } else {
            None
        }
    })
}

/// The points of each line drawn.
fn lines(commands: &[Command]) -> Vec<&Vec<Point>> {
    leaves(commands)
        .into_iter()
        .filter_map(|command| {
            if let Command::Polyline { points, .. } = command {
                Some(points)
            } else {
                None
            }
        })
        .collect()
}

/// The clips around series, each with its rectangle and how many commands it holds.
fn clips(commands: &[Command]) -> Vec<(Rect, usize)> {
    commands
        .iter()
        .filter_map(|command| {
            let Command::Clip {
                rect,
                commands,
                offset,
            } = command
            else {
                return None;
            };
            assert_eq!(
                *offset,
                Point::new(0.0, 0.0),
                "a clip doesn't move a series"
            );
            Some((*rect, commands.len()))
        })
        .collect()
}

/// The crosshair's lines, if it is drawn.
fn crosshair(commands: &[Command]) -> Option<&Vec<[Point; 2]>> {
    commands.iter().find_map(|command| {
        if let Command::Segments { stroke, segments } = command
            && *stroke == super::crosshair_marks::CROSSHAIR_STROKE
        {
            Some(segments)
        } else {
            None
        }
    })
}

/// Puts the chart's one axis on the fixed range from `low` to `high`.
fn fix_axis(chart: &mut Chart, low: f64, high: f64) {
    let axis = *chart.panes.axis(AXIS).unwrap();
    let y = YRange::Fixed(Span::new(low, high));
    chart.panes.set_axis(YAxis { y, ..axis }).unwrap();
}

#[test]
fn each_series_is_clipped_to_its_pane() {
    let (mut graph, mut chart, _) = shown(10, &["close", "half"]);
    // A chart 280 by 148 pixels whose top-left corner is at (100, 50).
    let area = Area {
        x: Span::new(100.0, 380.0),
        y: Span::new(50.0, 198.0),
    };
    let commands = chart.draw_in(&mut graph, area).unwrap();
    let pane = Rect {
        x: 124.0,
        y: 74.0,
        width: 200.0,
        height: 100.0,
    };
    assert_eq!(
        clips(&commands),
        [(pane, 1), (pane, 1)],
        "a clip around each series, inside the margins and the axis of the chart's area"
    );
}

/// A graph of ten rows and a chart of two panes, with a line of `close` in the upper one and
/// of `half` in the lower one, drawn in [`SIZE`].
fn two_panes() -> Vec<Command> {
    two_panes_with_legend_at(None)
}

/// As [`two_panes`], with the legend moved to `origin`.
fn two_panes_with_legend_at(origin: Option<Point>) -> Vec<Command> {
    let (mut graph, rows) = graph(10, true).unwrap();
    let mut panes = PaneLayout::default();
    let (lower, lower_axis) = panes.add_pane(1, 1.0).unwrap();
    let (chart_id, _) = chart(&mut graph, rows, &["close"]).unwrap();
    let mut half = line(rows, "half", chart_id);
    half.placements = vec![Placement {
        chart: chart_id,
        pane: lower,
        axis: lower_axis,
    }];
    graph.add_series(half).unwrap();
    let mut chart = ShownChart::with_panes(chart_id, panes);
    chart.view.set_legend_origin(origin);
    chart.draw(&mut graph, SIZE).unwrap()
}

/// Where each legend line of `commands` starts.
fn legend_corners(commands: &[Command]) -> Vec<Point> {
    texts(commands)
        .filter(|&(_, color, _)| color != super::LABEL_COLOR)
        .map(|(_, _, origin)| origin)
        .collect()
}

#[test]
fn each_pane_fits_its_own_axis() {
    let commands = two_panes();
    let upper = Rect {
        x: 24.0,
        y: 24.0,
        width: 200.0,
        height: 50.0,
    };
    let lower_rect = Rect { y: 74.0, ..upper };
    assert_eq!(
        clips(&commands),
        [(upper, 1), (lower_rect, 1)],
        "a clip per pane"
    );
    let lines = lines(&commands);
    assert_eq!(
        (lines[0].first(), lines[0].last()),
        (
            Some(&Point::new(24.0, 74.0)),
            Some(&Point::new(224.0, 24.0))
        ),
        "close fills the upper pane, from 1 to 10"
    );
    assert_eq!(
        (lines[1].first(), lines[1].last()),
        (
            Some(&Point::new(24.0, 124.0)),
            Some(&Point::new(224.0, 74.0))
        ),
        "half fills the lower pane, from 0.5 to 5"
    );
    assert!(
        commands.iter().any(|command| matches!(
            command,
            Command::Segments { segments, .. }
                if *segments == vec![[Point::new(0.0, 74.0), Point::new(280.0, 74.0)]]
        )),
        "a line between the panes, across the value labels too"
    );
}

#[test]
fn each_pane_has_a_legend_at_its_corner() {
    let commands = two_panes();
    assert_eq!(
        legend(&commands),
        ["close 10", "half 5"],
        "a legend in each pane"
    );
    assert_eq!(
        legend_corners(&commands),
        [Point::new(28.0, 37.0), Point::new(28.0, 87.0)],
        "at each pane's top-left corner"
    );
}

#[test]
fn a_moved_legend_starts_at_its_origin_and_only_the_top_pane_moves_down() {
    // The chart's area starts at the window's corner; its plot 24 pixels in.
    let moved = two_panes_with_legend_at(Some(Point::new(16.0, 40.0)));
    assert_eq!(
        legend_corners(&moved),
        [Point::new(16.0, 53.0), Point::new(16.0, 87.0)],
        "every pane's legend starts at x; only the top pane's moves to y"
    );
    let default = two_panes_with_legend_at(Some(Point::new(28.0, 24.0)));
    assert_eq!(
        legend_corners(&default),
        legend_corners(&two_panes()),
        "the chart's own place is 4 pixels into the plot, at its top"
    );
}

#[test]
fn setting_the_legend_origin_reports_a_change() {
    let mut view = ChartView::new();
    assert_eq!(view.legend_origin(), None, "the chart places it by default");
    let origin = Some(Point::new(16.0, 40.0));
    assert!(view.set_legend_origin(origin), "moving it is a change");
    assert!(!view.set_legend_origin(origin), "the same origin is not");
    assert_eq!(view.legend_origin(), origin);
    assert!(view.set_legend_origin(None), "putting it back is a change");
}

#[test]
fn a_chart_without_data_draws_the_legends_alone() {
    let (mut graph, rows) = graph(10, false).unwrap();
    let (chart_id, _) = chart(&mut graph, rows, &["close"]).unwrap();
    let mut chart = ShownChart::new(chart_id);
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(
        commands.len(),
        2,
        "the background and the legend: {commands:?}"
    );
    assert_eq!(legend(&commands), ["close —"], "no value yet");
}

#[test]
fn a_chart_draws_each_series_and_their_last_values() {
    let (mut graph, mut chart, _) = shown(10, &["close", "half"]);
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    let lines = lines(&commands);
    assert_eq!(lines.len(), 2, "one line a series");
    // Every row shows: the first at the left of the plot and the last at the right. The axis
    // fits both series, from the lowest half (0.5) at the bottom to the highest close (10) at
    // the top.
    assert_eq!(
        lines[0].first(),
        Some(&Point::new(24.0, 124.0 - 100.0 * 0.5 / 9.5)),
        "close's first row"
    );
    assert_eq!(
        lines[0].last(),
        Some(&Point::new(224.0, 24.0)),
        "close's last row"
    );
    assert_eq!(
        lines[1].first(),
        Some(&Point::new(24.0, 124.0)),
        "half's first row"
    );
    assert_eq!(legend(&commands), ["close 10", "half 5"], "the last values");
    let labels = labels(&commands);
    assert!(
        labels.contains(&"10"),
        "the axis labels the values: {labels:?}"
    );
}

#[test]
fn a_window_too_small_for_the_margins_gets_the_legend_alone() {
    let (mut graph, mut chart, _) = shown(10, &["close"]);
    for size in [Size::new(80, 148), Size::new(280, 48)] {
        let commands = chart.draw(&mut graph, size).unwrap();
        assert_eq!(commands.len(), 2, "{size:?}: {commands:?}");
    }
    assert!(
        (MARGIN - 24.0).abs() < f64::EPSILON && (super::AXIS_WIDTH - 56.0).abs() < f64::EPSILON,
        "the margins the sizes above are made for"
    );
}

#[test]
fn the_wheel_zooms_around_the_pointer() {
    let (graph, chart_id) = one_chart();
    let mut chart = ShownChart::new(chart_id);
    assert_eq!(chart.moved_range(), None, "every row shows at first");
    // Pixel 124 is the middle of the plot, at 45 ns.
    assert!(
        chart.input(&graph, &wheel(1.0, 124.0), SIZE).unwrap(),
        "zoomed in"
    );
    assert_eq!(
        range(chart.moved_range()),
        Some((9, 81)),
        "a range 1.25 times narrower"
    );
    assert!(
        chart.input(&graph, &wheel(-1.0, 124.0), SIZE).unwrap(),
        "zoomed out"
    );
    assert_eq!(
        range(chart.moved_range()),
        Some((0, 90)),
        "back to every row"
    );
    // At the left edge, the first row stays where it is.
    assert!(
        chart.input(&graph, &wheel(-1.0, 24.0), SIZE).unwrap(),
        "zoomed out"
    );
    assert_eq!(
        range(chart.moved_range()),
        Some((0, 113)),
        "wider to the right: 112.5 ns, rounded"
    );
    assert!(
        !chart.input(&graph, &wheel(0.0, 24.0), SIZE).unwrap(),
        "no scroll"
    );
}

#[test]
fn a_touchpad_zooms_by_how_far_it_scrolls() {
    let (graph, chart_id) = one_chart();
    let pixels = |y| wheel_by(WheelDelta::Pixels { x: 0.0, y }, 124.0);
    let mut chart = ShownChart::new(chart_id);
    assert!(
        chart.input(&graph, &pixels(100.0), SIZE).unwrap(),
        "zoomed in"
    );
    assert_eq!(
        range(chart.moved_range()),
        Some((9, 81)),
        "100 pixels zoom as far as a notch"
    );
    let mut chart = ShownChart::new(chart_id);
    assert!(
        chart.input(&graph, &pixels(10.0), SIZE).unwrap(),
        "zoomed in"
    );
    assert_eq!(
        range(chart.moved_range()),
        Some((1, 89)),
        "10 pixels zoom a tenth as far: 1.025 times narrower"
    );
    for y in [f32::NAN, f32::INFINITY] {
        assert!(!chart.input(&graph, &pixels(y), SIZE).unwrap(), "{y}");
    }
    assert_eq!(range(chart.moved_range()), Some((1, 89)), "unchanged");
}

#[test]
fn dragging_pans_and_home_shows_every_row_again() {
    let (graph, chart_id) = one_chart();
    let mut chart = ShownChart::new(chart_id);
    let pressed = pointer(PointerAction::Pressed(Button::Primary), 124.0, 50.0);
    assert!(
        !chart.input(&graph, &pressed, SIZE).unwrap(),
        "a press draws nothing new"
    );
    // 200 pixels are 90 ns, so 20 pixels to the right is 9 ns earlier.
    let moved = pointer(PointerAction::Moved, 144.0, 50.0);
    assert!(chart.input(&graph, &moved, SIZE).unwrap(), "a drag");
    assert_eq!(range(chart.moved_range()), Some((-9, 81)), "panned earlier");
    let released = pointer(PointerAction::Released(Button::Primary), 144.0, 50.0);
    assert!(!chart.input(&graph, &released, SIZE).unwrap(), "a release");
    let moved = pointer(PointerAction::Moved, 184.0, 50.0);
    assert!(
        chart.input(&graph, &moved, SIZE).unwrap(),
        "the crosshair moved"
    );
    assert_eq!(
        range(chart.moved_range()),
        Some((-9, 81)),
        "no pan without the button"
    );

    let secondary = pointer(PointerAction::Pressed(Button::Secondary), 124.0, 50.0);
    assert!(
        !chart.input(&graph, &secondary, SIZE).unwrap(),
        "another button"
    );
    let moved = pointer(PointerAction::Moved, 24.0, 50.0);
    chart.input(&graph, &moved, SIZE).unwrap();
    assert_eq!(
        range(chart.moved_range()),
        Some((-9, 81)),
        "only the primary button drags"
    );

    let released_home = key(Key::Named(NamedKey::Home), KeyState::Released);
    assert!(
        !chart.input(&graph, &released_home, SIZE).unwrap(),
        "a release of Home"
    );
    let other = key(Key::Named(NamedKey::End), KeyState::Pressed);
    assert!(!chart.input(&graph, &other, SIZE).unwrap(), "another key");
    assert!(chart.moved_range().is_some(), "still panned");
    let home = key(Key::Named(NamedKey::Home), KeyState::Pressed);
    assert!(chart.input(&graph, &home, SIZE).unwrap(), "Home");
    assert_eq!(chart.moved_range(), None, "every row again");
}

#[test]
fn leaving_the_window_ends_a_drag() {
    let (graph, chart_id) = one_chart();
    let mut chart = ShownChart::new(chart_id);
    let pressed = pointer(PointerAction::Pressed(Button::Primary), 124.0, 50.0);
    chart.input(&graph, &pressed, SIZE).unwrap();
    assert!(
        chart
            .input(&graph, &pointer(PointerAction::Left, 0.0, 0.0), SIZE)
            .unwrap(),
        "left"
    );
    chart
        .input(&graph, &pointer(PointerAction::Moved, 144.0, 50.0), SIZE)
        .unwrap();
    assert_eq!(chart.moved_range(), None, "no drag after the pointer left");
}

#[test]
fn the_crosshair_follows_the_pointer_and_the_legend_reads_its_row() {
    let (mut graph, mut chart, _) = shown(10, &["close", "half"]);
    // Pixel 70 is at 20.7 ns, nearest the row at 20 ns, pixel 68.4.
    chart
        .input(&graph, &pointer(PointerAction::Moved, 70.0, 60.0), SIZE)
        .unwrap();
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    let at = 24.0 + 200.0 * 20.0 / 90.0;
    assert_eq!(
        crosshair(&commands),
        Some(&vec![
            [Point::new(at, 24.0), Point::new(at, 124.0)],
            [Point::new(24.0, 60.0), Point::new(224.0, 60.0)],
        ]),
        "a line on the row and one through the pointer"
    );
    assert_eq!(
        legend(&commands),
        ["close 3", "half 1.5"],
        "the row's values"
    );

    chart
        .input(&graph, &pointer(PointerAction::Left, 0.0, 0.0), SIZE)
        .unwrap();
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(
        crosshair(&commands),
        None,
        "no crosshair once the pointer left"
    );
    assert_eq!(
        legend(&commands),
        ["close 10", "half 5"],
        "the last values again"
    );
}

impl ShownChart {
    /// The corner readout's value, drawn in a window of `size`.
    fn readout(&self, graph: &Graph, size: Size) -> Option<String> {
        self.full_readout(graph, size).map(|readout| readout.value)
    }

    /// The corner readout, drawn in a window of `size`.
    fn full_readout(&self, graph: &Graph, size: Size) -> Option<Readout> {
        self.view
            .readout((graph, &self.series), (self.id, &self.chart), size.area())
            .unwrap()
    }
}

#[test]
fn the_readout_is_the_first_series_value_at_the_crosshair_or_the_last_row() {
    let (mut lines, mut shown_chart, _) = shown(10, &["close", "half"]);
    assert_eq!(
        shown_chart.readout(&lines, SIZE),
        None,
        "the series bound nothing yet"
    );
    shown_chart.draw(&mut lines, SIZE).unwrap();
    assert_eq!(shown_chart.readout(&lines, SIZE).as_deref(), Some("10"));
    shown_chart
        .input(&lines, &pointer(PointerAction::Moved, 70.0, 60.0), SIZE)
        .unwrap();
    assert_eq!(
        shown_chart.readout(&lines, SIZE).as_deref(),
        Some("3"),
        "the crosshair's row"
    );
    let (mut empty_graph, rows) = graph(10, false).unwrap();
    let (chart_id, _) = chart(&mut empty_graph, rows, &["close"]).unwrap();
    let mut empty = ShownChart::new(chart_id);
    empty.draw(&mut empty_graph, SIZE).unwrap();
    assert_eq!(
        empty.full_readout(&empty_graph, SIZE),
        Some(Readout {
            value: "—".into(),
            change: None
        }),
        "no value yet, and no change"
    );
}

#[test]
fn the_readout_of_bars_shows_the_close_and_the_change_between_closes() {
    // The first bar opens at 10 and closes at 11, the second opens at 100 and closes at 103.
    let mut bars = ohlc_harness();
    bars.draw(SIZE);
    let readout = bars
        .view
        .readout(
            (&bars.graph, &bars.series),
            (bars.id, &bars.chart),
            SIZE.area(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(readout.value, "103", "the last close");
    let change = readout.change.unwrap();
    assert_eq!(change.amount, "+92", "from the close before");
    assert_eq!(change.percent.as_deref(), Some("+836.36%"), "92 of 11");
}

#[test]
fn the_readout_changes_since_the_row_before_the_one_it_shows() {
    let (mut lines, mut shown_chart, _) = shown(10, &["close", "half"]);
    shown_chart.draw(&mut lines, SIZE).unwrap();
    let change = |shown_chart: &ShownChart, lines: &Graph| {
        let change = shown_chart
            .full_readout(lines, SIZE)
            .unwrap()
            .change
            .unwrap();
        (change.amount, change.percent, change.direction)
    };
    assert_eq!(
        change(&shown_chart, &lines),
        ("+1".into(), Some("+11.11%".into()), ChangeDirection::Up),
        "10 after 9"
    );
    shown_chart
        .input(&lines, &pointer(PointerAction::Moved, 70.0, 60.0), SIZE)
        .unwrap();
    assert_eq!(
        change(&shown_chart, &lines),
        ("+1".into(), Some("+50.00%".into()), ChangeDirection::Up),
        "3 after 2, at the crosshair's row"
    );
}

#[test]
fn the_crosshair_hides_over_the_margins() {
    let (mut graph, mut chart, _) = shown(10, &["close"]);
    // Left of the plot, over the axis' labels, in the top margin and in the bottom one.
    for (x, y) in [(10.0, 60.0), (240.0, 60.0), (70.0, 17.0), (70.0, 130.0)] {
        chart
            .input(&graph, &pointer(PointerAction::Moved, x, y), SIZE)
            .unwrap();
        let commands = chart.draw(&mut graph, SIZE).unwrap();
        assert_eq!(crosshair(&commands), None, "no crosshair at ({x}, {y})");
        assert_eq!(
            legend(&commands),
            ["close 10"],
            "the last value at ({x}, {y})"
        );
    }
}

#[test]
fn the_crosshair_shows_on_the_edges_of_the_plot() {
    let (mut graph, mut chart, _) = shown(10, &["close"]);
    // The plot runs from the top margin to the bottom one, and from the left margin to the
    // axis, all edges included.
    for (x, y) in [(70.0, 24.0), (70.0, 124.0), (24.0, 60.0), (224.0, 60.0)] {
        chart
            .input(&graph, &pointer(PointerAction::Moved, x, y), SIZE)
            .unwrap();
        let commands = chart.draw(&mut graph, SIZE).unwrap();
        assert!(crosshair(&commands).is_some(), "a crosshair at ({x}, {y})");
    }
}

#[test]
fn the_crosshair_snaps_to_the_series_the_app_picks() {
    let mut graph = Graph::new();
    let every_ten = rows(&mut graph, (0..10).map(|row| row * 10).collect()).unwrap();
    let every_thirty = rows(&mut graph, vec![0, 30, 60, 90]).unwrap();
    graph.step(Timestamp(0)).unwrap();
    let (chart_id, ids) = chart(&mut graph, every_ten, &["close"]).unwrap();
    let thirties = graph
        .add_series(line(every_thirty, "half", chart_id))
        .unwrap();
    let mut chart = ShownChart::new(chart_id);
    // Pixel 70 is at 20.7 ns.
    chart
        .input(&graph, &pointer(PointerAction::Moved, 70.0, 60.0), SIZE)
        .unwrap();
    let line_at = |commands: &[Command]| crosshair(commands).map(|lines| lines[0][0].x);
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(
        line_at(&commands),
        Some(24.0 + 200.0 * 20.0 / 90.0),
        "the first series of the top pane: the row at 20 ns"
    );
    assert_eq!(
        legend(&commands),
        ["close 3", "half 0.5"],
        "the other as of 20 ns"
    );
    assert!(chart.view.snap_to(Some(thirties)), "picked");
    assert!(!chart.view.snap_to(Some(thirties)), "picked already");
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(
        line_at(&commands),
        Some(24.0 + 200.0 * 30.0 / 90.0),
        "the row of the picked series nearest 20.7 ns: 30 ns"
    );
    assert_eq!(
        legend(&commands),
        ["close 4", "half 1"],
        "the first as of 30 ns"
    );
    // A series not on the chart snaps as no pick does: to the first series of the top pane.
    chart.view.snap_to(Some(SeriesId(99)));
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(
        line_at(&commands),
        Some(24.0 + 200.0 * 20.0 / 90.0),
        "the first series' row at 20 ns"
    );
    assert_eq!(ids.len(), 1);
}

#[test]
fn a_chart_in_part_of_a_window_draws_there() {
    let (mut graph, mut chart, _) = shown(10, &["close"]);
    let area = |left: f64, right: f64| Area {
        x: Span::new(left, right),
        y: Span::new(10.0, 158.0),
    };
    let commands = chart.draw_in(&mut graph, area(280.0, 560.0)).unwrap();
    let Some(Command::Text { origin, .. }) = commands.last() else {
        panic!("no legend: {commands:?}");
    };
    assert_eq!(
        *origin,
        Point::new(308.0, 47.0),
        "the legend's corner moved with the chart"
    );
    assert_eq!(
        commands.first(),
        Some(&Command::FillRects {
            color: Paint::Token(ColorToken::Background),
            rects: vec![Rect {
                x: 280.0,
                y: 10.0,
                width: 280.0,
                height: 148.0,
            }],
        }),
        "the background fills the chart's area first"
    );
    let narrow = chart.draw_in(&mut graph, area(280.0, 360.0)).unwrap();
    assert_eq!(narrow.len(), 2, "too narrow for the margins: {narrow:?}");
    let short = Area {
        x: Span::new(0.0, 280.0),
        y: Span::new(100.0, 140.0),
    };
    let short = chart.draw_in(&mut graph, short).unwrap();
    assert_eq!(short.len(), 2, "too short for the margins: {short:?}");
}

#[test]
fn a_view_panned_past_the_data_draws_no_lines_and_can_come_back() {
    let (mut graph, mut chart, _) = shown(10, &["close"]);
    chart
        .input(
            &graph,
            &pointer(PointerAction::Pressed(Button::Primary), 224.0, 50.0),
            SIZE,
        )
        .unwrap();
    chart
        .input(&graph, &pointer(PointerAction::Moved, 24.0, 50.0), SIZE)
        .unwrap();
    assert_eq!(
        range(chart.moved_range()),
        Some((90, 180)),
        "the last row at the left edge"
    );
    chart
        .input(&graph, &pointer(PointerAction::Moved, 0.0, 50.0), SIZE)
        .unwrap();
    assert_eq!(
        range(chart.moved_range()),
        Some((101, 191)),
        "past the last row"
    );
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert!(lines(&commands).is_empty(), "no lines: {commands:?}");
    assert_eq!(legend(&commands), ["close 10"], "the legend stays");
    chart
        .input(&graph, &pointer(PointerAction::Moved, 224.0, 50.0), SIZE)
        .unwrap();
    assert_eq!(range(chart.moved_range()), Some((0, 90)), "dragged back");
}

/// A source of two rows whose `close` is the lowest and the highest finite `f64`.
#[derive(Debug)]
struct Extremes;

impl Extremes {
    fn dataset() -> Dataset {
        Dataset::new(
            vec![
                Column::new(
                    "time",
                    ColumnValues::Timestamp(vec![Timestamp(0), Timestamp(10)]),
                ),
                Column::new("close", ColumnValues::F64(vec![f64::MIN, f64::MAX])),
            ],
            Some("time"),
        )
        .unwrap()
    }
}

impl Node for Extremes {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Self::dataset().schema()]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[NodeInput<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![vec![Change::Reset(Self::dataset())]])
    }
}

#[test]
fn values_too_far_apart_to_scale_draw_the_legend_alone() {
    let mut graph = Graph::new();
    let description = NodeDescription {
        kind: "extremes".into(),
        settings: Vec::new(),
        settings_version: 1,
    };
    let node = graph.add_node(Box::new(Extremes), description);
    graph.step(Timestamp(0)).unwrap();
    let (chart_id, _) = chart(&mut graph, node, &["close"]).unwrap();
    let mut chart = ShownChart::new(chart_id);
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert!(lines(&commands).is_empty(), "no line: {commands:?}");
    assert_eq!(chart.draws(), 0, "the series wasn't asked to draw");
    // Only time labels: the epoch's year, then times of day.
    assert!(
        labels(&commands)
            .iter()
            .all(|label| *label == "1970" || label.contains(':')),
        "no value labels: {commands:?}"
    );
}

/// Panes whose one axis is on a log scale.
fn log_panes() -> PaneLayout {
    let mut panes = PaneLayout::default();
    panes.set_axis_scale(AXIS, AxisScale::Log).unwrap();
    panes
}

/// The pixel of `value` on a log axis of the rows' `close`, 1 to 10 across the plot's 100
/// pixels from 124 up to 24.
#[expect(
    clippy::cast_possible_truncation,
    reason = "pixel positions fit an f32 to well under a pixel"
)]
fn log_pixel(value: f64) -> f32 {
    let scale = LogScale::new(Span::new(1.0, 10.0), Span::new(124.0, 24.0)).unwrap();
    scale.pixel_of(value) as f32
}

#[test]
fn a_log_axis_draws_its_series_and_labels_by_ratio() {
    let (mut graph, rows) = graph(10, true).unwrap();
    let (chart_id, _) = chart(&mut graph, rows, &["close"]).unwrap();
    let mut chart = ShownChart::with_panes(chart_id, log_panes());
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    let lines = lines(&commands);
    let expected: Vec<Point> = (0..10_u16)
        .map(|row| {
            let x = 24.0 + 200.0 * f32::from(row) / 9.0;
            Point::new(x, log_pixel(f64::from(row + 1)))
        })
        .collect();
    assert_eq!(lines.len(), 1, "{commands:?}");
    for (found, wanted) in lines[0].iter().zip(&expected) {
        assert!(
            (found.x - wanted.x).abs() < 1e-3 && (found.y - wanted.y).abs() < 1e-3,
            "{found:?} isn't {wanted:?}"
        );
    }
    assert_eq!(lines[0].len(), expected.len(), "a point for every row");
    // log10(2) is 0.30103, so close 2 sits 30.103 pixels above close 1.
    assert!((lines[0][1].y - 93.897).abs() < 1e-3, "{:?}", lines[0][1]);
    // Room for two labels: the decade's ends, each 4 pixels under its tick.
    assert_eq!(
        placed_labels(&commands)
            .into_iter()
            .filter(|&(_, origin)| (origin.x - 230.0).abs() < 1e-3)
            .collect::<Vec<_>>(),
        [
            ("1", Point::new(230.0, 128.0)),
            ("10", Point::new(230.0, 28.0))
        ],
        "the log axis' labels"
    );
}

#[test]
fn the_pointer_hits_a_series_where_the_log_axis_draws_it() {
    let (mut graph, rows) = graph(10, true).unwrap();
    let (chart_id, ids) = chart(&mut graph, rows, &["close"]).unwrap();
    let mut chart = ShownChart::with_panes(chart_id, log_panes());
    chart.draw(&mut graph, SIZE).unwrap();
    // Halfway along the segment from the row at 10 ns, close 2, to the one at 20 ns, close 3.
    let x: f32 = 24.0 + 200.0 * 15.0 / 90.0;
    let on_log = f32::midpoint(log_pixel(2.0), log_pixel(3.0));
    let on_linear: f32 = 124.0 - 100.0 * 1.5 / 9.0;
    chart
        .input(&graph, &pointer(PointerAction::Moved, x, on_linear), SIZE)
        .unwrap();
    assert_eq!(
        chart.view.hovered(),
        None,
        "nothing where a linear axis would draw the segment"
    );
    chart
        .input(&graph, &pointer(PointerAction::Moved, x, on_log), SIZE)
        .unwrap();
    assert!(
        matches!(
            chart.view.hovered(),
            Some(Hit { target: Target::Series { series, row: 2 }, .. }) if series == ids[0]
        ),
        "{:?}",
        chart.view.hovered()
    );
}

#[test]
fn a_saved_log_axis_with_a_fixed_range_from_zero_draws_nothing() {
    let (mut graph, rows) = graph(10, true).unwrap();
    let (chart_id, _) = chart(&mut graph, rows, &["close"]).unwrap();
    // The edits refuse such an axis, but a file can hold one.
    let mut panes = PaneLayout::new(vec![Pane {
        id: PANE,
        height: 1.0,
        axes: vec![YAxis {
            id: AXIS,
            side: AxisSide::Right,
            y: YRange::Fixed(Span::new(0.0, 100.0)),
            scale: AxisScale::Log,
            margins: AxisMargins::default(),
        }],
    }])
    .unwrap();
    let mut chart = ShownChart::with_panes(chart_id, panes.clone());
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert!(lines(&commands).is_empty(), "no line: {commands:?}");
    assert_eq!(chart.draws(), 0, "the series wasn't asked to draw");
    assert!(
        placed_labels(&commands)
            .iter()
            .all(|&(_, origin)| (origin.x - 230.0).abs() >= 1e-3),
        "no value labels: {commands:?}"
    );
    assert_eq!(legend(&commands), ["close 10"], "the legend still shows");

    panes.set_axis_scale(AXIS, AxisScale::Linear).unwrap();
    chart.chart.panes = panes;
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(
        lines(&commands).len(),
        1,
        "a linear axis draws the same range"
    );
}

#[test]
fn a_series_whose_outputs_dont_fit_draws_nothing_and_is_reported() {
    let (mut graph, mut chart, ids) = shown(10, &["volume"]);
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert!(lines(&commands).is_empty(), "no line: {commands:?}");
    assert!(legend(&commands).is_empty(), "no legend: {commands:?}");
    let problems = chart.series.take_problems();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].series, ids[0]);
    assert_eq!(
        problems[0].kind.to_string(),
        "the output bound to input 0 has no column named `volume`"
    );
}

#[test]
fn every_row_shows_until_the_user_moves_the_view() {
    let (graph, mut chart, _) = shown(10, &["close"]);
    assert_eq!(range(chart.shown(&graph)), Some((0, 90)), "every row");
    let moved = Viewport::new(Timestamp(20), Timestamp(40)).unwrap();
    chart.chart.range = ChartRange::Fixed(moved);
    assert_eq!(chart.shown(&graph), Some(moved), "the user's range");
}

#[test]
fn one_row_gets_a_nanosecond_of_room() {
    let (mut graph, mut chart, _) = shown(1, &["close"]);
    assert_eq!(
        range(chart.shown(&graph)),
        Some((0, 1)),
        "the row's time and a nanosecond after"
    );
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    // The axis around the one value is in hundredths, so the legend shows them too.
    assert_eq!(legend(&commands), ["close 1.00"], "the row's value");
}

#[test]
fn the_legend_and_readout_show_at_least_the_axis_decimals() {
    let (mut graph, mut chart, _) = shown(1, &["close"]);
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(labels(&commands).first(), Some(&"1.00"), "the axis");
    assert_eq!(legend(&commands), ["close 1.00"], "the legend");
    assert_eq!(
        chart.readout(&graph, SIZE).as_deref(),
        Some("1.00"),
        "the readout"
    );

    // Without the axis there are no decimals to match.
    let axis = chart.chart.panes.panes()[0].axes[0];
    chart
        .chart
        .panes
        .set_axis(YAxis {
            side: AxisSide::Hidden,
            ..axis
        })
        .unwrap();
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(legend(&commands), ["close 1"], "the legend, axis hidden");
    assert_eq!(
        chart.readout(&graph, SIZE).as_deref(),
        Some("1"),
        "the readout, axis hidden"
    );
}

#[test]
fn the_view_shows_and_moves_the_charts_range() {
    let (mut graph, mut chart, _) = shown(10, &["close"]);
    chart.chart.range = ChartRange::Fixed(Viewport::new(Timestamp(20), Timestamp(40)).unwrap());
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(legend(&commands), ["close 10"], "the last value");
    let first_point = lines(&commands)
        .first()
        .and_then(|points| points.first().copied());
    assert_eq!(
        first_point.map(|point| point.x),
        Some(24.0 - 100.0),
        "the row at 10 ns, half the range left of the plot"
    );
    // 200 pixels are 20 ns, so 20 pixels to the right is 2 ns earlier.
    let pressed = pointer(PointerAction::Pressed(Button::Primary), 124.0, 50.0);
    chart.input(&graph, &pressed, SIZE).unwrap();
    let moved = pointer(PointerAction::Moved, 144.0, 50.0);
    chart.input(&graph, &moved, SIZE).unwrap();
    assert_eq!(
        range(chart.moved_range()),
        Some((18, 38)),
        "panned from the range"
    );
}

#[test]
fn a_series_draws_again_only_when_its_frame_rows_or_settings_change() {
    let (mut graph, mut chart, ids) = shown(10, &["close"]);
    let first = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.draws(), 1, "drawn");
    assert_eq!(
        chart.draw(&mut graph, SIZE).unwrap(),
        first,
        "the same list"
    );
    assert_eq!(chart.draws(), 1, "kept");

    chart
        .input(&graph, &pointer(PointerAction::Moved, 70.0, 60.0), SIZE)
        .unwrap();
    chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.draws(), 1, "the crosshair calls no series");

    chart.input(&graph, &wheel(1.0, 124.0), SIZE).unwrap();
    chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.draws(), 2, "a zoom changes the frame");

    graph.reset_series(ids[0]);
    chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.draws(), 3, "the rows came again");

    let mut half = graph.series(ids[0]).unwrap().clone();
    half.settings = b"half".to_vec();
    graph.set_series(ids[0], half).unwrap();
    chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.draws(), 4, "new settings");
    chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.draws(), 4, "kept again");

    let wider = Size::new(SIZE.width + 10, SIZE.height);
    chart.draw(&mut graph, wider).unwrap();
    assert_eq!(chart.draws(), 5, "a resize changes the frame");
}

#[test]
fn a_locale_or_zone_change_writes_the_labels_again_and_calls_no_series() {
    let hour = 3_600_000_000_000;
    let mut graph = Graph::new();
    let node = rows(&mut graph, (0..10).map(|row| row * hour).collect()).unwrap();
    graph.step(Timestamp(0)).unwrap();
    let (chart_id, _) = chart(&mut graph, node, &["half"]).unwrap();
    let mut chart = ShownChart::new(chart_id);
    // Pixel 46.2 is the row at 1 hour, whose half is 1.
    chart
        .input(&graph, &pointer(PointerAction::Moved, 46.0, 60.0), SIZE)
        .unwrap();
    chart.draw(&mut graph, SIZE).unwrap();
    // Pixel 68.4 is the row at 2 hours, whose half is 1.5.
    chart
        .input(&graph, &pointer(PointerAction::Moved, 68.0, 60.0), SIZE)
        .unwrap();
    let before = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(legend(&before), ["half 1.5"]);
    let comma = Locale {
        decimal_separator: ',',
        ..Locale::default()
    };
    assert!(chart.view.set_locale(comma.clone()), "a new locale");
    assert!(!chart.view.set_locale(comma), "the same locale");
    let after = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(legend(&after), ["half 1,5"], "written in the locale");
    let zone = ZoneOffsets::fixed(30 * 60).unwrap();
    assert!(chart.view.set_zone(zone.clone()), "a new zone");
    assert!(!chart.view.set_zone(zone), "the same zone");
    let zoned = chart.draw(&mut graph, SIZE).unwrap();
    assert_ne!(labels(&zoned), labels(&after), "the times in the zone");
    assert_eq!(chart.draws(), 1, "no series was called");
}

#[test]
fn pointer_moves_hit_test_the_last_shapes() {
    let (mut graph, mut chart, ids) = shown(10, &["close"]);
    chart.draw(&mut graph, SIZE).unwrap();
    // The line's segment from the row at 10 ns to the one at 20 ns, which names the later
    // row, passes through this point.
    let (x, y) = (24.0 + 200.0 * 15.0 / 90.0, 124.0 - 100.0 * 1.5 / 9.0);
    chart
        .input(&graph, &pointer(PointerAction::Moved, x, y), SIZE)
        .unwrap();
    assert!(
        matches!(
            chart.view.hovered(),
            Some(Hit { target: Target::Series { series, row: 2 }, .. }) if series == ids[0]
        ),
        "{:?}",
        chart.view.hovered()
    );
    assert_eq!(chart.draws(), 1, "no series was called");
    chart
        .input(&graph, &pointer(PointerAction::Moved, x, 30.0), SIZE)
        .unwrap();
    assert_eq!(chart.view.hovered(), None, "far from the line");
    chart
        .input(&graph, &pointer(PointerAction::Moved, x, y), SIZE)
        .unwrap();
    chart
        .input(&graph, &pointer(PointerAction::Left, 0.0, 0.0), SIZE)
        .unwrap();
    assert_eq!(chart.view.hovered(), None, "the pointer left");
}

#[test]
fn a_chart_on_sessions_leaves_out_the_closed_time() {
    // Open from 0 to 40 ns and from 1,000 to 1,050 ns.
    let mut graph = Graph::new();
    let times = vec![0, 10, 20, 30, 1000, 1010, 1020, 1030, 1040];
    let node = rows(&mut graph, times).unwrap();
    graph.step(Timestamp(0)).unwrap();
    let (chart_id, _) = chart(&mut graph, node, &["close"]).unwrap();
    let mut chart = ShownChart::new(chart_id);
    chart
        .view
        .set_sessions(sessions(&[(0, 40), (1000, 1050)]))
        .unwrap();
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    let xs: Vec<f32> = lines(&commands)[0].iter().map(|point| point.x).collect();
    // 80 ns of open time across 200 pixels.
    assert_eq!(
        xs,
        [24.0, 49.0, 74.0, 99.0, 124.0, 149.0, 174.0, 199.0, 224.0],
        "each row 25 pixels from the last, across the gap"
    );
    // 25 pixels are 10 ns of open time.
    let pressed = pointer(PointerAction::Pressed(Button::Primary), 124.0, 50.0);
    chart.input(&graph, &pressed, SIZE).unwrap();
    let moved = pointer(PointerAction::Moved, 149.0, 50.0);
    chart.input(&graph, &moved, SIZE).unwrap();
    assert_eq!(
        range(chart.moved_range()),
        Some((-10, 1030)),
        "panned by open time"
    );
    chart.input(&graph, &wheel(-1.0, 24.0), SIZE).unwrap();
    let shown = chart.moved_range().unwrap();
    let sessions = chart.view.sessions().unwrap();
    let open = sessions.session_time(shown.end()) - sessions.session_time(shown.start());
    assert_eq!(open, 100, "zoomed out by open time: 80 ns times 1.25");
}

#[test]
fn only_a_nonempty_overlay_adds_a_clip_and_it_matches_the_series_plot() {
    let (mut graph, mut chart, _) = shown(10, &["close"]);
    let theme = Theme::default();
    let measure = FixedMeasure {
        char_width: 5.0,
        ascent: 9.0,
        descent: 3.0,
    };
    let plain = chart
        .draw_measured(&mut graph, SIZE, &theme, &measure)
        .unwrap();
    let plot = clips(&plain).first().expect("a series clip").0;
    let mut draw = |overlay: Vec<Command>| {
        chart
            .view
            .draw_with_overlays(
                (&graph, &mut chart.series),
                (chart.id, &chart.chart, SIZE.area()),
                (&theme, &measure),
                &mut |_| overlay.clone(),
            )
            .unwrap()
    };
    assert_eq!(draw(Vec::new()), plain);
    let marker = Command::FillRects {
        color: Paint::Token(ColorToken::Up),
        rects: vec![plot],
    };
    let commands = draw(vec![marker.clone()]);
    assert_eq!(commands.len(), plain.len() + 1);
    assert!(commands.contains(&Command::Clip {
        offset: Point::new(0.0, 0.0),
        rect: plot,
        commands: vec![marker],
    }));
}

#[test]
fn drawing_frames_map_loaded_rows_on_both_sides_of_the_visible_session() {
    let mut graph = Graph::new();
    let node = rows(&mut graph, vec![0, 10, 100, 110, 200, 210]).unwrap();
    graph.step(Timestamp(0)).unwrap();
    let (id, _) = chart(&mut graph, node, &["close"]).unwrap();
    let mut shown = ShownChart::new(id);
    shown
        .view
        .set_sessions(sessions(&[(0, 20), (100, 120), (200, 220)]))
        .unwrap();
    shown.chart.range = ChartRange::Fixed(Viewport::new(Timestamp(100), Timestamp(110)).unwrap());
    shown
        .series
        .before_frame(&mut graph, &mut shown.kinds, &[id]);
    let measure = FixedMeasure {
        char_width: 5.0,
        ascent: 9.0,
        descent: 3.0,
    };
    let mut panes = Vec::new();
    shown
        .view
        .draw_with_overlays(
            (&graph, &mut shown.series),
            (id, &shown.chart, SIZE.area()),
            (&Theme::default(), &measure),
            &mut |pane| {
                panes.push(pane);
                Vec::new()
            },
        )
        .unwrap();
    assert_eq!(panes.len(), 1);
    let pane = &panes[0];
    assert_eq!(pane.pane, PANE);
    let (axis, frame) = &pane.axes[0];
    assert_eq!(*axis, AXIS);
    let x = pane.area.x;
    let width = x.end - x.start;
    assert!((frame.x.pixel_of(Timestamp(0)) - (x.start - 2.0 * width)).abs() < 1e-6);
    assert!((frame.x.pixel_of(Timestamp(210)) - (x.end + 2.0 * width)).abs() < 1e-6);
}

/// Sessions from `(open, close)` pairs in nanoseconds.
fn sessions(pairs: &[(i64, i64)]) -> Vec<Session> {
    pairs
        .iter()
        .map(|&(open, close)| Session {
            open: Timestamp(open),
            close: Timestamp(close),
        })
        .collect()
}

#[test]
fn older_history_keeps_the_session_times_of_the_rows_there_were() {
    let day = 86_400_000_000_000;
    // Trading days 10 to 19, open from 9:30 to 16:00, with a row each half hour.
    let open = 34_200_000_000_000;
    let close = 57_600_000_000_000;
    let days = |from: i64, to: i64| -> Vec<(i64, i64)> {
        (from..to)
            .map(|n| (n * day + open, n * day + close))
            .collect()
    };
    let mut view = ChartView::new();
    view.set_sessions(sessions(&days(10, 20))).unwrap();
    let first = view.sessions().unwrap().iter().next().unwrap();
    assert_eq!(
        view.sessions().unwrap().session_time(first.open),
        0,
        "the first list starts at session time 0"
    );
    let half_hour: i64 = 1_800_000_000_000;
    // Thirteen half hours from 9:30 to 16:00.
    let rows: Vec<Timestamp> = days(10, 20)
        .iter()
        .flat_map(|&(open, _)| (0..13).map(move |k| Timestamp(open + k * half_hour)))
        .collect();
    let times = |view: &ChartView| -> Vec<i64> {
        let sessions = view.sessions().unwrap();
        rows.iter().map(|&row| sessions.session_time(row)).collect()
    };
    let before = times(&view);

    // Days 3 to 9 load, as older history does.
    view.set_sessions(sessions(&days(3, 20))).unwrap();
    assert_eq!(
        times(&view),
        before,
        "the rows there were keep their session times"
    );
    let older = view
        .sessions()
        .unwrap()
        .session_time(Timestamp(3 * day + open));
    assert_eq!(
        older,
        -7 * (close - open),
        "the older days take the open time before the origin"
    );
    view.set_sessions(sessions(&days(3, 25))).unwrap();
    assert_eq!(times(&view), before, "newer sessions move nothing");
    // A calendar that gives the recent days alone starts at the session time they had.
    view.set_sessions(sessions(&days(15, 25))).unwrap();
    let recent = &rows[rows.len() / 2..];
    let sessions_now = view.sessions().unwrap();
    let kept: Vec<i64> = recent
        .iter()
        .map(|&row| sessions_now.session_time(row))
        .collect();
    assert_eq!(kept, before[before.len() / 2..], "a list that starts later");
    view.set_sessions(sessions(&days(3, 25))).unwrap();
    assert_eq!(times(&view), before, "and back");
    assert!(
        view.set_sessions(sessions(&[(10, 5)])).is_err(),
        "a session that closes first"
    );
    assert_eq!(times(&view), before, "a refused list leaves the sessions");
    view.set_sessions(Vec::new()).unwrap();
    assert!(view.sessions().is_none(), "no sessions: a time scale again");
}

#[test]
fn a_click_doesnt_stop_a_chart_following_new_rows() {
    let (graph, chart_id) = one_chart();
    let mut chart = ShownChart::new(chart_id);
    let pressed = pointer(PointerAction::Pressed(Button::Primary), 124.0, 50.0);
    chart.input(&graph, &pressed, SIZE).unwrap();
    let still = pointer(PointerAction::Moved, 124.0, 50.0);
    chart.input(&graph, &still, SIZE).unwrap();
    assert_eq!(chart.moved_range(), None, "a move to the same point");
    let moved = pointer(PointerAction::Moved, 144.0, 50.0);
    chart.input(&graph, &moved, SIZE).unwrap();
    assert!(chart.moved_range().is_some(), "a drag stops it");
}

/// Touches in order, each with whether it changed the chart, and the range shown after them.
struct TouchCase {
    name: &'static str,
    touches: &'static [(TouchPhase, u64, f32, bool)],
    range: Option<(i64, i64)>,
}

const STARTED: TouchPhase = TouchPhase::Started;
const MOVED: TouchPhase = TouchPhase::Moved;
const ENDED: TouchPhase = TouchPhase::Ended;
const CANCELLED: TouchPhase = TouchPhase::Cancelled;

// 200 pixels are 90 ns at first, so pixel 24 shows 0 ns and pixel 124 shows 45 ns. A pinch keeps
// the time under each finger under it.
const TOUCH_CASES: &[TouchCase] = &[
    TouchCase {
        name: "one finger pans as a drag does",
        touches: &[(STARTED, 1, 124.0, false), (MOVED, 1, 144.0, true)],
        range: Some((-9, 81)),
    },
    TouchCase {
        name: "a finger that touches again pans from where it touched",
        touches: &[
            (STARTED, 1, 124.0, false),
            (STARTED, 1, 144.0, false),
            (MOVED, 1, 164.0, true),
        ],
        range: Some((-9, 81)),
    },
    TouchCase {
        name: "a finger that doesn't move pans nothing",
        touches: &[(STARTED, 1, 124.0, false), (MOVED, 1, 124.0, false)],
        range: None,
    },
    TouchCase {
        name: "a move without a touch pans nothing",
        touches: &[(MOVED, 1, 144.0, false)],
        range: None,
    },
    TouchCase {
        // 27 ns at pixel 84 and 63 ns at pixel 164 stay under the fingers.
        name: "fingers moving apart zoom in",
        touches: &[
            (STARTED, 1, 84.0, false),
            (STARTED, 2, 164.0, false),
            (MOVED, 2, 204.0, true),
        ],
        range: Some((9, 69)),
    },
    TouchCase {
        // 36 ns at pixel 104 and 54 ns at pixel 144 stay under the fingers.
        name: "fingers moving together zoom out",
        touches: &[
            (STARTED, 1, 144.0, false),
            (STARTED, 2, 104.0, false),
            (MOVED, 1, 124.0, true),
        ],
        range: Some((-36, 144)),
    },
    TouchCase {
        name: "a cancelled finger stops panning",
        touches: &[
            (STARTED, 1, 124.0, false),
            (MOVED, 1, 144.0, true),
            (CANCELLED, 1, 144.0, false),
            (MOVED, 1, 184.0, false),
        ],
        range: Some((-9, 81)),
    },
    TouchCase {
        // After the pan, 45 ns is at pixel 144 and 54 ns at pixel 164.
        name: "a second finger joining a pan pinches from where the chart is",
        touches: &[
            (STARTED, 1, 124.0, false),
            (MOVED, 1, 144.0, true),
            (STARTED, 2, 184.0, false),
            (MOVED, 2, 164.0, true),
        ],
        range: Some((-63, 117)),
    },
    TouchCase {
        // After the pinch, 200 pixels are 60 ns.
        name: "the finger left after a pinch pans from where it is",
        touches: &[
            (STARTED, 1, 84.0, false),
            (STARTED, 2, 164.0, false),
            (MOVED, 2, 204.0, true),
            (ENDED, 2, 204.0, false),
            (MOVED, 1, 84.0, false),
            (MOVED, 1, 104.0, true),
        ],
        range: Some((3, 63)),
    },
    TouchCase {
        name: "the second finger left after a pinch pans from where it is",
        touches: &[
            (STARTED, 1, 84.0, false),
            (STARTED, 2, 164.0, false),
            (MOVED, 2, 204.0, true),
            (ENDED, 1, 84.0, false),
            (MOVED, 2, 204.0, false),
        ],
        range: Some((9, 69)),
    },
    TouchCase {
        name: "a third finger is ignored",
        touches: &[
            (STARTED, 1, 84.0, false),
            (STARTED, 2, 164.0, false),
            (STARTED, 3, 124.0, false),
            (MOVED, 3, 224.0, false),
            (ENDED, 2, 164.0, false),
            (MOVED, 3, 24.0, false),
        ],
        range: None,
    },
    TouchCase {
        // The midpoint moves 20 pixels, 9 ns.
        name: "fingers too close together to zoom only pan",
        touches: &[
            (STARTED, 1, 104.0, false),
            (STARTED, 2, 114.0, false),
            (MOVED, 2, 154.0, true),
        ],
        range: Some((-9, 81)),
    },
];

#[test]
fn touches_pan_and_pinch() {
    let (graph, chart_id) = one_chart();
    for case in TOUCH_CASES {
        let mut chart = ShownChart::new(chart_id);
        for (step, &(phase, finger, x, changed)) in case.touches.iter().enumerate() {
            let input = touch(phase, finger, x);
            assert_eq!(
                chart.input(&graph, &input, SIZE).unwrap(),
                changed,
                "{}: touch {step} changed the chart",
                case.name
            );
        }
        assert_eq!(range(chart.moved_range()), case.range, "{}", case.name);
    }
}

#[test]
fn fingers_zoom_from_a_spread_of_sixteen_pixels() {
    let (graph, chart_id) = one_chart();
    // The second finger moves to `to`. A range of 90 ns is no zoom.
    let cases = [
        ("ten pixels, then fifty", [119.0, 129.0], 169.0, 90),
        ("forty pixels, then ten", [104.0, 144.0], 114.0, 90),
        ("sixteen pixels, then thirty-two", [116.0, 132.0], 148.0, 45),
        (
            "thirty-two pixels, then sixteen",
            [108.0, 140.0],
            124.0,
            180,
        ),
    ];
    for (name, [first, second], to, width) in cases {
        let mut chart = ShownChart::new(chart_id);
        for input in [
            touch(TouchPhase::Started, 1, first),
            touch(TouchPhase::Started, 2, second),
            touch(TouchPhase::Moved, 2, to),
        ] {
            chart.input(&graph, &input, SIZE).unwrap();
        }
        let shown = range(chart.moved_range()).map(|(start, end)| end - start);
        assert!(
            shown.is_some_and(|shown| shown.abs_diff(width) <= 1),
            "{name}: {shown:?} ns shown"
        );
    }
}

#[test]
fn a_pinch_that_moves_nothing_keeps_a_chart_following_new_rows() {
    let (graph, chart_id) = one_chart();
    let at = |phase, finger, x, y| {
        Input::Touch(TouchEvent {
            phase,
            finger,
            point: Point::new(x, y),
        })
    };
    let cases = [
        ("a finger sliding down", 164.0, 80.0),
        ("a finger at NaN", f32::NAN, f32::NAN),
        ("a finger at infinity", f32::INFINITY, 50.0),
    ];
    for (name, x, y) in cases {
        let mut chart = ShownChart::new(chart_id);
        chart
            .input(&graph, &at(TouchPhase::Started, 1, 84.0, 50.0), SIZE)
            .unwrap();
        chart
            .input(&graph, &at(TouchPhase::Started, 2, 164.0, 50.0), SIZE)
            .unwrap();
        let moved = at(TouchPhase::Moved, 2, x, y);
        assert!(
            !chart.input(&graph, &moved, SIZE).unwrap(),
            "{name} changed the chart"
        );
        assert_eq!(chart.moved_range(), None, "{name} set a viewport");
    }
}

#[test]
fn a_finger_off_the_screen_pans_nothing() {
    let (graph, chart_id) = one_chart();
    for x in [f32::NAN, f32::INFINITY] {
        let mut chart = ShownChart::new(chart_id);
        chart
            .input(&graph, &touch(TouchPhase::Started, 1, 124.0), SIZE)
            .unwrap();
        assert!(
            !chart
                .input(&graph, &touch(TouchPhase::Moved, 1, x), SIZE)
                .unwrap(),
            "a move to {x} panned"
        );
        assert!(
            !chart
                .input(&graph, &touch(TouchPhase::Moved, 1, 144.0), SIZE)
                .unwrap(),
            "the move back from {x} panned"
        );
    }
}

#[test]
fn a_chart_knows_while_a_finger_is_on_it() {
    let (graph, chart_id) = one_chart();
    let mut chart = ShownChart::new(chart_id);
    assert!(!chart.view.touched(), "no finger yet");
    chart
        .input(&graph, &touch(TouchPhase::Started, 1, 124.0), SIZE)
        .unwrap();
    assert!(chart.view.touched(), "a finger down");
    chart
        .input(&graph, &touch(TouchPhase::Ended, 1, 124.0), SIZE)
        .unwrap();
    assert!(!chart.view.touched(), "the finger lifted");

    chart
        .input(&graph, &touch(TouchPhase::Started, 1, 124.0), SIZE)
        .unwrap();
    chart.view.forget_pointer();
    assert!(!chart.view.touched(), "forgotten");
    let moved = touch(TouchPhase::Moved, 1, 144.0);
    assert!(
        !chart.input(&graph, &moved, SIZE).unwrap(),
        "no pan after the fingers were forgotten"
    );
}

/// A source of ten rows at 0, 10, 20, … ns whose `close`, 1 to 10, shows two decimals.
#[derive(Debug)]
struct Priced;

impl Priced {
    fn dataset() -> Dataset {
        let times = (0..10).map(|row| Timestamp(row * 10)).collect();
        let closes = (1..=10).map(f64::from).collect();
        let two_decimals = ColumnMeta {
            precision: Precision::Decimals(2),
            ..ColumnMeta::default()
        };
        Dataset::new(
            vec![
                Column::new("time", ColumnValues::Timestamp(times)),
                Column::new("close", ColumnValues::F64(closes)).with_meta(two_decimals),
            ],
            Some("time"),
        )
        .unwrap()
    }
}

impl Node for Priced {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Self::dataset().schema()]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[NodeInput<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![vec![Change::Reset(Self::dataset())]])
    }
}

/// Each label's text and where it starts.
fn placed_labels(commands: &[Command]) -> Vec<(&str, Point)> {
    texts(commands)
        .filter(|&(_, color, _)| color == super::LABEL_COLOR)
        .map(|(content, _, origin)| (content, origin))
        .collect()
}

#[test]
fn axes_label_their_values_beside_the_plot_and_the_times_under_it() {
    let mut graph = Graph::new();
    let description = NodeDescription {
        kind: "priced".into(),
        settings: Vec::new(),
        settings_version: 1,
    };
    let priced = graph.add_node(Box::new(Priced), description);
    let halves = rows(&mut graph, (0..10).map(|row| row * 10).collect()).unwrap();
    graph.step(Timestamp(0)).unwrap();
    let mut panes = PaneLayout::default();
    let left = panes.add_axis(PANE, AxisSide::Left).unwrap();
    let (chart_id, _) = chart(&mut graph, priced, &["close"]).unwrap();
    let mut half = line(halves, "half", chart_id);
    half.placements[0].axis = left;
    graph.add_series(half).unwrap();
    let mut chart = ShownChart::with_panes(chart_id, panes);
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    // The left axis takes 56 pixels too, so the plot runs from 56 to 224, and from 24 to 124
    // down. Close runs from 1 to 10 on the right axis, and half from 0.5 to 5 on the left.
    let near = |a: f32, b: f64| (f64::from(a) - b).abs() < 1e-3;
    let labels = placed_labels(&commands);
    let (mut right, mut left_labels, mut times) = (0, 0, 0);
    for (text, origin) in labels {
        if near(origin.y, 140.0) {
            times += 1;
            continue;
        }
        let value: f64 = text.parse().unwrap();
        if near(origin.x, 230.0) {
            right += 1;
            assert_eq!(text.split('.').nth(1).map(str::len), Some(2), "{text}");
            assert!(
                near(origin.y, 124.0 - 100.0 * (value - 1.0) / 9.0 + 4.0),
                "{text} at {origin:?}"
            );
        } else {
            assert!(near(origin.x, 6.0), "{text} at {origin:?}");
            left_labels += 1;
            assert!(
                !text.contains('.'),
                "the half has no format of its own: {text}"
            );
            assert!(
                near(origin.y, 124.0 - 100.0 * (value - 0.5) / 4.5 + 4.0),
                "{text} at {origin:?}"
            );
        }
    }
    // The plot is 100 pixels tall and 168 wide, so each axis aims at two ticks: 5 and 10 on
    // the right, 5 alone on the left, and the first row's time and 50 ns under the plot.
    assert_eq!((right, left_labels, times), (2, 1, 2), "{commands:?}");
    assert!(
        placed_labels(&commands)
            .iter()
            .any(|&(_, origin)| origin == Point::new(56.0, 140.0)),
        "a time label on the first row, at the plot's left edge"
    );
}

#[test]
fn a_pane_writes_a_legend_line_for_each_series_under_the_one_before() {
    let (mut graph, mut chart, _) = shown(10, &["close", "half"]);
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    let corners: Vec<Point> = texts(&commands)
        .filter(|&(_, color, _)| color != super::LABEL_COLOR)
        .map(|(_, _, origin)| origin)
        .collect();
    assert_eq!(corners, [Point::new(28.0, 37.0), Point::new(28.0, 51.0)]);
}

#[test]
fn the_crosshair_time_is_the_snapped_rows_while_the_pointer_is_on_the_plot() {
    let (graph, mut chart, _) = shown(10, &["close"]);
    let area = SIZE.area();
    let time = |chart: &ShownChart| {
        chart
            .view
            .crosshair_time(&graph, (chart.id, &chart.chart), area)
            .unwrap()
    };
    assert_eq!(time(&chart), None, "no pointer");
    chart
        .input(&graph, &pointer(PointerAction::Moved, 70.0, 60.0), SIZE)
        .unwrap();
    assert_eq!(time(&chart), Some(Timestamp(20)), "the row at 20 ns");
    chart
        .input(&graph, &pointer(PointerAction::Moved, 10.0, 60.0), SIZE)
        .unwrap();
    assert_eq!(time(&chart), None, "over the margin");
    let too_small = Area {
        x: Span::new(0.0, 60.0),
        y: Span::new(0.0, 148.0),
    };
    chart
        .input(&graph, &pointer(PointerAction::Moved, 30.0, 60.0), SIZE)
        .unwrap();
    assert_eq!(
        chart
            .view
            .crosshair_time(&graph, (chart.id, &chart.chart), too_small)
            .unwrap(),
        None,
        "no plot"
    );
}

#[test]
fn of_shapes_as_near_the_one_drawn_last_is_hit() {
    let (mut graph, mut chart, ids) = shown(10, &["close", "close"]);
    chart.draw(&mut graph, SIZE).unwrap();
    let (x, y) = (24.0 + 200.0 * 15.0 / 90.0, 124.0 - 100.0 * 1.5 / 9.0);
    let hit = chart.view.hit(Point::new(x, y)).map(|hit| hit.target);
    assert_eq!(
        hit,
        Some(Target::Series {
            series: ids[1],
            row: 2
        }),
        "the second line lies on the first"
    );
}

#[test]
fn ticks_fit_the_pixels_and_are_at_least_two() {
    assert_eq!(super::ticks_for(400.0, 40.0), 10);
    assert_eq!(super::ticks_for(100.0, 40.0), 2);
    assert_eq!(super::ticks_for(150.0, 40.0), 3);
    assert_eq!(super::ticks_for(10.0, 40.0), 2);
}

#[test]
fn a_series_that_fails_to_draw_in_two_views_is_reported_once() {
    let (mut graph, mut first, ids) = shown(10, &["close"]);
    let mut second = ChartView::default();
    let chart = first.chart.clone();
    first.draw(&mut graph, SIZE).unwrap();
    // Settings that don't decode fail every Draw with the same message.
    first.series.drag(ids[0], vec![0xff]);
    for _ in 0..2 {
        first.draw(&mut graph, SIZE).unwrap();
        second
            .draw(&graph, &mut first.series, (first.id, &chart), SIZE)
            .unwrap();
        // A zoom between the frames changes the frame each view draws on.
        first.input(&graph, &wheel(1.0, 124.0), SIZE).unwrap();
    }
    let problems = first.series.take_problems();
    assert_eq!(problems.len(), 1, "{problems:?}");
}

#[test]
fn the_number_of_ticks_follows_the_plot_wherever_it_is() {
    // A chart far from the window's corner, 1,000 pixels wide and 400 tall inside the margins
    // and the axis, so the time axis aims at 10 ticks and the value axis at 10.
    let (mut graph, mut chart, _) = shown(10, &["close"]);
    let area = Area {
        x: Span::new(1000.0, 2080.0),
        y: Span::new(1000.0, 1448.0),
    };
    let commands = chart.draw_in(&mut graph, area).unwrap();
    let labels = placed_labels(&commands);
    let times = labels
        .iter()
        .filter(|(_, origin)| origin.y > 1430.0)
        .count();
    let values = labels.len() - times;
    assert_eq!((values, times), (10, 10), "{labels:?}");
}

/// What [`ChartView::point_at`] finds at (`x`, `y`) of `chart` drawn in [`SIZE`].
fn point_at(graph: &Graph, chart: &ShownChart, x: f32, y: f32) -> Option<super::PlotPoint> {
    chart
        .view
        .point_at(
            (graph, &chart.series),
            (chart.id, &chart.chart),
            SIZE.area(),
            Point::new(x, y),
        )
        .unwrap()
}

#[test]
fn a_point_on_the_plot_reads_the_snapped_time_the_pane_and_its_value() {
    let (mut graph, mut chart, _) = shown(10, &["close"]);
    // 70 pixels is 20.7 ns, which snaps to the row at 20 ns.
    assert_eq!(
        point_at(&graph, &chart, 70.0, 74.0),
        Some(super::PlotPoint {
            time: Timestamp(20),
            pane: PANE,
            value: None,
        }),
        "no value before the series bound what its axis fits"
    );
    chart.draw(&mut graph, SIZE).unwrap();
    // The axis fits `close` from 1 at pixel 124 to 10 at pixel 24.
    let cases = [
        ((70.0, 74.0), Some((20, 5.5)), "the middle of the plot"),
        ((24.0, 124.0), Some((0, 1.0)), "the bottom-left corner"),
        ((224.0, 24.0), Some((90, 10.0)), "the top-right corner"),
        ((23.0, 74.0), None, "left of the plot"),
        ((225.0, 74.0), None, "right of the plot"),
        ((70.0, 23.0), None, "above the plot"),
        ((70.0, 125.0), None, "under the plot, over the time axis"),
        ((f32::NAN, 74.0), None, "a point that isn't a number"),
    ];
    for ((x, y), expected, case) in cases {
        let found = point_at(&graph, &chart, x, y);
        let expected = expected.map(|(time, value)| super::PlotPoint {
            time: Timestamp(time),
            pane: PANE,
            value: Some(value),
        });
        assert_eq!(found, expected, "{case}");
    }
}

#[test]
fn a_point_reads_the_pane_under_it_on_that_panes_axis() {
    let (mut graph, rows) = graph(10, true).unwrap();
    let mut panes = PaneLayout::default();
    let (lower, lower_axis) = panes.add_pane(1, 1.0).unwrap();
    let (chart_id, _) = chart(&mut graph, rows, &["close"]).unwrap();
    let mut half = line(rows, "half", chart_id);
    half.placements = vec![Placement {
        chart: chart_id,
        pane: lower,
        axis: lower_axis,
    }];
    graph.add_series(half).unwrap();
    let mut chart = ShownChart::with_panes(chart_id, panes);
    chart.draw(&mut graph, SIZE).unwrap();
    // The upper pane runs from 24 to 74 and the lower one from 74 to 124, where `half` goes
    // from 0.5 at the bottom to 5 at the top.
    let lower_point = point_at(&graph, &chart, 70.0, 99.0).unwrap();
    assert_eq!(
        (lower_point.pane, lower_point.value),
        (lower, Some(2.75)),
        "the lower pane, on its own axis"
    );
    let edge = point_at(&graph, &chart, 70.0, 74.0).unwrap();
    assert_eq!(
        (edge.pane, edge.value),
        (PANE, Some(1.0)),
        "the edge the panes share belongs to the upper one, at the bottom of its axis"
    );
}

#[test]
fn a_point_on_a_chart_without_series_reads_the_time_under_it() {
    let (mut graph, rows) = graph(10, true).unwrap();
    let (chart_id, _) = chart(&mut graph, rows, &[]).unwrap();
    let mut chart = ShownChart::new(chart_id);
    assert_eq!(
        point_at(&graph, &chart, 124.0, 74.0),
        None,
        "no rows to show, so no plot"
    );
    chart.chart.range = ChartRange::Fixed(Viewport::new(Timestamp(0), Timestamp(100)).unwrap());
    chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(
        point_at(&graph, &chart, 124.0, 74.0),
        Some(super::PlotPoint {
            time: Timestamp(50),
            pane: PANE,
            value: None,
        }),
        "the time under the point, and no axis fits anything"
    );
}

/// A key event with explicit `unmodified` and `modifiers`.
fn key_event(key: Key, unmodified: Key, state: KeyState, modifiers: Modifiers) -> Input {
    Input::Key(KeyEvent {
        key,
        unmodified,
        state,
        modifiers,
    })
}

/// `key` pressed with `modifiers`.
fn key_with(key: Key, modifiers: Modifiers) -> Input {
    key_event(key.clone(), key, KeyState::Pressed, modifiers)
}

#[test]
fn arrow_keys_pan_and_repeat_while_held() {
    use KeyState::{Pressed, Released, Repeated};
    use NamedKey::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp};
    let (graph, chart_id) = one_chart();
    let mut chart = ShownChart::new(chart_id);
    let steps = [
        (ArrowLeft, Pressed, true, (-9, 81), "Left pans earlier"),
        (ArrowLeft, Repeated, true, (-18, 72), "Left repeats"),
        (ArrowLeft, Released, false, (-18, 72), "Left release"),
        (ArrowRight, Pressed, true, (-9, 81), "Right pans back"),
        (ArrowRight, Repeated, true, (0, 90), "Right repeats"),
        (ArrowRight, Pressed, true, (9, 99), "Right pans later"),
        (ArrowRight, Released, false, (9, 99), "Right release"),
        (ArrowUp, Pressed, false, (9, 99), "Up does nothing"),
        (ArrowDown, Pressed, false, (9, 99), "Down does nothing"),
    ];
    for (named, state, changed, expected, case) in steps {
        let input = key(Key::Named(named), state);
        assert_eq!(
            chart.input(&graph, &input, SIZE).unwrap(),
            changed,
            "{case}"
        );
        assert_eq!(range(chart.moved_range()), Some(expected), "{case}");
    }
}

#[test]
fn plus_equals_and_minus_zoom_around_the_middle() {
    use KeyState::{Pressed, Released, Repeated};
    let (graph, chart_id) = one_chart();
    let mut chart = ShownChart::new(chart_id);
    let ch = |text: &str, state| key(Key::Character(text.into()), state);
    // Shift+= on a US layout produces `+` with Shift held.
    let shifted_plus = key_event(
        Key::Character("+".into()),
        Key::Character("=".into()),
        Pressed,
        Modifiers::SHIFT,
    );
    let steps = [
        (ch("+", Pressed), true, (9, 81), "+ zooms in around 45 ns"),
        (ch("-", Pressed), true, (0, 90), "- zooms back out"),
        (ch("=", Pressed), true, (9, 81), "= zooms in like +"),
        (shifted_plus, true, (16, 74), "Shift++ zooms in"),
        (ch("+", Repeated), true, (22, 68), "holding + repeats"),
        (ch("-", Repeated), true, (16, 74), "holding - repeats"),
        (ch("+", Released), false, (16, 74), "+ release"),
        (ch("=", Released), false, (16, 74), "= release"),
        (ch("-", Released), false, (16, 74), "- release"),
    ];
    for (input, changed, expected, case) in steps {
        assert_eq!(
            chart.input(&graph, &input, SIZE).unwrap(),
            changed,
            "{case}"
        );
        assert_eq!(range(chart.moved_range()), Some(expected), "{case}");
    }
    let mut fresh = ShownChart::new(chart_id);
    assert!(
        fresh.input(&graph, &ch("-", Pressed), SIZE).unwrap(),
        "- zooms out from every row"
    );
    assert_eq!(range(fresh.moved_range()), Some((-11, 101)), "1.25x wider");
}

#[test]
fn home_resets_only_on_press_when_a_viewport_is_set() {
    let (graph, chart_id) = one_chart();
    let mut chart = ShownChart::new(chart_id);
    let home = |state| key(Key::Named(NamedKey::Home), state);
    assert!(
        !chart.input(&graph, &home(KeyState::Pressed), SIZE).unwrap(),
        "Home with no viewport changes nothing"
    );
    chart.chart.range = ChartRange::Fixed(Viewport::new(Timestamp(16), Timestamp(74)).unwrap());
    assert!(
        !chart
            .input(&graph, &home(KeyState::Repeated), SIZE)
            .unwrap(),
        "repeating Home does nothing"
    );
    assert_eq!(range(chart.moved_range()), Some((16, 74)), "still zoomed");
    assert!(
        chart.input(&graph, &home(KeyState::Pressed), SIZE).unwrap(),
        "Home resets"
    );
    assert_eq!(chart.moved_range(), None, "every row again");
    assert!(
        !chart.input(&graph, &home(KeyState::Pressed), SIZE).unwrap(),
        "Home again changes nothing"
    );
}

#[test]
fn key_modifiers_and_other_keys_are_ignored() {
    let (graph, chart_id) = one_chart();
    let mut chart = ShownChart::new(chart_id);
    chart.chart.range = ChartRange::Fixed(Viewport::new(Timestamp(20), Timestamp(70)).unwrap());

    let all_keys = [
        Key::Named(NamedKey::Home),
        Key::Named(NamedKey::ArrowLeft),
        Key::Named(NamedKey::ArrowRight),
        Key::Character("+".into()),
        Key::Character("=".into()),
        Key::Character("-".into()),
    ];
    for modifiers in [Modifiers::CONTROL, Modifiers::ALT, Modifiers::META] {
        for pressed in &all_keys {
            assert!(
                !chart
                    .input(&graph, &key_with(pressed.clone(), modifiers), SIZE)
                    .unwrap(),
                "{pressed:?} with {modifiers:?} should be ignored"
            );
        }
    }
    for named in [NamedKey::Home, NamedKey::ArrowLeft, NamedKey::ArrowRight] {
        assert!(
            !chart
                .input(&graph, &key_with(Key::Named(named), Modifiers::SHIFT), SIZE)
                .unwrap(),
            "Shift+{named:?} should be ignored"
        );
    }
    let others = [
        Key::Named(NamedKey::End),
        Key::Named(NamedKey::PageUp),
        Key::Named(NamedKey::PageDown),
        Key::Character("a".into()),
        Key::Character("_".into()),
        Key::Other,
    ];
    for pressed in others {
        assert!(
            !chart
                .input(&graph, &key(pressed.clone(), KeyState::Pressed), SIZE)
                .unwrap(),
            "{pressed:?} should be ignored"
        );
    }
    assert_eq!(
        range(chart.moved_range()),
        Some((20, 70)),
        "the viewport didn't move"
    );
}

#[test]
fn keys_on_an_empty_or_one_row_chart() {
    let (mut empty_graph, rows) = graph(10, false).unwrap();
    let (empty_id, _) = chart(&mut empty_graph, rows, &["close"]).unwrap();
    let mut empty = ShownChart::new(empty_id);
    for pressed in [
        Key::Named(NamedKey::Home),
        Key::Named(NamedKey::ArrowLeft),
        Key::Named(NamedKey::ArrowRight),
        Key::Character("+".into()),
        Key::Character("=".into()),
        Key::Character("-".into()),
    ] {
        assert!(
            !empty
                .input(&empty_graph, &key(pressed.clone(), KeyState::Pressed), SIZE)
                .unwrap(),
            "empty chart ignores {pressed:?}"
        );
    }
    assert_eq!(empty.moved_range(), None, "still no viewport");

    let (one_graph, mut one, _) = shown(1, &["close"]);
    let plus = key(Key::Character("+".into()), KeyState::Pressed);
    assert!(
        !one.input(&one_graph, &plus, SIZE).unwrap(),
        "a 1 ns range can't zoom in further"
    );
    assert_eq!(
        one.moved_range(),
        None,
        "a no-op zoom keeps following new rows"
    );
    let left = key(Key::Named(NamedKey::ArrowLeft), KeyState::Pressed);
    assert!(
        one.input(&one_graph, &left, SIZE).unwrap(),
        "a 1 ns range pans by at least 1 ns"
    );
    assert_eq!(
        range(one.moved_range()),
        Some((-1, 0)),
        "panned 1 ns earlier"
    );
}

#[test]
fn keys_stop_at_the_viewport_bounds() {
    let (graph, chart_id) = one_chart();
    let mut chart = ShownChart::new(chart_id);
    let left = key(Key::Named(NamedKey::ArrowLeft), KeyState::Pressed);
    let right = key(Key::Named(NamedKey::ArrowRight), KeyState::Pressed);
    let plus = key(Key::Character("+".into()), KeyState::Pressed);
    let minus = key(Key::Character("-".into()), KeyState::Pressed);

    let (min, max) = (i64::MIN, i64::MAX);
    let cases = [
        ((min, min + 100), &left, false, (min, min + 100), "at min"),
        (
            (min, min + 100),
            &right,
            true,
            (min + 10, min + 110),
            "right from min",
        ),
        ((max - 100, max), &right, false, (max - 100, max), "at max"),
        (
            (max - 100, max),
            &left,
            true,
            (max - 110, max - 10),
            "left from max",
        ),
        ((50, 51), &plus, false, (50, 51), "1 ns wide"),
        ((min, max), &minus, false, (min, max), "every time"),
        ((min, max), &left, false, (min, max), "full range left"),
        ((min, max), &right, false, (min, max), "full range right"),
    ];
    for ((start, end), input, changed, expected, case) in cases {
        chart.chart.range =
            ChartRange::Fixed(Viewport::new(Timestamp(start), Timestamp(end)).unwrap());
        assert_eq!(chart.input(&graph, input, SIZE).unwrap(), changed, "{case}");
        assert_eq!(range(chart.moved_range()), Some(expected), "{case}");
    }
}

#[test]
fn keys_pan_and_zoom_in_open_time_on_sessions() {
    let mut graph = Graph::new();
    let times = vec![0, 10, 20, 30, 1000, 1010, 1020, 1030, 1040];
    let node = rows(&mut graph, times).unwrap();
    graph.step(Timestamp(0)).unwrap();
    let (chart_id, _) = chart(&mut graph, node, &["close"]).unwrap();
    let mut chart = ShownChart::new(chart_id);
    chart
        .view
        .set_sessions(sessions(&[(0, 40), (1000, 1050)]))
        .unwrap();

    let left = key(Key::Named(NamedKey::ArrowLeft), KeyState::Pressed);
    let right = key(Key::Named(NamedKey::ArrowRight), KeyState::Pressed);
    // 80 ns of open time, so one step is 8 ns of open time.
    assert!(chart.input(&graph, &left, SIZE).unwrap(), "Left");
    assert_eq!(range(chart.moved_range()), Some((-8, 1032)), "8 ns earlier");
    assert!(chart.input(&graph, &left, SIZE).unwrap(), "Left again");
    assert_eq!(
        range(chart.moved_range()),
        Some((-16, 1024)),
        "another 8 ns from a non-zero start"
    );
    assert!(chart.input(&graph, &right, SIZE).unwrap(), "Right");
    assert_eq!(range(chart.moved_range()), Some((-8, 1032)), "8 ns later");

    // Open time 10..70 (60 ns) starts above zero, so a tenth is 6 ns of open time.
    chart.chart.range = ChartRange::Fixed(Viewport::new(Timestamp(10), Timestamp(1030)).unwrap());
    assert!(
        chart.input(&graph, &right, SIZE).unwrap(),
        "Right from positive start"
    );
    assert_eq!(
        range(chart.moved_range()),
        Some((16, 1036)),
        "6 ns of open time later"
    );

    // Asymmetric sessions: 10 ns in the first and 70 ns in the second (80 ns open time, open
    // middle at 1030 ns, while wall middle 535 ns lies in the gap at open time 10 ns).
    let mut asymmetric = ShownChart::new(chart_id);
    asymmetric
        .view
        .set_sessions(sessions(&[(0, 10), (1000, 1070)]))
        .unwrap();
    asymmetric.chart.range =
        ChartRange::Fixed(Viewport::new(Timestamp(0), Timestamp(1070)).unwrap());
    let plus = key(Key::Character("+".into()), KeyState::Pressed);
    let minus = key(Key::Character("-".into()), KeyState::Pressed);
    assert!(
        asymmetric.input(&graph, &plus, SIZE).unwrap(),
        "+ zooms in around open middle"
    );
    assert_eq!(
        range(asymmetric.moved_range()),
        Some((8, 1062)),
        "64 ns of open time around 1030 ns"
    );
    assert!(
        asymmetric.input(&graph, &minus, SIZE).unwrap(),
        "- zooms back out"
    );
    assert_eq!(
        range(asymmetric.moved_range()),
        Some((0, 1070)),
        "back to 80 ns of open time"
    );
}

/// Measures each character as `char_width` pixels wide, with the given line ascent and descent.
struct FixedMeasure {
    char_width: f32,
    ascent: f32,
    descent: f32,
}

impl Measure for FixedMeasure {
    #[expect(
        clippy::cast_precision_loss,
        reason = "test label lengths are tiny and fit an f32 exactly"
    )]
    fn measure(&self, run: &Run<'_>) -> Metrics {
        Metrics {
            advance: run.content.chars().count() as f32 * self.char_width,
            ascent: self.ascent,
            descent: self.descent,
            boundaries: Vec::new(),
        }
    }
}

/// Measures each character as `run.size` pixels wide, so tests can see the size resolved from the
/// theme.
struct EmSquare;

impl Measure for EmSquare {
    #[expect(
        clippy::cast_precision_loss,
        reason = "test label lengths are tiny and fit an f32 exactly"
    )]
    fn measure(&self, run: &Run<'_>) -> Metrics {
        Metrics {
            advance: run.content.chars().count() as f32 * run.size,
            ascent: run.size * 0.75,
            descent: run.size * 0.25,
            boundaries: Vec::new(),
        }
    }
}

#[test]
fn an_axis_with_margins_draws_labels_and_hits_in_part_of_the_pane() {
    let (mut graph, rows) = graph(10, true).unwrap();
    let (chart_id, _) = chart(&mut graph, rows, &["close"]).unwrap();
    let mut panes = PaneLayout::default();
    let left = panes.add_axis(PANE, AxisSide::Left).unwrap();
    let axis = *panes.axis(left).unwrap();
    let margins = AxisMargins {
        top: 0.8,
        bottom: 0.0,
    };
    panes.set_axis(YAxis { margins, ..axis }).unwrap();
    let mut half = line(rows, "half", chart_id);
    half.placements[0].axis = left;
    graph.add_series(half).unwrap();
    let mut shown = ShownChart::with_panes(chart_id, panes);
    // The plot is 400 pixels tall, from 24 to 424, and its lowest fifth starts at 344.
    let size = Size::new(280, 448);
    let commands = shown.draw(&mut graph, size).unwrap();
    let ends: Vec<_> = lines(&commands)
        .iter()
        .map(|points| (points[0].y, points[9].y))
        .collect();
    assert_eq!(
        ends,
        [(424.0, 24.0), (424.0, 344.0)],
        "`close` fills the pane and `half` keeps to its lowest fifth"
    );
    // Labels left of the plot, without the time axis's below it.
    let labels: Vec<_> = placed_labels(&commands)
        .into_iter()
        .filter(|(_, origin)| origin.x < 24.0 && origin.y < 430.0)
        .collect();
    assert!(
        (1..=3).contains(&labels.len()),
        "as many labels as 80 pixels have room for: {labels:?}"
    );
    assert!(
        labels.iter().all(|(_, origin)| origin.y >= 344.0),
        "beside the lowest fifth: {labels:?}"
    );

    assert!(
        shown.view.hit(Point::new(224.0, 344.0)).is_some(),
        "the last row of `half` is hit where it is drawn"
    );
}

#[test]
fn a_point_reads_its_value_from_an_axis_with_margins() {
    let (mut graph, chart_id) = one_chart();
    let mut panes = PaneLayout::default();
    let axis = *panes.axis(AXIS).unwrap();
    let margins = AxisMargins {
        top: 0.0,
        bottom: 0.5,
    };
    panes.set_axis(YAxis { margins, ..axis }).unwrap();
    let mut shown = ShownChart::with_panes(chart_id, panes);
    shown.draw(&mut graph, SIZE).unwrap();
    // The axis runs from 10 at pixel 24 to 1 at 74, the middle of the pane.
    for (y, value) in [(24.0, 10.0), (74.0, 1.0)] {
        let found = point_at(&graph, &shown, 100.0, y).unwrap();
        assert_eq!(found.value, Some(value), "at pixel {y}");
    }

    let axis = *shown.chart.panes.axis(AXIS).unwrap();
    let wide = YAxis {
        y: YRange::Fixed(Span::new(1e-10, 1e10)),
        scale: AxisScale::Log,
        margins: AxisMargins {
            top: 0.95,
            bottom: 0.0,
        },
        ..axis
    };
    shown.chart.panes.set_axis(wide).unwrap();
    let found = point_at(&graph, &shown, 100.0, 24.0).unwrap();
    assert_eq!(found.value, None, "20 decades in 5 pixels, 95 pixels up");
}

/// A chart with `close` (`1.00..10.00`) on the right axis and `half` (`0.5..5`) on the left axis.
fn both_axes_chart() -> (Graph, ShownChart) {
    let mut graph = Graph::new();
    let description = NodeDescription {
        kind: "priced".into(),
        settings: Vec::new(),
        settings_version: 1,
    };
    let priced = graph.add_node(Box::new(Priced), description);
    let halves = rows(&mut graph, (0..10).map(|row| row * 10).collect()).unwrap();
    graph.step(Timestamp(0)).unwrap();
    let mut panes = PaneLayout::default();
    let left = panes.add_axis(PANE, AxisSide::Left).unwrap();
    let (chart_id, _) = chart(&mut graph, priced, &["close"]).unwrap();
    let mut half = line(halves, "half", chart_id);
    half.placements[0].axis = left;
    graph.add_series(half).unwrap();
    (graph, ShownChart::with_panes(chart_id, panes))
}

/// The width of `text` at `char_width` pixels per character.
fn text_width(text: &str, char_width: f32) -> f32 {
    let count = u16::try_from(text.chars().count()).expect("short label");
    f32::from(count) * char_width
}

/// The origin of the first axis label with text `wanted` in `commands`.
fn label_origin(commands: &[Command], wanted: &str) -> Point {
    placed_labels(commands)
        .into_iter()
        .find(|&(text, _)| text == wanted)
        .expect("axis label")
        .1
}

#[test]
fn a_measured_draw_sizes_axes_and_aligns_labels_to_the_measure() {
    let (mut graph, mut chart) = both_axes_chart();
    // The legend would move the scale, and with it the labels.
    chart.view.set_show_legend(false);
    let theme = Theme::default();

    // Right labels are "5.00" and "10.00" (5 chars); left label is "5" (1 char).
    // At 15px/char: right 75 + 12 = 87 -> stepped 88, left 15 + 12 = 27 -> stepped 32.
    // Plot: 32..192 (width 160).
    let narrow = FixedMeasure {
        char_width: 15.0,
        ascent: 9.0,
        descent: 3.0,
    };
    let commands = chart
        .draw_measured(&mut graph, SIZE, &theme, &narrow)
        .unwrap();
    let clip_rect = clips(&commands).first().expect("a series clip").0;
    assert!(
        (clip_rect.x - 32.0).abs() < 1e-3 && (clip_rect.width - 160.0).abs() < 1e-3,
        "plot x follows measured left and right axes: {clip_rect:?}"
    );
    let right_ten = label_origin(&commands, "10.00");
    assert!(
        (right_ten.x - 198.0).abs() < 1e-3 && (right_ten.y - 27.0).abs() < 1e-3,
        "right label sits LABEL_GAP past plot edge, centred by ascent/descent: {right_ten:?}"
    );
    let left_five = label_origin(&commands, "5");
    assert!(
        (left_five.x - 11.0).abs() < 1e-3,
        "left label right-aligns to plot edge: {left_five:?}"
    );
    let first_time = placed_labels(&commands)
        .into_iter()
        .find(|&(_, origin)| (origin.y - 139.0).abs() < 1e-3)
        .expect("first time label");
    let expected_time_x = 32.0 - text_width(first_time.0, 15.0) / 2.0;
    assert!(
        (first_time.1.x - expected_time_x).abs() < 1e-3,
        "time label centres on its tick: {first_time:?}"
    );

    // Wider font (20px/char): right gutter = 112, left gutter = 32. Plot: 32..168 (width 136).
    let wide = FixedMeasure {
        char_width: 20.0,
        ascent: 12.0,
        descent: 4.0,
    };
    let wider = chart
        .draw_measured(&mut graph, SIZE, &theme, &wide)
        .unwrap();
    let wider_clip = clips(&wider).first().expect("a series clip").0;
    assert!(
        (wider_clip.x - 32.0).abs() < 1e-3 && (wider_clip.width - 136.0).abs() < 1e-3,
        "wider font widens both axes and narrows the plot: {wider_clip:?}"
    );
    let wider_ten = label_origin(&wider, "10.00");
    assert!(
        (wider_ten.x - 174.0).abs() < 1e-3 && (wider_ten.y - 28.0).abs() < 1e-3,
        "right label shifts left and adjusts baseline: {wider_ten:?}"
    );
}

#[test]
fn overlapping_time_labels_are_skipped_when_measured() {
    let (mut graph, mut chart, _) = shown(10, &["close"]);
    let area = Area {
        x: Span::new(0.0, 1080.0),
        y: Span::new(0.0, 448.0),
    };
    let unmeasured = chart.draw_in(&mut graph, area).unwrap();
    let unmeasured_times: Vec<_> = placed_labels(&unmeasured)
        .into_iter()
        .filter(|&(_, origin)| origin.y > 430.0)
        .collect();
    assert_eq!(unmeasured_times.len(), 10, "ten ticks unmeasured");

    let theme = Theme::default();
    // 25px per char makes 8-char time labels 200px wide on ~100px tick spacing.
    let wide = FixedMeasure {
        char_width: 25.0,
        ascent: 9.0,
        descent: 3.0,
    };
    let charts = [chart.id];
    chart
        .series
        .before_frame(&mut graph, &mut chart.kinds, &charts);
    let measured = chart
        .view
        .draw_in_measured(
            (&graph, &mut chart.series),
            (chart.id, &chart.chart),
            area,
            (&theme, &wide),
        )
        .unwrap();
    let measured_times: Vec<_> = placed_labels(&measured)
        .into_iter()
        .filter(|&(_, origin)| origin.y > 430.0)
        .collect();
    assert!(
        measured_times.len() < unmeasured_times.len() && measured_times.len() >= 2,
        "overlapping time labels are dropped: {measured_times:?}"
    );
    for pair in measured_times.windows(2) {
        let (prev_text, prev_origin) = pair[0];
        let (_, next_origin) = pair[1];
        let prev_right = prev_origin.x + text_width(prev_text, 25.0);
        assert!(
            next_origin.x >= prev_right + super::LABEL_GAP - 1e-3,
            "kept time labels never overlap: {pair:?}"
        );
    }
}

#[test]
fn time_label_overlap_checks_exact_label_gap() {
    struct ConstWidth(f32);
    impl Measure for ConstWidth {
        fn measure(&self, run: &Run<'_>) -> Metrics {
            let advance = if run.content.len() <= 2 { 6.0 } else { self.0 };
            Metrics {
                advance,
                ascent: 9.0,
                descent: 3.0,
                boundaries: Vec::new(),
            }
        }
    }

    // 10 ticks across plot width 900px (100px tick spacing) with right gutter clamped to
    // MARGIN = 24px (area 0..948 -> plot 24..924).
    let (mut graph, mut chart, _) = shown(10, &["close"]);
    let theme = Theme::default();
    let charts = [chart.id];
    chart
        .series
        .before_frame(&mut graph, &mut chart.kinds, &charts);
    let exact_area = Area {
        x: Span::new(0.0, 948.0),
        y: Span::new(0.0, 448.0),
    };

    for (label, width, expected) in [("at gap", 94.0, 10), ("under gap", 96.0, 5)] {
        let measure = ConstWidth(width);
        let drawn = chart
            .view
            .draw_in_measured(
                (&graph, &mut chart.series),
                (chart.id, &chart.chart),
                exact_area,
                (&theme, &measure),
            )
            .unwrap();
        let times: Vec<_> = placed_labels(&drawn)
            .into_iter()
            .filter(|&(_, origin)| origin.y > 430.0)
            .collect();
        assert_eq!(times.len(), expected, "{label}: {times:?}");
    }
}

#[test]
fn measured_axis_widths_apply_to_input_crosshair_and_point_at() {
    let (mut graph, mut chart, _) = shown(10, &["close"]);
    let theme = Theme::default();
    // Right labels are "5" and "10" (2 chars). At 35px/char -> 70 + 12 = 82 -> stepped 88px, so
    // the plot spans 24..192 (instead of unmeasured 24..224).
    let wide = FixedMeasure {
        char_width: 35.0,
        ascent: 9.0,
        descent: 3.0,
    };
    chart
        .draw_measured(&mut graph, SIZE, &theme, &wide)
        .unwrap();

    // x = 210 is inside unmeasured 24..224, but over the widened right axis 192..280.
    chart
        .input(&graph, &pointer(PointerAction::Moved, 210.0, 60.0), SIZE)
        .unwrap();
    assert_eq!(
        chart
            .view
            .crosshair_time(&graph, (chart.id, &chart.chart), SIZE.area())
            .unwrap(),
        None,
        "pointer over widened right axis has no crosshair"
    );
    assert_eq!(
        point_at(&graph, &chart, 210.0, 60.0),
        None,
        "point over widened right axis is outside the plot"
    );

    // x = 192 is the right edge of the measured plot -> last row at 90 ns.
    chart
        .input(&graph, &pointer(PointerAction::Moved, 192.0, 60.0), SIZE)
        .unwrap();
    assert_eq!(
        chart
            .view
            .crosshair_time(&graph, (chart.id, &chart.chart), SIZE.area())
            .unwrap(),
        Some(Timestamp(90)),
        "right edge of measured plot snaps to last row"
    );
    assert_eq!(
        point_at(&graph, &chart, 192.0, 60.0).map(|found| found.time),
        Some(Timestamp(90)),
        "point_at at measured right edge reads last row"
    );

    // Switching back to unmeasured draw restores the default 56px axis width.
    chart.draw(&mut graph, SIZE).unwrap();
    assert!(
        point_at(&graph, &chart, 210.0, 60.0).is_some(),
        "unmeasured draw resets axis widths"
    );
}

#[test]
fn non_positive_or_non_finite_measurements_fall_back_to_defaults() {
    let (mut graph, mut chart, _) = shown(10, &["close"]);
    let expected = chart.draw(&mut graph, SIZE).unwrap();
    let theme = Theme::default();
    let cases = [
        ("zero", 0.0, 0.0, 0.0),
        ("negative", -5.0, -2.0, -1.0),
        ("nan", f32::NAN, f32::NAN, f32::NAN),
        ("infinity", f32::INFINITY, f32::INFINITY, f32::INFINITY),
        ("infinite ascent", 0.0, f32::INFINITY, 3.0),
    ];
    for (case, char_width, ascent, descent) in cases {
        let bad = FixedMeasure {
            char_width,
            ascent,
            descent,
        };
        let commands = chart.draw_measured(&mut graph, SIZE, &theme, &bad).unwrap();
        assert_eq!(
            commands, expected,
            "{case}: falls back to unmeasured layout"
        );
    }

    let inf_descent = FixedMeasure {
        char_width: 0.0,
        ascent: 9.0,
        descent: f32::INFINITY,
    };
    let cmds = chart
        .draw_measured(&mut graph, SIZE, &theme, &inf_descent)
        .unwrap();
    let ten = label_origin(&cmds, "10");
    assert!(
        (ten.y - (24.0 + super::LABEL_DROP)).abs() < 1e-3,
        "infinite descent falls back to LABEL_DROP: {ten:?}"
    );

    // A narrow positive width below MARGIN - 2 * LABEL_GAP (12px) still reserves MARGIN (24px).
    // "10" (2 chars) at 3px/char = 6px -> 6 + 12 = 18px -> clamped to 24px -> plot width 232px.
    let tiny = FixedMeasure {
        char_width: 3.0,
        ascent: 9.0,
        descent: 3.0,
    };
    let commands = chart
        .draw_measured(&mut graph, SIZE, &theme, &tiny)
        .unwrap();
    let clip_rect = clips(&commands).first().expect("tiny clip").0;
    assert!(
        (clip_rect.width - 232.0).abs() < 1e-3,
        "measured axis width never shrinks below MARGIN: {clip_rect:?}"
    );
}

#[test]
fn a_measured_draw_with_no_room_draws_the_legend_inside_the_area() {
    let (mut graph, mut chart, _) = shown(10, &["close"]);
    let theme = Theme::default();
    // Labels 300px wide leave no horizontal room on a 280px chart.
    let huge = FixedMeasure {
        char_width: 150.0,
        ascent: 9.0,
        descent: 3.0,
    };
    let narrow = chart
        .draw_measured(&mut graph, SIZE, &theme, &huge)
        .unwrap();
    assert_eq!(narrow.len(), 2, "only background and legend: {narrow:?}");
    let Some(Command::Text { origin, .. }) = narrow.last() else {
        panic!("expected legend text: {narrow:?}");
    };
    assert!(
        origin.x >= 24.0,
        "legend stays inside left margin even when right axis exceeds width: {origin:?}"
    );

    let short = chart
        .draw_measured(&mut graph, Size::new(280, 48), &theme, &huge)
        .unwrap();
    assert_eq!(short.len(), 2, "too short gets legend alone: {short:?}");
}

#[test]
fn measured_labels_use_the_themes_resolved_label_size() {
    let (mut graph, mut chart, _) = shown(10, &["close"]);
    let default_theme = Theme::default();
    let mut layer = Layer::new("large");
    layer.set(LengthToken::TextXs, Value::parse("20").unwrap());
    let large_theme = Theme::default().with(layer);

    // "10" (2 chars): at TextXs = 10 -> 20 + 12 = 32 -> plot width 280 - 24 - 32 = 224.
    let default_cmds = chart
        .draw_measured(&mut graph, SIZE, &default_theme, &EmSquare)
        .unwrap();
    // "10" (2 chars): at TextXs = 20 -> 40 + 12 = 52 -> stepped 56 -> plot width 280 - 24 - 56 = 200.
    let large_cmds = chart
        .draw_measured(&mut graph, SIZE, &large_theme, &EmSquare)
        .unwrap();
    // Switching back to TextXs = 10 re-fits immediately without waiting for the shrink delay.
    let restored_cmds = chart
        .draw_measured(&mut graph, SIZE, &default_theme, &EmSquare)
        .unwrap();
    let default_clip = clips(&default_cmds).first().expect("default clip").0;
    let large_clip = clips(&large_cmds).first().expect("large clip").0;
    let restored_clip = clips(&restored_cmds).first().expect("restored clip").0;
    assert!(
        (default_clip.width - 224.0).abs() < 1e-3
            && (large_clip.width - 200.0).abs() < 1e-3
            && (restored_clip.width - 224.0).abs() < 1e-3,
        "axis width scales with theme TextXs and re-fits on theme shrink: \
         default={default_clip:?}, large={large_clip:?}, restored={restored_clip:?}"
    );
}

/// A source node that emits a fixed `Dataset` once.
#[derive(Debug)]
struct FixedDataset(Dataset);

impl Node for FixedDataset {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![self.0.schema()]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[NodeInput<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![vec![Change::Reset(self.0.clone())]])
    }
}

/// A series instance that binds a fixed `Bound` and draws no plot shapes, for legend tests.
struct FixedSeries(Bound);

impl SeriesInstance for FixedSeries {
    fn bind(&mut self, _settings: &[u8], _outputs: &[Schema]) -> Result<Bound, String> {
        Ok(self.0.clone())
    }

    fn keeps_rows(&self) -> bool {
        false
    }

    fn feed(&mut self, _changes: &[Vec<Change>]) -> Result<(), String> {
        Ok(())
    }

    fn draw(
        &mut self,
        _settings: &[u8],
        _inputs: &[&Dataset],
        _frame: &Frame,
    ) -> Result<Drawn, String> {
        Ok(Drawn::default())
    }
}

/// Starts a [`FixedSeries`] by kind name, delegating `"line"` to [`crate::testing::Kinds`].
struct NamedKinds(Vec<(&'static str, Bound)>);

impl SeriesKinds for NamedKinds {
    fn start(&mut self, kind: &str) -> Option<Result<Box<dyn SeriesInstance>, String>> {
        if let Some((_, bound)) = self.0.iter().find(|(name, _)| *name == kind) {
            return Some(Ok(Box::new(FixedSeries(bound.clone()))));
        }
        crate::testing::Kinds.start(kind)
    }
}

/// Every legend text command (not an axis label or a tag), asserting the legend's font and size.
fn legend_items(commands: &[Command]) -> Vec<(&str, Paint, Point)> {
    commands
        .iter()
        .filter_map(|command| {
            let Command::Text {
                origin,
                content,
                size,
                color,
                font,
                ..
            } = command
            else {
                return None;
            };
            // The text of an axis label or of the crosshair's tags.
            if [super::LABEL_COLOR, ColorToken::OnAccent.into()].contains(color) {
                return None;
            }
            assert_eq!(*size, super::LABEL_SIZE, "legend size for {content:?}");
            assert_eq!(*font, FontToken::Ui.into(), "legend font for {content:?}");
            Some((content.as_str(), *color, *origin))
        })
        .collect()
}

/// An OHLC dataset with `rows` as `(time_ns, [open, high, low, close])` and optional `low` validity.
fn ohlc_dataset(rows: &[(i64, [f64; 4])], low_valid: Option<&[bool]>) -> Dataset {
    let times = rows.iter().map(|&(t, _)| Timestamp(t)).collect();
    let col = |i: usize| rows.iter().map(|&(_, v)| v[i]).collect();
    let low = match low_valid {
        Some(valid) => Column::with_validity(
            "low",
            ColumnValues::F64(col(2)),
            Validity::from_bools(valid.iter().copied()),
        ),
        None => Column::new("low", ColumnValues::F64(col(2))),
    };
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("open", ColumnValues::F64(col(0))),
            Column::new("high", ColumnValues::F64(col(1))),
            low,
            Column::new("close", ColumnValues::F64(col(3))),
        ],
        Some("time"),
    )
    .unwrap()
}

/// A `Bound` over `schema` fitting `high` and `low` with the given `(column, label, paint)` legend.
fn legend_bound(schema: Schema, entries: &[(&str, &str, Paint)]) -> Bound {
    Bound {
        inputs: vec![schema],
        fit: AxisFit {
            columns: vec![
                FitColumn {
                    input: 0,
                    column: "high".into(),
                },
                FitColumn {
                    input: 0,
                    column: "low".into(),
                },
            ],
            include: Vec::new(),
        },
        legend: entries
            .iter()
            .map(|&(column, label, paint)| LegendValue {
                input: 0,
                column: column.into(),
                label: label.into(),
                paint,
            })
            .collect(),
    }
}

/// A harness holding a graph, a chart and custom `NamedKinds` for legend tests.
struct LegendHarness {
    graph: Graph,
    view: ChartView,
    id: ChartId,
    chart: Chart,
    series: SeriesInstances,
    kinds: NamedKinds,
}

impl LegendHarness {
    fn new(
        dataset: Dataset,
        kind_bounds: Vec<(&'static str, Bound)>,
        placed_kinds: &[(&str, &[u8])],
    ) -> Self {
        let mut graph = Graph::new();
        let desc = NodeDescription {
            kind: "fixed".into(),
            settings: Vec::new(),
            settings_version: 1,
        };
        let node = graph.add_node(Box::new(FixedDataset(dataset)), desc);
        graph.step(Timestamp(0)).unwrap();
        let window = WindowId(1);
        graph.add_window(window);
        let id = graph
            .add_chart(ChartState {
                symbol: String::new(),
                timeframe: String::new(),
                window,
            })
            .unwrap();
        for &(kind, settings) in placed_kinds {
            graph
                .add_series(Series {
                    kind: kind.into(),
                    settings_version: None,
                    settings: settings.to_vec(),
                    inputs: vec![node.output(0)],
                    owner: None,
                    placements: vec![Placement {
                        chart: id,
                        pane: PANE,
                        axis: AXIS,
                    }],
                })
                .unwrap();
        }
        Self {
            graph,
            view: without_last_values(),
            id,
            chart: Chart {
                range: ChartRange::All,
                panes: PaneLayout::default(),
                link: None,
            },
            series: SeriesInstances::new(),
            kinds: NamedKinds(kind_bounds),
        }
    }

    fn draw(&mut self, size: Size) -> Vec<Command> {
        let charts = [self.id];
        self.series
            .before_frame(&mut self.graph, &mut self.kinds, &charts);
        self.view
            .draw(&self.graph, &mut self.series, (self.id, &self.chart), size)
            .unwrap()
    }

    fn draw_measured(&mut self, size: Size, theme: &Theme, measure: &dyn Measure) -> Vec<Command> {
        let charts = [self.id];
        self.series
            .before_frame(&mut self.graph, &mut self.kinds, &charts);
        self.view
            .draw_measured(
                (&self.graph, &mut self.series),
                (self.id, &self.chart),
                size,
                (theme, measure),
            )
            .unwrap()
    }
}

const OHLC_PAINTS: [Paint; 4] = [
    Paint::Token(ColorToken::Up),
    Paint::Token(ColorToken::Series1),
    Paint::Token(ColorToken::Down),
    Paint::Token(ColorToken::Series2),
];

/// Two-row OHLC chart with four distinct legend paints: row 0 = 10/12/9/11, row 1 = 100/105/98/103.
fn ohlc_harness() -> LegendHarness {
    let dataset = ohlc_dataset(
        &[
            (0, [10.0, 12.0, 9.0, 11.0]),
            (10, [100.0, 105.0, 98.0, 103.0]),
        ],
        None,
    );
    let bound = legend_bound(
        dataset.schema(),
        &[
            ("open", "O", OHLC_PAINTS[0]),
            ("high", "H", OHLC_PAINTS[1]),
            ("low", "L", OHLC_PAINTS[2]),
            ("close", "C", OHLC_PAINTS[3]),
        ],
    );
    LegendHarness::new(dataset, vec![("ohlc", bound)], &[("ohlc", b"")])
}

#[test]
fn measured_legend_draws_each_value_in_its_own_paint_side_by_side() {
    let mut harness = ohlc_harness();
    let theme = Theme::default();
    let measure = FixedMeasure {
        char_width: 10.0,
        ascent: 9.0,
        descent: 3.0,
    };
    let commands = harness.draw_measured(SIZE, &theme, &measure);
    // "O 100" (50px) + " " (10px) -> 88; "H 105" (50px) + 10px -> 148; "L 98" (40px) + 10px -> 198.
    assert_eq!(
        legend_items(&commands),
        [
            ("O 100", OHLC_PAINTS[0], Point::new(28.0, 37.0)),
            ("H 105", OHLC_PAINTS[1], Point::new(88.0, 37.0)),
            ("L 98", OHLC_PAINTS[2], Point::new(148.0, 37.0)),
            ("C 103", OHLC_PAINTS[3], Point::new(198.0, 37.0)),
        ],
        "each legend value gets its own paint and advances by piece + space width"
    );
}

#[test]
fn measured_legend_follows_crosshair_row_and_theme_label_size() {
    let mut harness = ohlc_harness();
    let measure = FixedMeasure {
        char_width: 10.0,
        ascent: 9.0,
        descent: 3.0,
    };
    let default_theme = Theme::default();
    let mut layer = Layer::new("large");
    layer.set(LengthToken::TextXs, Value::parse("20").unwrap());
    let large_theme = Theme::default().with(layer);

    let large = harness.draw_measured(SIZE, &large_theme, &EmSquare);
    // At TextXs = 20px: "O 100" = 100px, " " = 20px -> "H 105" at 148, "L 98" at 268, "C 103" at 368.
    // A line is 24 pixels, 20 of text and 4 of space, with 13 of 14 parts above its baseline.
    let baseline = 24.0 + 24.0 * (13.0 / 14.0);
    assert_eq!(
        legend_items(&large),
        [
            ("O 100", OHLC_PAINTS[0], Point::new(28.0, baseline)),
            ("H 105", OHLC_PAINTS[1], Point::new(148.0, baseline)),
            ("L 98", OHLC_PAINTS[2], Point::new(268.0, baseline)),
            ("C 103", OHLC_PAINTS[3], Point::new(368.0, baseline)),
        ],
        "legend advances scale with the theme's resolved TextXs size"
    );

    // Move pointer to the left edge of the plot (row 0: 10/12/9/11).
    harness
        .view
        .input(
            &harness.graph,
            (harness.id, &mut harness.chart),
            &pointer(PointerAction::Moved, 24.0, 60.0),
            SIZE,
        )
        .unwrap();
    let at_row_0 = harness.draw_measured(SIZE, &default_theme, &measure);
    assert_eq!(
        legend_items(&at_row_0),
        [
            ("O 10", OHLC_PAINTS[0], Point::new(28.0, 37.0)),
            ("H 12", OHLC_PAINTS[1], Point::new(78.0, 37.0)),
            ("L 9", OHLC_PAINTS[2], Point::new(128.0, 37.0)),
            ("C 11", OHLC_PAINTS[3], Point::new(168.0, 37.0)),
        ],
        "shorter values at row 0 tighten x positions without overlap"
    );
}

/// `harness` with its series titled `name` and `detail`.
fn titled(mut harness: LegendHarness, name: &str, detail: &str) -> LegendHarness {
    let (id, _) = harness.graph.series_in_order().next().unwrap();
    let title = LegendTitle {
        name: name.into(),
        detail: detail.into(),
    };
    harness.series.set_legend_titles(vec![(id, title.clone())]);
    assert_eq!(harness.series.legend_title(id), Some(&title));
    assert_eq!(harness.series.legend_title(SeriesId(99)), None);
    harness
}

/// The marks before the legend's titles: their paint and their two ends.
fn legend_marks(commands: &[Command]) -> Vec<(Paint, [Point; 2])> {
    let mut marks = Vec::new();
    for command in commands {
        if let Command::Segments { stroke, segments } = command
            && stroke.width == LengthToken::LineWidth.into()
        {
            marks.extend(segments.iter().map(|&ends| (stroke.color, ends)));
        }
    }
    marks
}

/// Ten pixels for each character.
const TEN_PIXELS: FixedMeasure = FixedMeasure {
    char_width: 10.0,
    ascent: 9.0,
    descent: 3.0,
};

/// A chart of `lines` line series of one column of closes, 1 and then 103.
fn close_lines(lines: usize) -> LegendHarness {
    let dataset = ohlc_dataset(&[(0, [1.0; 4]), (10, [103.0; 4])], None);
    LegendHarness::new(dataset, Vec::new(), &vec![("line", &b"close"[..]); lines])
}

/// The contents of the legend's texts on a draw of ten pixels a character.
fn legend_contents(harness: &mut LegendHarness) -> Vec<String> {
    let commands = harness.draw_measured(SIZE, &Theme::default(), &TEN_PIXELS);
    let items = legend_items(&commands);
    items.iter().map(|item| String::from(item.0)).collect()
}

#[test]
fn a_titled_legend_row_has_a_mark_the_name_the_detail_and_the_value() {
    let mut harness = titled(close_lines(1), "EMA", "20");
    let commands = harness.draw_measured(SIZE, &Theme::default(), &TEN_PIXELS);
    let line = Paint::Token(ColorToken::Line);
    // The row starts at pixel 28 with its baseline at 37, and the text 1.4 times 14 pixels
    // further. A character is 10 pixels wide, and so is each space.
    let start = 28.0 + 14.0 * 1.4;
    assert_eq!(
        legend_items(&commands),
        [
            ("EMA", ColorToken::Text.into(), Point::new(start, 37.0)),
            (
                "20",
                ColorToken::TextMuted.into(),
                Point::new(start + 40.0, 37.0)
            ),
            ("103", line, Point::new(start + 70.0, 37.0)),
        ],
        "the value without its column's name"
    );
    assert_eq!(
        legend_marks(&commands),
        [(line, [Point::new(28.0, 34.0), Point::new(42.0, 34.0)])],
        "a mark 14 pixels long, half of 9 less 3 above the baseline"
    );

    let commands = harness.draw(SIZE);
    assert_eq!(
        legend_items(&commands),
        [("EMA 20 103", line, Point::new(start, 37.0))],
        "unmeasured, one text in the series' colour"
    );
    assert_eq!(
        legend_marks(&commands),
        [(line, [Point::new(28.0, 33.0), Point::new(42.0, 33.0)])],
        "4 pixels above the baseline"
    );
}

/// The contents and weights of the legend's texts, without the axis labels.
fn legend_weights(commands: &[Command]) -> Vec<(&str, Weight)> {
    let mut texts = Vec::new();
    for command in commands {
        if let Command::Text {
            content,
            color,
            weight,
            ..
        } = command
            && *color != super::LABEL_COLOR
        {
            texts.push((content.as_str(), *weight));
        }
    }
    texts
}

/// Ten pixels for each character, and 12 at a weight of 500.
struct WideNames;

impl Measure for WideNames {
    fn measure(&self, run: &Run<'_>) -> Metrics {
        let char_width = if run.weight == Weight::Number(500) {
            12.0
        } else {
            10.0
        };
        FixedMeasure {
            char_width,
            ..TEN_PIXELS
        }
        .measure(run)
    }
}

#[test]
fn a_titles_name_is_drawn_and_measured_in_the_label_weight() {
    let label = Weight::Token(WeightToken::Label);
    let text = Weight::Token(WeightToken::Text);
    // The detail has the name's text, so a width kept for one weight would show in the other.
    let mut harness = titled(close_lines(1), "20", "20");
    let commands = harness.draw_measured(SIZE, &Theme::default(), &WideNames);
    assert_eq!(
        legend_weights(&commands),
        [("20", label), ("20", text), ("103", text)]
    );
    let starts: Vec<f32> = legend_items(&commands)
        .iter()
        .map(|item| item.2.x)
        .collect();
    let start = 28.0 + 14.0 * 1.4;
    assert_eq!(
        starts,
        [start, start + 24.0 + 10.0, start + 34.0 + 20.0 + 10.0]
    );
    assert_eq!(
        legend_weights(&harness.draw(SIZE)),
        [("20 20 103", text)],
        "unmeasured, one text"
    );

    let mut nameless = titled(close_lines(1), "", "20");
    let commands = nameless.draw_measured(SIZE, &Theme::default(), &WideNames);
    assert_eq!(legend_weights(&commands), [("20", text), ("103", text)]);
    let mut untitled = ohlc_harness();
    let commands = untitled.draw_measured(SIZE, &Theme::default(), &WideNames);
    let weights = legend_weights(&commands);
    assert_eq!(weights.len(), 4);
    assert!(weights.iter().all(|&(_, weight)| weight == text));
}

#[test]
fn an_empty_detail_leaves_no_gap() {
    let mut harness = titled(close_lines(1), "VWAP", "");
    assert_eq!(legend_contents(&mut harness), ["VWAP", "103"]);
}

#[test]
fn an_untitled_row_has_its_label_and_no_mark() {
    let mut harness = close_lines(1);
    assert_eq!(legend_contents(&mut harness), ["close 103"]);
    assert_eq!(legend_marks(&harness.draw(SIZE)), []);
}

/// The title `MACD` and `detail`.
fn macd(detail: &str) -> LegendTitle {
    LegendTitle {
        name: "MACD".into(),
        detail: detail.into(),
    }
}

/// A chart of a node's `columns`, each drawn as a line titled `MACD 9`.
fn macd_lines(columns: &[&str]) -> LegendHarness {
    let dataset = ohlc_dataset(&[(0, [1.0; 4]), (10, [100.0, 105.0, 98.0, 103.0])], None);
    let lines: Vec<_> = columns
        .iter()
        .map(|name| ("line", name.as_bytes()))
        .collect();
    let mut harness = LegendHarness::new(dataset, Vec::new(), &lines);
    title_all(&mut harness);
    harness
}

/// Titles every series of `harness` `MACD 9`.
fn title_all(harness: &mut LegendHarness) {
    let ids = harness.graph.series_in_order().map(|(id, _)| id);
    let titles = ids.map(|id| (id, macd("9"))).collect();
    harness.series.set_legend_titles(titles);
}

/// Adds a second node to `harness` with the same outputs, each of its `columns` drawn as a line
/// with the title of the others.
fn add_same_indicator(harness: &mut LegendHarness, columns: &[&str]) -> Vec<SeriesId> {
    let (_, first) = harness.graph.series_in_order().next().unwrap();
    let first = first.clone();
    let dataset = harness.graph.output(first.inputs[0]).unwrap().clone();
    let description = harness.graph.description(first.inputs[0].node).unwrap();
    let node = harness
        .graph
        .add_node(Box::new(FixedDataset(dataset)), description.clone());
    harness.graph.step(Timestamp(0)).unwrap();
    let added = columns.iter().map(|column| {
        let series = Series {
            settings: column.as_bytes().to_vec(),
            inputs: vec![node.output(0)],
            ..first.clone()
        };
        harness.graph.add_series(series).unwrap()
    });
    let added = added.collect();
    title_all(harness);
    added
}

#[test]
fn the_lines_of_one_indicator_keep_their_labels() {
    let mut harness = macd_lines(&["close", "high"]);
    assert_eq!(
        legend_contents(&mut harness),
        ["MACD", "9", "close 103", "MACD", "9", "high 105"]
    );
    let ids: Vec<_> = harness.graph.series_in_order().map(|(id, _)| id).collect();
    let apart = vec![(ids[0], macd("9")), (ids[1], macd("20"))];
    harness.series.set_legend_titles(apart);
    assert_eq!(
        legend_contents(&mut harness),
        ["MACD", "9", "103", "MACD", "20", "105"],
        "titles that tell the lines apart"
    );

    // The second line moves to another chart, with the first one's title.
    let window = harness.graph.windows().next().unwrap();
    let other = harness
        .graph
        .add_chart(ChartState {
            symbol: String::new(),
            timeframe: String::new(),
            window,
        })
        .unwrap();
    let mut moved = harness.graph.series(ids[1]).unwrap().clone();
    moved.placements[0].chart = other;
    harness.graph.set_series(ids[1], moved).unwrap();
    title_all(&mut harness);
    assert_eq!(
        legend_contents(&mut harness),
        ["MACD", "9", "103"],
        "a series on another chart doesn't count"
    );
}

#[test]
fn a_preview_of_the_same_indicator_leaves_the_rows_of_the_first_as_they_were() {
    for (columns, rows) in [
        (&["close"][..], &["MACD", "9", "103"][..]),
        (
            &["close", "high"],
            &["MACD", "9", "close 103", "MACD", "9", "high 105"],
        ),
    ] {
        let mut harness = macd_lines(columns);
        assert_eq!(legend_contents(&mut harness), rows, "before the preview");
        let preview = add_same_indicator(&mut harness, columns);
        assert_eq!(
            legend_contents(&mut harness),
            [rows, rows].concat(),
            "both have the same rows while the preview shows"
        );
        for id in preview {
            harness.graph.remove_series(id).unwrap();
        }
        assert_eq!(legend_contents(&mut harness), rows, "after the preview");
    }
}

#[test]
fn another_nodes_row_doesnt_count_even_if_its_label_differs() {
    let mut harness = macd_lines(&["close"]);
    add_same_indicator(&mut harness, &["high"]);
    assert_eq!(
        legend_contents(&mut harness),
        ["MACD", "9", "103", "MACD", "9", "105"],
        "each row is the only one of its node"
    );
}

#[test]
fn a_column_drawn_twice_has_no_label_because_both_rows_would_have_the_same() {
    let mut harness = macd_lines(&["close", "close"]);
    assert_eq!(
        legend_contents(&mut harness),
        ["MACD", "9", "103", "MACD", "9", "103"]
    );
    let mut harness = macd_lines(&["close", "close", "high"]);
    assert_eq!(
        legend_contents(&mut harness),
        [
            "MACD",
            "9",
            "close 103",
            "MACD",
            "9",
            "close 103",
            "MACD",
            "9",
            "high 105"
        ],
        "a third line with another label"
    );
}

#[test]
fn untitled_rows_of_two_nodes_keep_their_labels() {
    let mut harness = macd_lines(&["close"]);
    add_same_indicator(&mut harness, &["close"]);
    harness.series.set_legend_titles(Vec::new());
    assert_eq!(legend_contents(&mut harness), ["close 103", "close 103"]);
}

#[test]
fn a_titled_row_of_several_values_keeps_their_labels_and_takes_the_main_ones_colour() {
    let mut harness = titled(ohlc_harness(), "Bars", "");
    assert_eq!(
        legend_contents(&mut harness),
        ["Bars", "O 100", "H 105", "L 98", "C 103"]
    );
    let marks: Vec<_> = legend_marks(&harness.draw(SIZE))
        .iter()
        .map(|mark| mark.0)
        .collect();
    assert_eq!(marks, [OHLC_PAINTS[3]], "the colour of the main value");
}

#[test]
fn a_titled_series_without_values_has_no_row() {
    let dataset = ohlc_dataset(&[(0, [1.0; 4]), (10, [103.0; 4])], None);
    let blank = legend_bound(dataset.schema(), &[]);
    let harness = LegendHarness::new(dataset, vec![("blank", blank)], &[("blank", b"")]);
    let mut harness = titled(harness, "Signals", "14");
    assert_eq!(legend_contents(&mut harness), [""; 0]);
    assert_eq!(legend_marks(&harness.draw(SIZE)), []);
}

#[test]
fn unmeasured_legend_emits_one_text_in_first_paint() {
    let mut harness = ohlc_harness();
    let unmeasured = harness.draw(SIZE);
    assert_eq!(
        legend_items(&unmeasured),
        [(
            "O 100 H 105 L 98 C 103",
            OHLC_PAINTS[0],
            Point::new(28.0, 37.0),
        )],
        "unmeasured draw keeps single text in the first value's paint"
    );
    let area = Area {
        x: Span::new(100.0, 380.0),
        y: Span::new(50.0, 198.0),
    };
    let in_area = harness
        .view
        .draw_in(
            &harness.graph,
            &mut harness.series,
            (harness.id, &harness.chart),
            area,
        )
        .unwrap();
    assert_eq!(
        legend_items(&in_area),
        [(
            "O 100 H 105 L 98 C 103",
            OHLC_PAINTS[0],
            Point::new(128.0, 87.0),
        )],
        "unmeasured draw_in shifts single text to the area's pane corner"
    );
}

#[test]
fn single_value_measured_legend_emits_one_text_without_measuring_separator() {
    struct RecordingMeasure(RefCell<Vec<String>>);
    impl Measure for RecordingMeasure {
        fn measure(&self, run: &Run<'_>) -> Metrics {
            self.0.borrow_mut().push(String::from(run.content));
            Metrics {
                advance: 10.0,
                ascent: 9.0,
                descent: 3.0,
                boundaries: Vec::new(),
            }
        }
    }
    let (mut graph, mut single, _) = shown(10, &["close"]);
    let recorded = RecordingMeasure(RefCell::new(Vec::new()));
    let measured = single
        .draw_measured(&mut graph, SIZE, &Theme::default(), &recorded)
        .unwrap();
    assert_eq!(
        legend_items(&measured),
        [(
            "close 10",
            Paint::Token(ColorToken::Line),
            Point::new(28.0, 37.0),
        )],
        "single-value legend keeps its own paint"
    );
    assert!(
        !recorded.0.borrow().iter().any(|text| text == " "),
        "single-value legend does not measure the separator: {:?}",
        recorded.0.borrow()
    );
}

/// A 10px/char measure for legend tests.
const TEN_PX: FixedMeasure = FixedMeasure {
    char_width: 10.0,
    ascent: 9.0,
    descent: 3.0,
};

#[test]
fn measured_legend_handles_missing_values_in_their_own_paints() {
    let dataset = ohlc_dataset(&[(0, [100.0, f64::NAN, 98.0, 103.0])], Some(&[false]));
    let bound = legend_bound(
        dataset.schema(),
        &[
            ("open", "O", OHLC_PAINTS[0]),
            ("high", "H", OHLC_PAINTS[1]),
            ("low", "L", OHLC_PAINTS[2]),
            ("close", "C", OHLC_PAINTS[3]),
        ],
    );
    let mut harness = LegendHarness::new(dataset, vec![("ohlc", bound)], &[("ohlc", b"")]);
    let commands = harness.draw_measured(SIZE, &Theme::default(), &TEN_PX);
    // "O 100" (50) + 10 -> 88; "H —" (30) + 10 -> 128; "L —" (30) + 10 -> 168.
    assert_eq!(
        legend_items(&commands),
        [
            ("O 100", OHLC_PAINTS[0], Point::new(28.0, 37.0)),
            ("H —", OHLC_PAINTS[1], Point::new(88.0, 37.0)),
            ("L —", OHLC_PAINTS[2], Point::new(128.0, 37.0)),
            ("C 103", OHLC_PAINTS[3], Point::new(168.0, 37.0)),
        ],
        "NaN and invalid values render with the locale's missing marker in their own paints"
    );
}

#[test]
fn measured_legend_skips_blank_entries_without_stray_spaces() {
    let dataset = ohlc_dataset(&[(0, [100.0, f64::NAN, 98.0, 103.0])], Some(&[false]));
    let sparse = legend_bound(
        dataset.schema(),
        &[
            ("open", "", OHLC_PAINTS[0]),
            ("high", "H", OHLC_PAINTS[1]),
            ("low", "", OHLC_PAINTS[2]),
            ("close", "C", OHLC_PAINTS[3]),
        ],
    );
    let mut harness = LegendHarness::new(dataset, vec![("sparse", sparse)], &[("sparse", b"")]);
    harness.view.set_locale(Locale {
        missing: String::new(),
        ..Locale::default()
    });
    let measured = harness.draw_measured(SIZE, &Theme::default(), &TEN_PX);
    // "100" (30) + 10 -> 68; "H" (10) + 10 -> 88; empty `low` skipped -> "C 103" at 88.
    assert_eq!(
        legend_items(&measured),
        [
            ("100", OHLC_PAINTS[0], Point::new(28.0, 37.0)),
            ("H", OHLC_PAINTS[1], Point::new(68.0, 37.0)),
            ("C 103", OHLC_PAINTS[3], Point::new(88.0, 37.0)),
        ],
        "empty label/value combinations emit no blank commands or double spaces"
    );
    assert_eq!(
        legend_items(&harness.draw(SIZE)),
        [("100 H C 103", OHLC_PAINTS[0], Point::new(28.0, 37.0))],
        "unmeasured draw joins non-empty pieces without stray spaces"
    );
}

#[test]
fn measured_legend_stacks_multiple_series_and_skips_empty_ones() {
    let dataset = ohlc_dataset(&[(0, [10.0, 12.0, 9.0, 11.0])], None);
    let schema = dataset.schema();
    let ohlc = legend_bound(
        schema.clone(),
        &[
            ("open", "O", OHLC_PAINTS[0]),
            ("close", "C", OHLC_PAINTS[3]),
        ],
    );
    let empty = legend_bound(schema.clone(), &[]);
    let pair = legend_bound(
        schema,
        &[("high", "H", OHLC_PAINTS[1]), ("low", "L", OHLC_PAINTS[2])],
    );
    let mut harness = LegendHarness::new(
        dataset,
        vec![("ohlc", ohlc), ("empty", empty), ("pair", pair)],
        &[
            ("ohlc", b""),
            ("empty", b""),
            ("line", b"close"),
            ("pair", b""),
        ],
    );
    let measure = FixedMeasure {
        char_width: 10.0,
        ascent: 9.0,
        descent: 3.0,
    };
    let commands = harness.draw_measured(SIZE, &Theme::default(), &measure);
    assert_eq!(
        legend_items(&commands),
        [
            ("O 10", OHLC_PAINTS[0], Point::new(28.0, 37.0)),
            ("C 11", OHLC_PAINTS[3], Point::new(78.0, 37.0)),
            (
                "close 11",
                Paint::Token(ColorToken::Line),
                Point::new(28.0, 51.0)
            ),
            ("H 12", OHLC_PAINTS[1], Point::new(28.0, 65.0)),
            ("L 9", OHLC_PAINTS[2], Point::new(78.0, 65.0)),
        ],
        "consecutive series stack on LEGEND_LINE steps and an empty legend takes no line"
    );
}

/// Returns `override_advance` for `needle` and 10px/char for every other run.
struct OverrideMeasure(&'static str, f32);

impl Measure for OverrideMeasure {
    #[expect(
        clippy::cast_precision_loss,
        reason = "test label lengths are short and fit an f32 exactly"
    )]
    fn measure(&self, run: &Run<'_>) -> Metrics {
        let advance = if run.content == self.0 {
            self.1
        } else {
            run.content.chars().count() as f32 * 10.0
        };
        Metrics {
            advance,
            ascent: 9.0,
            descent: 3.0,
            boundaries: Vec::new(),
        }
    }
}

#[test]
fn measured_legend_falls_back_on_non_positive_or_non_finite_measure() {
    let mut harness = ohlc_harness();
    let theme = Theme::default();
    let expected = [(
        "O 100 H 105 L 98 C 103",
        OHLC_PAINTS[0],
        Point::new(28.0, 37.0),
    )];
    for (case, char_width) in [
        ("zero", 0.0),
        ("negative", -4.0),
        ("nan", f32::NAN),
        ("infinity", f32::INFINITY),
    ] {
        let bad = FixedMeasure {
            char_width,
            ascent: 9.0,
            descent: 3.0,
        };
        let commands = harness.draw_measured(SIZE, &theme, &bad);
        assert_eq!(
            legend_items(&commands),
            expected,
            "{case}: falls back to single text instead of overlapping"
        );
    }

    let bad_middle = harness.draw_measured(SIZE, &theme, &OverrideMeasure("H 105", 0.0));
    assert_eq!(
        legend_items(&bad_middle),
        expected,
        "non-positive interior piece falls back to single text"
    );
    let bad_last = harness.draw_measured(SIZE, &theme, &OverrideMeasure("C 103", 0.0));
    assert_eq!(
        legend_items(&bad_last),
        [
            ("O 100", OHLC_PAINTS[0], Point::new(28.0, 37.0)),
            ("H 105", OHLC_PAINTS[1], Point::new(88.0, 37.0)),
            ("L 98", OHLC_PAINTS[2], Point::new(148.0, 37.0)),
            ("C 103", OHLC_PAINTS[3], Point::new(198.0, 37.0)),
        ],
        "last piece width is not required to place earlier pieces"
    );
}

#[test]
fn hiding_the_legend_omits_it_while_keeping_plot_and_readout() {
    let (mut graph, mut chart, _) = shown(10, &["close", "half"]);
    assert!(chart.view.show_legend(), "legend is shown by default");

    let initial = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(
        legend(&initial),
        ["close 10", "half 5"],
        "default draw includes the legend"
    );

    assert!(
        !chart.view.set_show_legend(true),
        "setting show_legend to its current value reports no change"
    );
    assert!(
        chart.view.set_show_legend(false),
        "changing show_legend to false reports change"
    );
    assert!(
        !chart.view.set_show_legend(false),
        "setting show_legend to false again reports no change"
    );
    assert!(!chart.view.show_legend(), "show_legend reflects false");
    chart
        .input(&graph, &pointer(PointerAction::Moved, 70.0, 60.0), SIZE)
        .unwrap();

    let hidden = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(legend(&hidden), Vec::<&str>::new(), "draw omits legend");
    assert_eq!(lines(&hidden).len(), 2, "draw still draws series");
    assert!(!labels(&hidden).is_empty(), "draw still draws axis labels");
    assert!(crosshair(&hidden).is_some(), "draw still draws crosshair");
    assert_eq!(
        chart.readout(&graph, SIZE).as_deref(),
        Some("3"),
        "readout still reports crosshair value when legend is hidden"
    );

    assert!(
        chart.view.set_show_legend(true),
        "restoring show_legend reports change"
    );
    assert!(chart.view.show_legend(), "show_legend reflects true again");
    let restored = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(
        legend(&restored),
        ["close 3", "half 1.5"],
        "restoring show_legend draws the legend again"
    );
}

#[test]
fn hiding_the_legend_omits_measured_legend_and_restores_it() {
    let theme = Theme::default();
    let mut ohlc = ohlc_harness();
    assert!(
        !legend_items(&ohlc.draw_measured(SIZE, &theme, &TEN_PX)).is_empty(),
        "default measured draw includes multi-value legend"
    );

    ohlc.view.set_show_legend(false);
    let hidden = ohlc.draw_measured(SIZE, &theme, &TEN_PX);
    assert_eq!(
        legend_items(&hidden),
        [],
        "measured draw omits multi-value legend when hidden"
    );
    assert!(
        !labels(&hidden).is_empty(),
        "measured draw still draws axis labels when legend is hidden"
    );

    ohlc.view.set_show_legend(true);
    let restored = ohlc.draw_measured(SIZE, &theme, &TEN_PX);
    assert_eq!(
        legend_items(&restored).len(),
        4,
        "restoring show_legend emits measured legend pieces again"
    );
}

#[test]
fn hiding_the_legend_omits_it_without_data_in_small_areas_and_across_panes() {
    let theme = Theme::default();
    let (mut empty_graph, empty_rows) = graph(10, false).unwrap();
    let (empty_id, _) = chart(&mut empty_graph, empty_rows, &["close"]).unwrap();
    let mut empty = ShownChart::new(empty_id);
    empty.view.set_show_legend(false);
    let empty_draw = empty.draw(&mut empty_graph, SIZE).unwrap();
    assert_eq!(
        empty_draw.len(),
        1,
        "no-data draw emits only background when legend is hidden: {empty_draw:?}"
    );
    assert_eq!(
        empty.readout(&empty_graph, SIZE).as_deref(),
        Some("—"),
        "no-data readout still works when legend is hidden"
    );

    let (mut small_graph, mut small, _) = shown(10, &["close"]);
    small.view.set_show_legend(false);
    for size in [Size::new(80, 148), Size::new(280, 48)] {
        let drawn = small.draw(&mut small_graph, size).unwrap();
        assert_eq!(drawn.len(), 1, "{size:?} draw omits legend: {drawn:?}");
    }
    for size in [Size::new(40, 148), Size::new(280, 48)] {
        let measured = small
            .draw_measured(&mut small_graph, size, &theme, &TEN_PX)
            .unwrap();
        assert_eq!(
            measured.len(),
            1,
            "{size:?} measured draw omits legend: {measured:?}"
        );
    }

    let (mut multi_graph, multi_rows) = graph(10, true).unwrap();
    let mut panes = PaneLayout::default();
    let (lower, lower_axis) = panes.add_pane(1, 1.0).unwrap();
    let (multi_id, _) = chart(&mut multi_graph, multi_rows, &["close"]).unwrap();
    let mut half = line(multi_rows, "half", multi_id);
    half.placements = vec![Placement {
        chart: multi_id,
        pane: lower,
        axis: lower_axis,
    }];
    multi_graph.add_series(half).unwrap();
    let mut multi = ShownChart::with_panes(multi_id, panes);
    multi.view.set_show_legend(false);
    let multi_draw = multi.draw(&mut multi_graph, SIZE).unwrap();
    assert_eq!(
        legend(&multi_draw),
        Vec::<&str>::new(),
        "multi-pane draw omits legends in every pane"
    );
    assert_eq!(lines(&multi_draw).len(), 2, "both panes still draw series");
}

/// Measures each character as `char_width` pixels wide at an explicit `generation`.
struct GenMeasure {
    char_width: f32,
    generation: u64,
}

impl Measure for GenMeasure {
    #[expect(
        clippy::cast_precision_loss,
        reason = "test label lengths are short and fit an f32 exactly"
    )]
    fn measure(&self, run: &Run<'_>) -> Metrics {
        Metrics {
            advance: run.content.chars().count() as f32 * self.char_width,
            ascent: 9.0,
            descent: 3.0,
            boundaries: Vec::new(),
        }
    }

    fn generation(&self) -> u64 {
        self.generation
    }
}

/// A chart with a single `close` series whose rows hold `(time_ns, close)` pairs.
fn close_series_chart(points: &[(i64, f64)]) -> (Graph, ShownChart) {
    let times = points.iter().map(|&(t, _)| Timestamp(t)).collect();
    let closes = points.iter().map(|&(_, v)| v).collect();
    let dataset = Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(closes)),
        ],
        Some("time"),
    )
    .unwrap();
    let mut graph = Graph::new();
    let desc = NodeDescription {
        kind: "fixed".into(),
        settings: Vec::new(),
        settings_version: 1,
    };
    let node = graph.add_node(Box::new(FixedDataset(dataset)), desc);
    graph.step(Timestamp(0)).unwrap();
    let (chart_id, _) = chart(&mut graph, node, &["close"]).unwrap();
    (graph, ShownChart::new(chart_id))
}

/// A `Theme` whose `size.text-xs` resolves to `pixels`.
fn theme_with_text_xs(pixels: &str) -> Theme {
    let mut layer = Layer::new("text-xs");
    layer.set(LengthToken::TextXs, Value::parse(pixels).unwrap());
    Theme::default().with(layer)
}

/// Plot right edge (`x + width`) from the first series clip in `commands`.
fn plot_right(commands: &[Command]) -> f32 {
    let rect = clips(commands).first().expect("a series clip").0;
    rect.x + rect.width
}

#[test]
fn round_up_step_and_fallback_width_cover_boundaries() {
    let cases = [
        (24.0, 24.0, "exact MARGIN"),
        (24.1, 32.0, "just above 24"),
        (27.0, 32.0, "mid step"),
        (32.0, 32.0, "exact 32"),
        (56.0, 56.0, "exact AXIS_WIDTH"),
        (87.0, 88.0, "just below 88"),
    ];
    for (input, expected, case) in cases {
        assert!(
            (super::round_up_step(input, 8.0) - expected).abs() < 1e-9,
            "{case}: got {}",
            super::round_up_step(input, 8.0)
        );
    }
    let huge = super::round_up_step(f64::from(f32::MAX), 8.0);
    assert!(huge.is_finite() && huge > 1e9, "huge finite width: {huge}");

    let fallbacks = [
        (10.0, 56.0, "base 10px matches AXIS_WIDTH"),
        (20.0, 112.0, "2x text scales fallback to 112"),
        (12.0, 72.0, "12px scales to 67.2 and steps up to 72"),
        (2.0, 24.0, "tiny text clamps at MARGIN"),
        (0.0, 56.0, "zero falls back to AXIS_WIDTH"),
        (-5.0, 56.0, "negative falls back to AXIS_WIDTH"),
        (f32::NAN, 56.0, "NaN falls back to AXIS_WIDTH"),
        (f32::INFINITY, 56.0, "inf falls back to AXIS_WIDTH"),
    ];
    for (size, expected, case) in fallbacks {
        assert!(
            (super::fallback_axis_width(size) - expected).abs() < 1e-9,
            "{case}: got {}",
            super::fallback_axis_width(size)
        );
    }
}

#[test]
fn long_labels_widen_immediately_and_short_labels_stay_compact() {
    let (mut graph, mut chart) =
        close_series_chart(&[(0, 1.0), (10, 5.0), (20, 1_000_000.0), (30, 1_200_000.0)]);
    let theme = Theme::default();
    let measure = FixedMeasure {
        char_width: 8.0,
        ascent: 9.0,
        descent: 3.0,
    };

    // Short labels ("1", "5", 1 char = 8px -> 20px -> clamped to MARGIN = 24px, below 56px).
    chart.chart.range = ChartRange::Fixed(Viewport::new(Timestamp(0), Timestamp(10)).unwrap());
    let short_cmds = chart
        .draw_measured(&mut graph, SIZE, &theme, &measure)
        .unwrap();
    assert!(
        (plot_right(&short_cmds) - 256.0).abs() < 1e-3,
        "short labels reserve 24px instead of 56px: right={}",
        plot_right(&short_cmds)
    );

    // Pan to long labels ("1,000,000" / "1,200,000", 9 chars = 72px -> 84px -> stepped 88px).
    chart.chart.range = ChartRange::Fixed(Viewport::new(Timestamp(20), Timestamp(30)).unwrap());
    let long_cmds = chart
        .draw_measured(&mut graph, SIZE, &theme, &measure)
        .unwrap();
    let right = plot_right(&long_cmds);
    assert!(
        (right - 192.0).abs() < 1e-3,
        "long labels widen gutter to 88px on the first frame: right={right}"
    );
    for (text, origin) in placed_labels(&long_cmds) {
        if origin.y < 130.0 {
            assert!(
                origin.x >= right + super::LABEL_GAP - 1e-3
                    && origin.x + text_width(text, 8.0) <= 280.0 - super::LABEL_GAP + 1e-3,
                "label {text:?} fits inside right gutter without overflow: {origin:?}"
            );
        }
    }
}

#[test]
fn panning_across_varying_label_widths_does_not_jump_and_aligns_input() {
    // Region A (0..10): "900".."990" (3 chars * 10 = 30 -> 42 -> stepped 48px).
    // Region B (20..30): "1,000".."1,200" (5 chars * 10 = 50 -> 62 -> stepped 64px).
    let (mut graph, mut chart) =
        close_series_chart(&[(0, 900.0), (10, 990.0), (20, 1_000.0), (30, 1_200.0)]);
    // The legend would move the scale, and with it the points.
    chart.view.set_show_legend(false);
    let theme = Theme::default();
    let narrow_view = Viewport::new(Timestamp(0), Timestamp(10)).unwrap();
    let wide_view = Viewport::new(Timestamp(20), Timestamp(30)).unwrap();
    let expected_right = 280.0 - 64.0;

    // Oscillate between narrow and wide regions: gutter stays locked at 64px (plot right = 216).
    for cycle in 0..4 {
        chart.chart.range = ChartRange::Fixed(wide_view);
        let wide_cmds = chart
            .draw_measured(&mut graph, SIZE, &theme, &TEN_PX)
            .unwrap();
        assert!(
            (plot_right(&wide_cmds) - expected_right).abs() < 1e-3,
            "cycle {cycle} wide pan stays steady at 64px: right={}",
            plot_right(&wide_cmds)
        );
        chart.chart.range = ChartRange::Fixed(narrow_view);
        for _ in 0..10 {
            let narrow_cmds = chart
                .draw_measured(&mut graph, SIZE, &theme, &TEN_PX)
                .unwrap();
            assert!(
                (plot_right(&narrow_cmds) - expected_right).abs() < 1e-3,
                "cycle {cycle} narrow pan holds steady at 64px: right={}",
                plot_right(&narrow_cmds)
            );
        }
    }

    // While held at 64px in the narrow region, input, hit, crosshair and point_at match 24..216.
    assert_eq!(
        point_at(&graph, &chart, 220.0, 60.0),
        None,
        "point in held gutter is outside the plot"
    );
    assert_eq!(
        point_at(&graph, &chart, 216.0, 60.0).map(|found| found.time),
        Some(Timestamp(10)),
        "point at held right edge snaps to last visible row"
    );
    chart
        .input(&graph, &pointer(PointerAction::Moved, 216.0, 60.0), SIZE)
        .unwrap();
    assert_eq!(
        chart
            .view
            .crosshair_time(&graph, (chart.id, &chart.chart), SIZE.area())
            .unwrap(),
        Some(Timestamp(10)),
        "crosshair aligns with held gutter"
    );
    assert!(
        chart.view.hit(Point::new(216.0, 24.0)).is_some(),
        "hit-testing matches drawn series at held right edge"
    );
}

#[test]
fn gutter_shrinks_after_sustained_narrower_frames_to_window_max() {
    // 0..10: "1".."5" (1 char -> 24px); 20..30: "900".."990" (3 chars -> 48px);
    // 40..50: "100,000".."120,000" (7 chars -> 70 + 12 = 82 -> 88px).
    let (mut graph, mut chart) = close_series_chart(&[
        (0, 1.0),
        (10, 5.0),
        (20, 900.0),
        (30, 990.0),
        (40, 100_000.0),
        (50, 120_000.0),
    ]);
    // The legend would move the scale, and with it the labels.
    chart.view.set_show_legend(false);
    let theme = Theme::default();
    let tiny = Viewport::new(Timestamp(0), Timestamp(10)).unwrap();
    let mid = Viewport::new(Timestamp(20), Timestamp(30)).unwrap();
    let wide = Viewport::new(Timestamp(40), Timestamp(50)).unwrap();

    chart.chart.range = ChartRange::Fixed(wide);
    let cmds = chart
        .draw_measured(&mut graph, SIZE, &theme, &TEN_PX)
        .unwrap();
    assert!(
        (plot_right(&cmds) - 192.0).abs() < 1e-3,
        "starts at 88px gutter"
    );

    // 29 narrower frames mixing `mid` (48px) and `tiny` (24px): stays at 88px.
    for frame in 0..(super::GUTTER_SHRINK_FRAMES - 1) {
        chart.chart.range = ChartRange::Fixed(if frame == 5 { mid } else { tiny });
        let cmds = chart
            .draw_measured(&mut graph, SIZE, &theme, &TEN_PX)
            .unwrap();
        assert!(
            (plot_right(&cmds) - 192.0).abs() < 1e-3,
            "frame {frame} stays at 88px before threshold"
        );
    }
    // 30th narrower frame (`tiny`) shrinks to window max `mid` (48px -> right 232), not 24px.
    chart.chart.range = ChartRange::Fixed(tiny);
    let shrunk = chart
        .draw_measured(&mut graph, SIZE, &theme, &TEN_PX)
        .unwrap();
    assert!(
        (plot_right(&shrunk) - 232.0).abs() < 1e-3,
        "shrinks to window maximum 48px: right={}",
        plot_right(&shrunk)
    );

    // 30 more consecutive `tiny` frames shrink from 48px to 24px (right 256).
    for _ in 0..(super::GUTTER_SHRINK_FRAMES - 1) {
        let cmds = chart
            .draw_measured(&mut graph, SIZE, &theme, &TEN_PX)
            .unwrap();
        assert!(
            (plot_right(&cmds) - 232.0).abs() < 1e-3,
            "holds 48px until second threshold"
        );
    }
    let compact = chart
        .draw_measured(&mut graph, SIZE, &theme, &TEN_PX)
        .unwrap();
    assert!(
        (plot_right(&compact) - 256.0).abs() < 1e-3,
        "settles at compact 24px: right={}",
        plot_right(&compact)
    );
}

#[test]
fn matching_current_gutter_resets_the_shrink_countdown() {
    let (mut graph, mut chart) =
        close_series_chart(&[(0, 1.0), (10, 5.0), (20, 100_000.0), (30, 120_000.0)]);
    let theme = Theme::default();
    let tiny = Viewport::new(Timestamp(0), Timestamp(10)).unwrap();
    let wide = Viewport::new(Timestamp(20), Timestamp(30)).unwrap();

    chart.chart.range = ChartRange::Fixed(wide);
    chart
        .draw_measured(&mut graph, SIZE, &theme, &TEN_PX)
        .unwrap();

    // 15 narrow frames, 1 frame back at current (88px), then 29 narrow frames -> still 88px.
    chart.chart.range = ChartRange::Fixed(tiny);
    for _ in 0..15 {
        chart
            .draw_measured(&mut graph, SIZE, &theme, &TEN_PX)
            .unwrap();
    }
    chart.chart.range = ChartRange::Fixed(wide);
    chart
        .draw_measured(&mut graph, SIZE, &theme, &TEN_PX)
        .unwrap();
    chart.chart.range = ChartRange::Fixed(tiny);
    for frame in 0..(super::GUTTER_SHRINK_FRAMES - 1) {
        let cmds = chart
            .draw_measured(&mut graph, SIZE, &theme, &TEN_PX)
            .unwrap();
        assert!(
            (plot_right(&cmds) - 192.0).abs() < 1e-3,
            "frame {frame} after reset still holds 88px"
        );
    }
    let shrunk = chart
        .draw_measured(&mut graph, SIZE, &theme, &TEN_PX)
        .unwrap();
    assert!(
        (plot_right(&shrunk) - 256.0).abs() < 1e-3,
        "30th frame after reset shrinks cleanly to 24px: right={}",
        plot_right(&shrunk)
    );
}

#[test]
fn a_change_of_families_or_weight_refits_gutters_at_the_same_generation() {
    use achart_draw::Weight;
    use achart_draw::theme::Kind;

    struct ByFont(Theme);
    impl Measure for ByFont {
        fn measure(&self, run: &Run<'_>) -> Metrics {
            let char_width = match (
                self.0.families(&run.font).first().map(String::as_str),
                run.weight,
            ) {
                (Some("Inter"), Weight::Number(400)) => 35.0,
                (Some("Charter"), Weight::Number(400)) => 20.0,
                (Some("Charter"), Weight::Number(300)) => 10.0,
                other => panic!("unexpected label style: {other:?}"),
            };
            GenMeasure {
                char_width,
                generation: 0,
            }
            .measure(run)
        }
    }

    let (mut graph, mut chart, _) = shown(10, &["close"]);
    let window = ByFont(Theme::default());
    let mut font = Layer::new("font");
    font.set(
        FontToken::Ui,
        Value::parse_for(Kind::Font, "Charter, serif").unwrap(),
    );
    let mut weight = Layer::new("weight");
    weight.set(WeightToken::Text, Value::parse("300").unwrap());
    let charter = Theme::default().with(font);
    for (theme, right) in [
        (Theme::default(), 192.0),
        (charter.clone(), 224.0),
        (charter.with(weight), 248.0),
    ] {
        let commands = chart
            .draw_measured(&mut graph, SIZE, &theme, &window)
            .unwrap();
        assert!(
            (plot_right(&commands) - right).abs() < 1e-3,
            "expected right edge at {right}"
        );
    }
}

#[test]
fn measure_generation_change_refits_gutter_immediately() {
    let (mut graph, mut chart, _) = shown(10, &["close"]);
    let theme = Theme::default();
    // "10" (2 chars): 35px/char -> 88px gutter (right 192); 10px/char -> 32px gutter (right 248).
    let wide_gen0 = GenMeasure {
        char_width: 35.0,
        generation: 0,
    };
    let narrow_gen0 = GenMeasure {
        char_width: 10.0,
        generation: 0,
    };
    let narrow_gen1 = GenMeasure {
        char_width: 10.0,
        generation: 1,
    };

    let first = chart
        .draw_measured(&mut graph, SIZE, &theme, &wide_gen0)
        .unwrap();
    assert!(
        (plot_right(&first) - 192.0).abs() < 1e-3,
        "wide font sets 88px gutter"
    );
    let same_gen = chart
        .draw_measured(&mut graph, SIZE, &theme, &narrow_gen0)
        .unwrap();
    assert!(
        (plot_right(&same_gen) - 192.0).abs() < 1e-3,
        "same generation holds 88px during shrink wait"
    );
    let new_gen = chart
        .draw_measured(&mut graph, SIZE, &theme, &narrow_gen1)
        .unwrap();
    assert!(
        (plot_right(&new_gen) - 248.0).abs() < 1e-3,
        "new generation re-fits immediately to 32px: right={}",
        plot_right(&new_gen)
    );
}

#[test]
fn panning_past_data_holds_measured_gutters() {
    let (mut graph, mut chart) = both_axes_chart();
    let theme = Theme::default();
    let wide = FixedMeasure {
        char_width: 30.0,
        ascent: 9.0,
        descent: 3.0,
    };

    // Left "5" = 30 + 12 = 42 -> 48px; right "10.00" = 150 + 12 = 162 -> 168px.
    let both = chart
        .draw_measured(&mut graph, SIZE, &theme, &wide)
        .unwrap();
    let both_clip = clips(&both).first().expect("both axes clip").0;
    assert!(
        (both_clip.x - 48.0).abs() < 1e-3 && (both_clip.x + both_clip.width - 112.0).abs() < 1e-3,
        "both axes measured: {both_clip:?}"
    );

    // Pan past all rows: no value ticks draw, yet gutters stay held instead of jumping to 56px.
    chart.chart.range = ChartRange::Fixed(Viewport::new(Timestamp(200), Timestamp(300)).unwrap());
    chart
        .draw_measured(&mut graph, SIZE, &theme, &wide)
        .unwrap();
    assert_eq!(
        point_at(&graph, &chart, 48.0, 60.0).map(|p| p.time),
        Some(Timestamp(200)),
        "held left gutter stays 48px when panned past data"
    );
    assert_eq!(
        point_at(&graph, &chart, 112.0, 60.0).map(|p| p.time),
        Some(Timestamp(300)),
        "held right gutter stays 168px when panned past data"
    );
}

#[test]
fn hiding_and_reshowing_an_axis_resets_its_gutter() {
    let (mut graph, mut chart) = both_axes_chart();
    let theme = Theme::default();
    let wide = FixedMeasure {
        char_width: 30.0,
        ascent: 9.0,
        descent: 3.0,
    };
    let narrow = FixedMeasure {
        char_width: 6.0,
        ascent: 9.0,
        descent: 3.0,
    };
    chart
        .draw_measured(&mut graph, SIZE, &theme, &wide)
        .unwrap();

    // Hide left axis: left side immediately returns to MARGIN (24px) and forgets 48px.
    let left_axis = chart.chart.panes.panes()[0].axes[1];
    chart
        .chart
        .panes
        .set_axis(YAxis {
            side: AxisSide::Hidden,
            ..left_axis
        })
        .unwrap();
    let hidden = chart
        .draw_measured(&mut graph, SIZE, &theme, &wide)
        .unwrap();
    let hidden_clip = clips(&hidden).first().expect("hidden left clip").0;
    assert!(
        (hidden_clip.x - 24.0).abs() < 1e-3,
        "hiding left axis returns left edge to MARGIN: {hidden_clip:?}"
    );

    // Re-showing left axis with a narrow measure starts compact instead of keeping 48px.
    chart
        .chart
        .panes
        .set_axis(YAxis {
            side: AxisSide::Left,
            ..left_axis
        })
        .unwrap();
    let reshown = chart
        .draw_measured(&mut graph, SIZE, &theme, &narrow)
        .unwrap();
    let reshown_clip = clips(&reshown).first().expect("reshown left clip").0;
    assert!(
        (reshown_clip.x - 24.0).abs() < 1e-3,
        "re-added left axis starts fresh at 24px: {reshown_clip:?}"
    );
}

#[test]
fn measured_fallback_scales_with_theme_when_unmeasured_or_empty() {
    let (mut broken_graph, mut broken_chart, _) = shown(10, &["close"]);
    let large_theme = theme_with_text_xs("20");
    let broken = FixedMeasure {
        char_width: 0.0,
        ascent: 0.0,
        descent: 0.0,
    };

    // With TextXs = 20 and broken measurer, fallback is 112px (plot 24..168, width 144).
    let cmds = broken_chart
        .draw_measured(&mut broken_graph, SIZE, &large_theme, &broken)
        .unwrap();
    let rect = clips(&cmds).first().expect("scaled fallback clip").0;
    assert!(
        (rect.width - 144.0).abs() < 1e-3,
        "broken measurer uses theme-scaled fallback 112px: {rect:?}"
    );

    // Empty chart with left axis places legend past theme-scaled fallback (112 + 4 = 116).
    let (mut empty_graph, empty_rows) = graph(10, false).unwrap();
    let (empty_id, _) = chart(&mut empty_graph, empty_rows, &["close"]).unwrap();
    let mut panes = PaneLayout::default();
    let axis = panes.panes()[0].axes[0];
    panes
        .set_axis(YAxis {
            side: AxisSide::Left,
            ..axis
        })
        .unwrap();
    let mut empty = ShownChart::with_panes(empty_id, panes);
    let empty_cmds = empty
        .draw_measured(&mut empty_graph, SIZE, &large_theme, &TEN_PX)
        .unwrap();
    let legend_x = legend_items(&empty_cmds)[0].2.x;
    assert!(
        (legend_x - 116.0).abs() < 1e-3,
        "empty chart with left axis uses theme-scaled fallback 112px: x={legend_x}"
    );
}

#[test]
fn clearing_chart_data_resets_kept_gutters() {
    let (mut reset_graph, mut reset_chart, ids) = shown(10, &["close"]);
    let wide = FixedMeasure {
        char_width: 35.0,
        ascent: 9.0,
        descent: 3.0,
    };
    reset_chart
        .draw_measured(&mut reset_graph, SIZE, &Theme::default(), &wide)
        .unwrap();
    reset_graph.remove_series(ids[0]).unwrap();
    reset_chart
        .draw_measured(&mut reset_graph, SIZE, &Theme::default(), &wide)
        .unwrap();
    assert!(
        point_at(&reset_graph, &reset_chart, 200.0, 60.0).is_none(),
        "empty chart has no plot"
    );
    let fresh_rows = rows(&mut reset_graph, (0..10).map(|row| row * 10).collect()).unwrap();
    reset_graph.step(Timestamp(0)).unwrap();
    reset_graph
        .add_series(line(fresh_rows, "close", reset_chart.id))
        .unwrap();
    let compact = reset_chart
        .draw_measured(&mut reset_graph, SIZE, &Theme::default(), &TEN_PX)
        .unwrap();
    assert!(
        (plot_right(&compact) - 248.0).abs() < 1e-3,
        "cleared chart forgets old 88px gutter and fits new data at 32px: right={}",
        plot_right(&compact)
    );
}

#[test]
fn short_vertical_area_skips_measuring_ticks() {
    struct CountingMeasure(RefCell<usize>);
    impl Measure for CountingMeasure {
        fn measure(&self, _run: &Run<'_>) -> Metrics {
            *self.0.borrow_mut() += 1;
            Metrics {
                advance: 40.0,
                ascent: 9.0,
                descent: 3.0,
                boundaries: Vec::new(),
            }
        }
    }

    let (mut graph, mut chart, _) = shown(10, &["close"]);
    let counter = CountingMeasure(RefCell::new(0));
    // Height 48 == 2 * MARGIN -> plot_y.end == plot_y.start -> must skip tick measurement.
    chart
        .draw_measured(&mut graph, Size::new(280, 48), &Theme::default(), &counter)
        .unwrap();
    assert_eq!(
        *counter.0.borrow(),
        0,
        "zero-height plot measures no axis ticks"
    );
}

/// Draws `chart` with a clone whose `kept`, `axis_fits` and `kept_grid` caches are emptied,
/// asserting exact equality against `actual`.
fn assert_matches_fresh(
    graph: &Graph,
    chart: &mut ShownChart,
    size: Size,
    actual: &[Command],
    case: &str,
) {
    let mut fresh = chart.view.clone();
    fresh.kept.clear();
    fresh.axis_fits.clear();
    fresh.kept_grid = None;
    let expected = fresh
        .draw(graph, &mut chart.series, (chart.id, &chart.chart), size)
        .unwrap();
    assert_eq!(actual, expected.as_slice(), "{case}");
}

/// A source node driven by a shared queue of changes, so tests can trigger appends, updates,
/// revises and restarts on demand.
#[derive(Debug)]
struct ScriptSource {
    schema: Schema,
    pending: alloc::rc::Rc<RefCell<Vec<Change>>>,
}

impl Node for ScriptSource {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![self.schema.clone()]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[NodeInput<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let mut pending = self.pending.borrow_mut();
        Ok(vec![core::mem::take(&mut *pending)])
    }
}

/// Builds a two-column `(time, close)` dataset from `(time_ns, close)` pairs.
fn close_dataset(points: &[(i64, f64)]) -> Dataset {
    Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(points.iter().map(|&(t, _)| Timestamp(t)).collect()),
            ),
            Column::new(
                "close",
                ColumnValues::F64(points.iter().map(|&(_, v)| v).collect()),
            ),
        ],
        Some("time"),
    )
    .unwrap()
}

/// A two-pane chart with two series on the top pane's axis and one on the bottom pane's axis.
fn two_pane_chart() -> (Graph, ShownChart) {
    let (mut graph, rows_node) = graph(10, true).unwrap();
    let mut panes = PaneLayout::default();
    let (lower, lower_axis) = panes.add_pane(1, 1.0).unwrap();
    let (chart_id, _) = chart(&mut graph, rows_node, &["close", "half"]).unwrap();
    let mut lower_line = line(rows_node, "half", chart_id);
    lower_line.placements = vec![Placement {
        chart: chart_id,
        pane: lower,
        axis: lower_axis,
    }];
    graph.add_series(lower_line).unwrap();
    (graph, ShownChart::with_panes(chart_id, panes))
}

#[test]
fn crosshair_moves_and_view_changes_reuse_cached_axis_fits() {
    let (mut graph, mut chart) = two_pane_chart();
    let first = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(
        chart.view.axis_fits_computed, 2,
        "two auto axes fitted once"
    );
    assert_eq!(chart.draws(), 3, "three series drawn once");
    assert_matches_fresh(&graph, &mut chart, SIZE, &first, "initial draw");

    for x in [40.0, 80.0, 120.0, 160.0, 200.0] {
        let draws_before = chart.draws();
        chart
            .input(&graph, &pointer(PointerAction::Moved, x, 50.0), SIZE)
            .unwrap();
        let moved = chart.draw(&mut graph, SIZE).unwrap();
        assert_eq!(
            chart.view.axis_fits_computed, 2,
            "crosshair move at x={x} never refits"
        );
        assert_eq!(
            chart.draws(),
            draws_before,
            "crosshair move draws no series"
        );
        assert_matches_fresh(&graph, &mut chart, SIZE, &moved, "crosshair move");
    }

    chart.view.set_show_legend(false);
    let no_legend = chart.draw(&mut graph, SIZE).unwrap();
    chart.view.set_locale(Locale {
        decimal_separator: ',',
        ..Locale::default()
    });
    let localized = chart.draw(&mut graph, SIZE).unwrap();
    chart.view.set_zone(ZoneOffsets::fixed(3600).unwrap());
    let zoned = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(
        chart.view.axis_fits_computed, 2,
        "legend, locale and zone changes reuse cached axis fits"
    );
    assert_matches_fresh(&graph, &mut chart, SIZE, &zoned, "zoned draw");
    assert_ne!(no_legend, localized, "locale changed formatted labels");
}

#[test]
fn resize_and_measured_gutter_changes_reuse_cached_axis_fits() {
    let (mut graph, mut chart) = two_pane_chart();
    // On a measured draw the legend adds a fit of the bars under it to each axis.
    chart.view.set_show_legend(false);
    chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.view.axis_fits_computed, 2, "initial fit");

    for size in [
        Size::new(SIZE.width + 80, SIZE.height + 60),
        Size::new(SIZE.width - 20, SIZE.height + 120),
    ] {
        let resized = chart.draw(&mut graph, size).unwrap();
        assert_eq!(chart.view.axis_fits_computed, 2, "resize keeps cached fit");
        assert_matches_fresh(&graph, &mut chart, size, &resized, "resized draw");
    }

    let small_theme = theme_with_text_xs("10");
    let big_theme = theme_with_text_xs("18");
    let narrow = GenMeasure {
        char_width: 6.0,
        generation: 1,
    };
    let wide = GenMeasure {
        char_width: 14.0,
        generation: 2,
    };
    chart
        .draw_measured(&mut graph, SIZE, &small_theme, &narrow)
        .unwrap();
    chart
        .draw_measured(&mut graph, SIZE, &big_theme, &wide)
        .unwrap();
    assert_eq!(
        chart.view.axis_fits_computed, 2,
        "measured gutter changes reuse cached axis fits"
    );
}

#[test]
fn point_at_uses_cached_axis_fit_after_draw_and_falls_back_before_draw() {
    let (mut graph, mut chart) = two_pane_chart();
    chart
        .series
        .before_frame(&mut graph, &mut chart.kinds, &[chart.id]);
    let cold_point = point_at(&graph, &chart, 70.0, 49.0);
    assert!(cold_point.and_then(|p| p.value).is_some(), "cold point_at");

    chart.draw(&mut graph, SIZE).unwrap();
    let viewport = chart.shown(&graph).unwrap();
    let pane = &chart.chart.panes.panes()[0];
    let reading = super::Reading {
        graph: &graph,
        series: &chart.series,
        chart: chart.id,
    };
    assert!(
        chart
            .view
            .cached_axis_fit(reading, pane.id, &pane.axes[0], &viewport)
            .is_some(),
        "point_at hits cached axis fit for top pane"
    );
    let lower = &chart.chart.panes.panes()[1];
    assert!(
        chart
            .view
            .cached_axis_fit(reading, lower.id, &lower.axes[0], &viewport)
            .is_some(),
        "point_at hits cached axis fit for lower pane"
    );
    assert!(
        chart
            .view
            .cached_axis_fit(reading, lower.id, &pane.axes[0], &viewport)
            .is_none(),
        "mismatched pane and axis does not match"
    );
    let hit = point_at(&graph, &chart, 70.0, 49.0);
    let mut fresh = chart.view.clone();
    fresh.axis_fits.clear();
    let expected = fresh
        .point_at(
            (&graph, &chart.series),
            (chart.id, &chart.chart),
            SIZE.area(),
            Point::new(70.0, 49.0),
        )
        .unwrap();
    assert_eq!(hit, expected, "cached point_at matches uncached");
}

#[test]
fn viewport_changes_invalidate_cached_axis_fits() {
    let (mut graph, mut chart, _) = shown(10, &["close"]);
    chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.view.axis_fits_computed, 1);

    chart.chart.range = ChartRange::Fixed(Viewport::new(Timestamp(20), Timestamp(90)).unwrap());
    let start_only = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.view.axis_fits_computed, 2, "start changed");
    assert_matches_fresh(&graph, &mut chart, SIZE, &start_only, "start changed");

    chart.chart.range = ChartRange::Fixed(Viewport::new(Timestamp(20), Timestamp(60)).unwrap());
    let end_only = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.view.axis_fits_computed, 3, "end changed");
    assert_matches_fresh(&graph, &mut chart, SIZE, &end_only, "end changed");

    chart.input(&graph, &wheel(1.0, 124.0), SIZE).unwrap();
    let zoomed = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.view.axis_fits_computed, 4, "zoom invalidates");
    assert_matches_fresh(&graph, &mut chart, SIZE, &zoomed, "zoom");
}

#[test]
fn axis_scale_and_fixed_range_changes_update_axis_fit_cache() {
    let (mut graph, mut chart, _) = shown(10, &["close"]);
    chart.draw(&mut graph, SIZE).unwrap();
    let axis = chart.chart.panes.panes()[0].axes[0];

    chart
        .chart
        .panes
        .set_axis(YAxis {
            scale: AxisScale::Log,
            ..axis
        })
        .unwrap();
    let logged = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.view.axis_fits_computed, 2, "scale Linear -> Log");
    assert_matches_fresh(&graph, &mut chart, SIZE, &logged, "log scale");

    for (span, case) in [
        (Span::new(0.0, 100.0), "first fixed range"),
        (Span::new(20.0, 80.0), "second fixed range"),
    ] {
        chart
            .chart
            .panes
            .set_axis(YAxis {
                y: YRange::Fixed(span),
                ..axis
            })
            .unwrap();
        let fixed = chart.draw(&mut graph, SIZE).unwrap();
        assert_eq!(chart.view.axis_fits_computed, 2, "{case} skips auto fit");
        assert!(chart.view.axis_fits.is_empty(), "fixed drops auto-fit");
        assert_matches_fresh(&graph, &mut chart, SIZE, &fixed, case);
    }

    chart.chart.panes.set_axis(axis).unwrap();
    let back = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.view.axis_fits_computed, 3, "Fixed -> Auto refits");
    assert_matches_fresh(&graph, &mut chart, SIZE, &back, "back to auto");
}

#[test]
fn auto_axis_with_none_span_is_cached_across_crosshair_moves() {
    let (mut graph, mut chart) = close_series_chart(&[(0, -10.0), (10, -5.0), (20, -1.0)]);
    let axis = chart.chart.panes.panes()[0].axes[0];
    chart
        .chart
        .panes
        .set_axis(YAxis {
            scale: AxisScale::Log,
            ..axis
        })
        .unwrap();
    chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.view.axis_fits_computed, 1, "fitted once to None");
    assert_eq!(
        chart.view.axis_fits[0].extent, None,
        "log axis over negatives has no extent"
    );

    chart
        .input(&graph, &pointer(PointerAction::Moved, 80.0, 60.0), SIZE)
        .unwrap();
    let moved = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.view.axis_fits_computed, 1, "None span stays cached");
    assert_matches_fresh(&graph, &mut chart, SIZE, &moved, "cached None span");
    assert_eq!(point_at(&graph, &chart, 80.0, 60.0).unwrap().value, None);
}

/// Sets up a scripted chart seeded with `initial` rows and returns the graph, source node,
/// pending change queue, schema and chart.
fn scripted_chart(
    initial: Dataset,
) -> (
    Graph,
    achart_core::NodeId,
    alloc::rc::Rc<RefCell<Vec<Change>>>,
    Schema,
    ShownChart,
) {
    let schema = initial.schema();
    let pending = alloc::rc::Rc::new(RefCell::new(vec![Change::Reset(initial)]));
    let mut graph = Graph::new();
    let desc = NodeDescription {
        kind: "script".into(),
        settings: Vec::new(),
        settings_version: 1,
    };
    let node = graph.add_node(
        Box::new(ScriptSource {
            schema: schema.clone(),
            pending: alloc::rc::Rc::clone(&pending),
        }),
        desc,
    );
    graph.step(Timestamp(0)).unwrap();
    let (chart_id, _) = chart(&mut graph, node, &["close"]).unwrap();
    let mut shown = ShownChart::new(chart_id);
    shown.chart.range = ChartRange::Fixed(Viewport::new(Timestamp(0), Timestamp(30)).unwrap());
    (graph, node, pending, schema, shown)
}

#[test]
fn dataset_mutations_and_restart_invalidate_cached_axis_fits() {
    let initial = close_dataset(&[(0, 10.0), (10, 20.0), (20, 30.0)]);
    let (mut graph, node, pending, schema, mut chart) = scripted_chart(initial);
    chart.draw(&mut graph, SIZE).unwrap();
    let revise = Change::Revise {
        rows: 1..2,
        with: close_dataset(&[(10, 2.0)]),
    };
    let steps = [
        (
            Change::UpdateLast(close_dataset(&[(20, 90.0)])),
            true,
            "UpdateLast",
        ),
        (
            Change::UpdateLast(close_dataset(&[(20, 150.0)])),
            false,
            "direct UpdateLast",
        ),
        (
            Change::Append(close_dataset(&[(30, 200.0)])),
            true,
            "Append",
        ),
        (revise, true, "Revise"),
    ];
    for (step, (change, with_before_frame, case)) in steps.into_iter().enumerate() {
        pending.borrow_mut().push(change);
        graph.wake(node);
        let time = Timestamp(i64::try_from(step + 1).unwrap());
        graph.step(time).unwrap();
        let commands = if with_before_frame {
            chart.draw(&mut graph, SIZE).unwrap()
        } else {
            chart
                .view
                .draw(&graph, &mut chart.series, (chart.id, &chart.chart), SIZE)
                .unwrap()
        };
        assert_eq!(chart.view.axis_fits_computed, step + 2, "{case}");
        assert_matches_fresh(&graph, &mut chart, SIZE, &commands, case);
    }
    let mut factory = |_: &NodeDescription| -> Result<Box<dyn Node>, NodeError> {
        Ok(Box::new(ScriptSource {
            schema: schema.clone(),
            pending: alloc::rc::Rc::clone(&pending),
        }))
    };
    graph.restart(node, &mut factory).unwrap();
    let restarted = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.view.axis_fits_computed, 6, "restart invalidates");
    assert_matches_fresh(&graph, &mut chart, SIZE, &restarted, "restarted");
}

#[test]
fn series_settings_draft_and_binding_changes_invalidate_cache() {
    let (mut graph, first_node) = graph(10, true).unwrap();
    let second_node = rows(&mut graph, (0..10).map(|i| i64::from(i) * 10 + 5).collect()).unwrap();
    graph.step(Timestamp(1)).unwrap();
    let (chart_id, ids) = chart(&mut graph, first_node, &["close"]).unwrap();
    let mut chart = ShownChart::new(chart_id);
    chart.draw(&mut graph, SIZE).unwrap();

    let mut half = graph.series(ids[0]).unwrap().clone();
    half.settings = b"half".to_vec();
    graph.set_series(ids[0], half).unwrap();
    let after_settings = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.view.axis_fits_computed, 2, "settings change");
    assert_matches_fresh(&graph, &mut chart, SIZE, &after_settings, "settings");

    chart.series.drag(ids[0], b"close".to_vec());
    let dragged = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.view.axis_fits_computed, 3, "draft settings change");
    assert_matches_fresh(&graph, &mut chart, SIZE, &dragged, "draft settings");

    chart.series.cancel_drag(ids[0]);
    let cancelled = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.view.axis_fits_computed, 4, "cancel_drag restores");
    assert_matches_fresh(&graph, &mut chart, SIZE, &cancelled, "cancel_drag");

    let mut rebound = graph.series(ids[0]).unwrap().clone();
    rebound.inputs = vec![second_node.output(0)];
    graph.set_series(ids[0], rebound).unwrap();
    let after_rebind = chart
        .view
        .draw(&graph, &mut chart.series, (chart.id, &chart.chart), SIZE)
        .unwrap();
    assert_eq!(chart.view.axis_fits_computed, 5, "output binding change");
    assert_matches_fresh(&graph, &mut chart, SIZE, &after_rebind, "rebind");
}

#[test]
fn series_membership_order_and_kind_changes_invalidate_cache() {
    let (mut graph, first_node) = graph(10, true).unwrap();
    let (chart_id, ids) = chart(&mut graph, first_node, &["close"]).unwrap();
    let mut chart = ShownChart::new(chart_id);
    chart.draw(&mut graph, SIZE).unwrap();

    let added_id = graph
        .add_series(line(first_node, "half", chart_id))
        .unwrap();
    let with_two = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.view.axis_fits_computed, 2, "added series");
    assert_matches_fresh(&graph, &mut chart, SIZE, &with_two, "added series");

    graph.move_series(added_id, 0).unwrap();
    let reordered = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.view.axis_fits_computed, 3, "reordered series");
    assert_matches_fresh(&graph, &mut chart, SIZE, &reordered, "reordered");

    graph.remove_series(ids[0]).unwrap();
    let with_one = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.view.axis_fits_computed, 4, "removed series");
    assert_matches_fresh(&graph, &mut chart, SIZE, &with_one, "removed");

    let mut unknown = graph.series(added_id).unwrap().clone();
    unknown.kind = "missing".into();
    graph.set_series(added_id, unknown).unwrap();
    let unbound = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.view.axis_fits_computed, 5, "unknown kind unbinds");
    assert_matches_fresh(&graph, &mut chart, SIZE, &unbound, "unknown kind");
}

#[test]
fn moving_series_between_axes_and_swapping_chart_id_invalidate_cache() {
    let (mut g1, r1) = graph(10, true).unwrap();
    let (chart_a, ids_a) = chart(&mut g1, r1, &["close"]).unwrap();
    let (chart_b, _) = chart(&mut g1, r1, &["half"]).unwrap();
    let mut panes = PaneLayout::default();
    let axis2 = panes.add_axis(PANE, AxisSide::Left).unwrap();
    let mut shown_a = ShownChart::with_panes(chart_a, panes);

    let drawn_a = shown_a.draw(&mut g1, SIZE).unwrap();
    assert_eq!(shown_a.view.axis_fits_computed, 2, "two axes on chart_a");
    assert_matches_fresh(&g1, &mut shown_a, SIZE, &drawn_a, "chart_a");

    // Switching the first axis in the pane to Fixed must still hit the second axis's cache entry
    // without confusing it with the first axis in the same pane.
    let first_axis = shown_a.chart.panes.panes()[0].axes[0];
    shown_a
        .chart
        .panes
        .set_axis(YAxis {
            y: YRange::Fixed(Span::new(0.0, 20.0)),
            ..first_axis
        })
        .unwrap();
    let one_fixed = shown_a.draw(&mut g1, SIZE).unwrap();
    assert_eq!(
        shown_a.view.axis_fits_computed, 2,
        "second axis in same pane still hits cache"
    );
    assert_matches_fresh(&g1, &mut shown_a, SIZE, &one_fixed, "first axis fixed");
    shown_a.chart.panes.set_axis(first_axis).unwrap();
    shown_a.draw(&mut g1, SIZE).unwrap();
    assert_eq!(shown_a.view.axis_fits_computed, 3, "first axis refit");

    let mut moved = g1.series(ids_a[0]).unwrap().clone();
    moved.placements[0].axis = axis2;
    g1.set_series(ids_a[0], moved).unwrap();
    let after_move = shown_a.draw(&mut g1, SIZE).unwrap();
    assert_eq!(shown_a.view.axis_fits_computed, 5, "both axes refit");
    assert_matches_fresh(&g1, &mut shown_a, SIZE, &after_move, "moved axis");

    shown_a.id = chart_b;
    let drawn_b = shown_a.draw(&mut g1, SIZE).unwrap();
    assert_eq!(shown_a.view.axis_fits_computed, 7, "chart id swap refits");
    assert_matches_fresh(&g1, &mut shown_a, SIZE, &drawn_b, "chart_b");
}

#[test]
fn graph_swap_invalidates_both_axis_fits_and_kept_draw_lists() {
    let (mut up_graph, mut up_chart) = close_series_chart(&[(0, 1.0), (10, 10.0)]);
    let (mut down_graph, mut down_chart) = close_series_chart(&[(0, 10.0), (10, 1.0)]);
    let (mut high_graph, mut high_chart) = close_series_chart(&[(0, 50.0), (10, 500.0)]);

    up_chart.draw(&mut up_graph, SIZE).unwrap();
    high_chart
        .series
        .before_frame(&mut high_graph, &mut high_chart.kinds, &[high_chart.id]);
    let swapped_high = up_chart
        .view
        .draw(
            &high_graph,
            &mut high_chart.series,
            (high_chart.id, &high_chart.chart),
            SIZE,
        )
        .unwrap();
    let expected_high = high_chart.draw(&mut high_graph, SIZE).unwrap();
    assert_eq!(swapped_high, expected_high, "graph swap, different range");

    up_chart.draw(&mut up_graph, SIZE).unwrap();
    down_chart
        .series
        .before_frame(&mut down_graph, &mut down_chart.kinds, &[down_chart.id]);
    let swapped_down = up_chart
        .view
        .draw(
            &down_graph,
            &mut down_chart.series,
            (down_chart.id, &down_chart.chart),
            SIZE,
        )
        .unwrap();
    let expected_down = down_chart.draw(&mut down_graph, SIZE).unwrap();
    assert_eq!(swapped_down, expected_down, "graph swap, opposite slope");
}

#[test]
fn pane_reordering_removal_and_replacement_keep_cached_fits_in_sync() {
    let (mut graph, rows_node) = graph(10, true).unwrap();
    let mut panes = PaneLayout::default();
    let (p1, a1) = panes.add_pane(1, 1.0).unwrap();
    let (p2, a2) = panes.add_pane(2, 1.0).unwrap();
    let (chart_id, _) = chart(&mut graph, rows_node, &["close"]).unwrap();
    for (pane, axis, col) in [(p1, a1, "half"), (p2, a2, "close")] {
        let mut s = line(rows_node, col, chart_id);
        s.placements = vec![Placement {
            chart: chart_id,
            pane,
            axis,
        }];
        graph.add_series(s).unwrap();
    }
    let mut chart = ShownChart::with_panes(chart_id, panes);
    chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.view.axis_fits_computed, 3, "three panes fitted once");
    assert_eq!(chart.view.axis_fits.len(), 3);

    // Reorder panes (p2, PANE, p1) so lookup uses non-zero slot and non-zero offset.
    chart.chart.panes.move_pane(p2, 0).unwrap();
    let reordered = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(
        chart.view.axis_fits_computed, 3,
        "reordered panes hit cache"
    );
    assert_matches_fresh(&graph, &mut chart, SIZE, &reordered, "reordered panes");

    // Remove p1 -> remaining two panes hit cache and stale entry is truncated.
    chart.chart.panes.remove_pane(p1).unwrap();
    let removed = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(
        chart.view.axis_fits_computed, 3,
        "remaining panes hit cache"
    );
    assert_eq!(
        chart.view.axis_fits.len(),
        2,
        "removed pane evicted from cache"
    );
    assert_matches_fresh(&graph, &mut chart, SIZE, &removed, "removed pane");

    // Replace p2 with a new pane p3 in the same frame; next frame must hit p3's cache.
    chart.chart.panes.remove_pane(p2).unwrap();
    let (p3, a3) = chart.chart.panes.add_pane(0, 1.0).unwrap();
    let mut s3 = line(rows_node, "half", chart_id);
    s3.placements = vec![Placement {
        chart: chart_id,
        pane: p3,
        axis: a3,
    }];
    graph.add_series(s3).unwrap();
    let replaced = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.view.axis_fits_computed, 4, "only new pane p3 fitted");
    assert_eq!(chart.view.axis_fits.len(), 2);
    assert_matches_fresh(&graph, &mut chart, SIZE, &replaced, "replaced pane");

    chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(
        chart.view.axis_fits_computed, 4,
        "new pane p3 kept in cache across swap/truncate"
    );
}

#[test]
fn each_series_shows_the_decimals_of_its_own_axis() {
    let (mut graph, mut chart) = both_axes_chart();
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    // The right axis reads in hundredths, the left one in whole numbers.
    assert_eq!(legend(&commands), ["close 10.00", "half 5"], "the legend");
}

/// A day and an hour in nanoseconds.
const DAY: i64 = 24 * 60 * 60 * 1_000_000_000;
const HOUR: i64 = DAY / 24;

/// The change the readout of a chart of rows at `times`, whose closes are 1, 2, 3 and on,
/// shows at its last row, on the sessions of `(open, close)` pairs if there are any: its
/// amount and what it is measured from.
fn last_change(times: Vec<i64>, on: &[(i64, i64)]) -> (String, ChangeSince) {
    change_at(times, on, None)
}

/// As [`last_change`], at the row under a pointer at `x` pixels if it is given.
fn change_at(times: Vec<i64>, on: &[(i64, i64)], x: Option<f32>) -> (String, ChangeSince) {
    let mut graph = Graph::new();
    let node = rows(&mut graph, times).unwrap();
    graph.step(Timestamp(0)).unwrap();
    let (chart_id, _) = chart(&mut graph, node, &["close"]).unwrap();
    let mut chart = ShownChart::new(chart_id);
    if !on.is_empty() {
        chart.view.set_sessions(sessions(on)).unwrap();
    }
    chart.draw(&mut graph, SIZE).unwrap();
    if let Some(x) = x {
        chart
            .input(&graph, &pointer(PointerAction::Moved, x, 50.0), SIZE)
            .unwrap();
    }
    let change = chart.full_readout(&graph, SIZE).unwrap().change.unwrap();
    (change.amount, change.since)
}

#[test]
fn on_sessions_the_change_is_since_the_previous_sessions_close() {
    let on = [(0, 40), (1000, 1050)];
    assert_eq!(
        last_change(vec![0, 10, 20, 30, 1000, 1010, 1020], &on),
        ("+3".into(), ChangeSince::SessionClose),
        "7 at 1,020 against 4, the last close before 1,000"
    );
    assert_eq!(
        last_change(vec![0, 10, 20, 30, 45, 1000, 1010], &on),
        ("+2".into(), ChangeSince::SessionClose),
        "a row after the close, in the gap, is the session's last"
    );
    assert_eq!(
        last_change(vec![0, 10, 20, 30, 1000], &on),
        ("+1".into(), ChangeSince::SessionClose),
        "a row at the open is in that session"
    );
    assert_eq!(
        last_change(vec![0, 10, 20], &[(100, 200)]),
        ("+1".into(), ChangeSince::Bar),
        "a row before every session has none to measure from"
    );
    assert_eq!(
        last_change(vec![0, 10, 20], &on),
        ("+1".into(), ChangeSince::Bar),
        "the first session of the data has none before it, so the row before"
    );
}

#[test]
fn without_sessions_the_change_is_since_a_day_before() {
    assert_eq!(
        last_change(vec![0, DAY / 2, DAY, DAY + HOUR], &[]),
        ("+3".into(), ChangeSince::Day),
        "4 a day and an hour in, against 1, the last row an hour in or before"
    );
    assert_eq!(
        last_change(vec![0, 12 * HOUR, 2 * DAY], &[]),
        ("+1".into(), ChangeSince::Day),
        "the last row at or before a day back, 36 hours older"
    );
    assert_eq!(
        last_change(vec![0, 2 * DAY], &[]),
        // Two rows give the axis a decimal, which the amount takes.
        ("+1.0".into(), ChangeSince::Bar),
        "a row exactly two days older is no day's change"
    );
    assert_eq!(
        last_change(vec![0, HOUR, 3 * DAY], &[]),
        ("+1".into(), ChangeSince::Bar),
        "across a gap, a row two days or more older is no day's change"
    );
    assert_eq!(
        last_change(vec![0, 7 * DAY, 14 * DAY], &[]),
        ("+1".into(), ChangeSince::Bar),
        "weekly bars of an always-open market change week on week"
    );
    assert_eq!(
        last_change(vec![0, DAY, 2 * DAY], &[]),
        ("+1".into(), ChangeSince::Day),
        "a row exactly a day back counts"
    );
    assert_eq!(
        last_change(vec![0, HOUR, 2 * HOUR], &[]),
        ("+1".into(), ChangeSince::Bar),
        "data that doesn't reach a day back falls back to the row before"
    );
}

#[test]
fn a_session_label_holds_only_for_the_session_before() {
    let on = [(0, 40), (100, 140), (1000, 1050)];
    assert_eq!(
        last_change(vec![0, 10, 20, 30, 1000, 1010], &on),
        ("+1".into(), ChangeSince::Bar),
        "the session before had no rows, so 30 is no close of it"
    );
    let two = [(0, 40), (1000, 1050)];
    assert_eq!(
        last_change(vec![0, 10, 20, 30, 1000, 1010, 1060], &two),
        ("+1".into(), ChangeSince::Bar),
        "a row after the last session's close has no session of its own"
    );
    assert_eq!(
        last_change(vec![0, 10, 20, 30, 1000, 1010, 1050], &two),
        ("+1".into(), ChangeSince::Bar),
        "a row exactly at the last session's close is after it"
    );
    assert_eq!(
        last_change(vec![0, 10, 100, 1000], &on),
        ("+1".into(), ChangeSince::SessionClose),
        "a session's only row, at its open, is its close"
    );
    let days: Vec<(i64, i64)> = (0..15)
        .map(|day| (day * DAY, day * DAY + 8 * HOUR))
        .collect();
    assert_eq!(
        last_change(vec![0, 7 * DAY, 14 * DAY], &days),
        ("+1".into(), ChangeSince::Bar),
        "weekly bars on daily sessions change week on week"
    );
}

#[test]
fn the_crosshairs_row_measures_from_its_own_session() {
    let times = vec![0, 10, 20, 30, 1000, 1010, 1020, 1030, 1040];
    let on = [(0, 40), (1000, 1050)];
    assert_eq!(
        last_change(times.clone(), &on),
        ("+5".into(), ChangeSince::SessionClose),
        "9 at 1,040 against 4"
    );
    // The rows sit 25 pixels apart from 24, so 149 is the row at 1,010.
    assert_eq!(
        change_at(times, &on, Some(149.0)),
        ("+2".into(), ChangeSince::SessionClose),
        "6 at 1,010 against 4"
    );
}

#[test]
fn snapshot_moves_the_pointer_to_the_last_nonempty_areas_origin() {
    let (mut graph, source) = graph(10, true).unwrap();
    let (id, _) = chart(&mut graph, source, &["close"]).unwrap();
    let mut shown = ShownChart::new(id);
    assert_eq!(shown.view.last_area(), None, "it wasn't drawn");
    assert_eq!(shown.view.snapshot().1, None);
    let area = Area {
        x: Span::new(280.0, 560.0),
        y: Span::new(32.0, 180.0),
    };
    shown.draw_in(&mut graph, area).unwrap();
    shown
        .view
        .input_in(
            &graph,
            (id, &mut shown.chart),
            &pointer(PointerAction::Moved, 350.0, 83.0),
            area,
        )
        .unwrap();
    for size in [Size::new(0, 100), Size::new(100, 0), Size::new(0, 0)] {
        shown.draw(&mut graph, size).unwrap();
        assert_eq!(shown.view.last_area(), Some(area), "{size:?} is empty");
        assert_eq!(shown.view.snapshot().1, Some(area));
    }
    let (mut copy, last) = shown.view.snapshot();
    assert_eq!(last, Some(area));
    assert_eq!(copy.pointer, Some(Point::new(70.0, 51.0)));
    copy.forget_pointer();
    assert_eq!(shown.view.pointer, Some(Point::new(350.0, 83.0)));
}
