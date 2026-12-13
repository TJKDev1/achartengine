use achart_core::{
    Change, Column, ColumnValues, Context, Dataset, Graph, Input as NodeInput, Node,
    NodeDescription, NodeError, Schema, Timestamp,
};
use achart_draw::input::{
    Button, Input, Key, KeyState, NamedKey, PointerAction, TouchEvent, TouchPhase, WheelDelta,
};
use achart_draw::theme::ColorToken;
use achart_draw::{Command, Paint, Point, Rect};
use achart_view::{Area, Chart, PaneLayout, Span, Viewport};
use alloc::boxed::Box;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

use super::{ChartView, MARGIN, Plot};
use crate::testing::{graph, key, leaves, plot, pointer, range, touch, wheel, wheel_by};
use crate::{ChartError, Size};

/// A window 248 pixels wide, so the plot spans pixels 24 to 224: 200 pixels for the 90 ns
/// from the first row to the last.
const SIZE: Size = Size::new(248, 148);

/// A view with the layout's chart it draws, as a window holds them.
struct ShownChart {
    view: ChartView,
    chart: Chart,
}

impl ShownChart {
    /// A view of `plots` on a chart that shows every row.
    fn new(plots: Vec<Plot>) -> Self {
        Self {
            view: ChartView::new(plots),
            chart: Chart {
                viewport: None,
                panes: PaneLayout::default(),
                link: None,
                symbol: None,
            },
        }
    }

    fn viewport(&self) -> Option<Viewport> {
        self.chart.viewport
    }

    fn input(&mut self, graph: &Graph, input: &Input, size: Size) -> Result<bool, ChartError> {
        self.view.input(graph, &mut self.chart, input, size)
    }

    fn draw(&self, graph: &Graph, size: Size) -> Result<Vec<Command>, ChartError> {
        self.view.draw(graph, &self.chart, size)
    }

    fn draw_in(&self, graph: &Graph, area: Area) -> Result<Vec<Command>, ChartError> {
        self.view.draw_in(graph, &self.chart, area)
    }

    fn current_viewport(&self, graph: &Graph) -> Result<Option<Viewport>, ChartError> {
        self.view.current_viewport(graph, self.chart.viewport)
    }
}

/// The text of the legend, the last command.
fn legend(commands: &[Command]) -> &str {
    match commands.last() {
        Some(Command::Text { content, .. }) => content,
        other => panic!("the last command is {other:?}"),
    }
}

#[test]
fn each_line_is_clipped_to_the_pane() {
    let (graph, rows) = graph(10, true).unwrap();
    let chart = ShownChart::new(vec![plot(rows, "close"), plot(rows, "half")]);
    // A chart 248 by 148 pixels whose top-left corner is at (100, 50).
    let area = Area {
        x: Span::new(100.0, 348.0),
        y: Span::new(50.0, 198.0),
    };
    let commands = chart.draw_in(&graph, area).unwrap();
    let pane = Rect {
        x: 124.0,
        y: 74.0,
        width: 200.0,
        height: 100.0,
    };
    let clips: Vec<(Point, Rect, usize)> = commands
        .iter()
        .filter_map(|command| match command {
            Command::Clip {
                offset,
                rect,
                commands,
            } => Some((*offset, *rect, commands.len())),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. } => None,
        })
        .collect();
    let unmoved = Point::new(0.0, 0.0);
    assert_eq!(
        clips,
        [(unmoved, pane, 1), (unmoved, pane, 1)],
        "a clip around each line, inside the margins of the chart's area"
    );
}

#[test]
fn a_chart_without_data_draws_the_legend_alone() {
    let (graph, rows) = graph(10, false).unwrap();
    let chart = ShownChart::new(vec![plot(rows, "close")]);
    let commands = chart.draw(&graph, SIZE).unwrap();
    assert_eq!(
        commands.len(),
        2,
        "the background and the legend: {commands:?}"
    );
    assert_eq!(legend(&commands), "close -", "no value yet");
}

#[test]
fn a_chart_draws_each_plot_and_their_last_values() {
    let (graph, rows) = graph(10, true).unwrap();
    let chart = ShownChart::new(vec![plot(rows, "close"), plot(rows, "half")]);
    let commands = chart.draw(&graph, SIZE).unwrap();
    let lines: Vec<&Vec<Point>> = leaves(&commands)
        .into_iter()
        .filter_map(|command| match command {
            Command::Polyline { points, .. } => Some(points),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Clip { .. } => None,
        })
        .collect();
    assert_eq!(lines.len(), 2, "one line a plot");
    // Every row shows: the first at the left of the plot and the last at the right. The y axis
    // fits both plots, from the lowest half (0.5) at the bottom to the highest close (10) at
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
    assert_eq!(
        legend(&commands),
        "close 10.00    half 5.00",
        "the last values"
    );
}

#[test]
fn a_window_too_small_for_the_margins_gets_the_legend_alone() {
    let (graph, rows) = graph(10, true).unwrap();
    let chart = ShownChart::new(vec![plot(rows, "close")]);
    for size in [Size::new(48, 148), Size::new(248, 48)] {
        let commands = chart.draw(&graph, size).unwrap();
        assert_eq!(commands.len(), 2, "{size:?}: {commands:?}");
    }
    assert!(
        (MARGIN - 24.0).abs() < f64::EPSILON,
        "the margins the sizes above are made for"
    );
}

#[test]
fn the_wheel_zooms_around_the_pointer() {
    let (graph, rows) = graph(10, true).unwrap();
    let mut chart = ShownChart::new(vec![plot(rows, "close")]);
    assert_eq!(chart.viewport(), None, "every row shows at first");
    // Pixel 124 is the middle of the plot, at 45 ns.
    assert!(
        chart.input(&graph, &wheel(1.0, 124.0), SIZE).unwrap(),
        "zoomed in"
    );
    assert_eq!(
        range(chart.viewport()),
        Some((9, 81)),
        "a range 1.25 times narrower"
    );
    assert!(
        chart.input(&graph, &wheel(-1.0, 124.0), SIZE).unwrap(),
        "zoomed out"
    );
    assert_eq!(range(chart.viewport()), Some((0, 90)), "back to every row");
    // At the left edge, the first row stays where it is.
    assert!(
        chart.input(&graph, &wheel(-1.0, 24.0), SIZE).unwrap(),
        "zoomed out"
    );
    assert_eq!(
        range(chart.viewport()),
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
    let (graph, rows) = graph(10, true).unwrap();
    let pixels = |y| wheel_by(WheelDelta::Pixels { x: 0.0, y }, 124.0);
    let mut chart = ShownChart::new(vec![plot(rows, "close")]);
    assert!(
        chart.input(&graph, &pixels(100.0), SIZE).unwrap(),
        "zoomed in"
    );
    assert_eq!(
        range(chart.viewport()),
        Some((9, 81)),
        "100 pixels zoom as far as a notch"
    );
    let mut chart = ShownChart::new(vec![plot(rows, "close")]);
    assert!(
        chart.input(&graph, &pixels(10.0), SIZE).unwrap(),
        "zoomed in"
    );
    assert_eq!(
        range(chart.viewport()),
        Some((1, 89)),
        "10 pixels zoom a tenth as far: 1.025 times narrower"
    );
    for y in [f32::NAN, f32::INFINITY] {
        assert!(!chart.input(&graph, &pixels(y), SIZE).unwrap(), "{y}");
    }
    assert_eq!(range(chart.viewport()), Some((1, 89)), "unchanged");
}

#[test]
fn dragging_pans_and_home_shows_every_row_again() {
    let (graph, rows) = graph(10, true).unwrap();
    let mut chart = ShownChart::new(vec![plot(rows, "close")]);
    let pressed = pointer(PointerAction::Pressed(Button::Primary), 124.0, 50.0);
    assert!(
        !chart.input(&graph, &pressed, SIZE).unwrap(),
        "a press draws nothing new"
    );
    // 200 pixels are 90 ns, so 20 pixels to the right is 9 ns earlier.
    let moved = pointer(PointerAction::Moved, 144.0, 50.0);
    assert!(chart.input(&graph, &moved, SIZE).unwrap(), "a drag");
    assert_eq!(range(chart.viewport()), Some((-9, 81)), "panned earlier");
    let released = pointer(PointerAction::Released(Button::Primary), 144.0, 50.0);
    assert!(!chart.input(&graph, &released, SIZE).unwrap(), "a release");
    let moved = pointer(PointerAction::Moved, 184.0, 50.0);
    assert!(
        chart.input(&graph, &moved, SIZE).unwrap(),
        "the crosshair moved"
    );
    assert_eq!(
        range(chart.viewport()),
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
        range(chart.viewport()),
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
    assert!(chart.viewport().is_some(), "still panned");
    let home = key(Key::Named(NamedKey::Home), KeyState::Pressed);
    assert!(chart.input(&graph, &home, SIZE).unwrap(), "Home");
    assert_eq!(chart.viewport(), None, "every row again");
}

#[test]
fn leaving_the_window_ends_a_drag() {
    let (graph, rows) = graph(10, true).unwrap();
    let mut chart = ShownChart::new(vec![plot(rows, "close")]);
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
    assert_eq!(chart.viewport(), None, "no drag after the pointer left");
}

#[test]
fn the_crosshair_follows_the_pointer_and_the_legend_reads_its_row() {
    let (graph, rows) = graph(10, true).unwrap();
    let mut chart = ShownChart::new(vec![plot(rows, "close"), plot(rows, "half")]);
    // Pixel 70 is at 20.7 ns, nearest the row at 20 ns, pixel 68.4.
    chart
        .input(&graph, &pointer(PointerAction::Moved, 70.0, 60.0), SIZE)
        .unwrap();
    let commands = chart.draw(&graph, SIZE).unwrap();
    let crosshair = commands.iter().find_map(|command| match command {
        Command::Segments { stroke, segments } => Some((stroke, segments)),
        Command::FillRects { .. }
        | Command::FillTriangles { .. }
        | Command::Polyline { .. }
        | Command::StrokeRects { .. }
        | Command::Text { .. }
        | Command::Clip { .. } => None,
    });
    let at = 24.0 + 200.0 * 20.0 / 90.0;
    assert_eq!(
        crosshair,
        Some((
            &super::CROSSHAIR_STROKE,
            &vec![
                [Point::new(at, 24.0), Point::new(at, 124.0)],
                [Point::new(24.0, 60.0), Point::new(224.0, 60.0)],
            ]
        )),
        "a line on the row and one through the pointer"
    );
    assert_eq!(
        legend(&commands),
        "close 3.00    half 1.50",
        "the row's values"
    );

    chart
        .input(&graph, &pointer(PointerAction::Left, 0.0, 0.0), SIZE)
        .unwrap();
    let commands = chart.draw(&graph, SIZE).unwrap();
    assert!(
        !commands
            .iter()
            .any(|command| matches!(command, Command::Segments { .. })),
        "no crosshair once the pointer left"
    );
    assert_eq!(
        legend(&commands),
        "close 10.00    half 5.00",
        "the last values again"
    );
}

#[test]
fn the_crosshair_hides_over_the_margins() {
    let (graph, rows) = graph(10, true).unwrap();
    let mut chart = ShownChart::new(vec![plot(rows, "close")]);
    chart
        .input(&graph, &pointer(PointerAction::Moved, 10.0, 60.0), SIZE)
        .unwrap();
    let commands = chart.draw(&graph, SIZE).unwrap();
    assert!(
        !commands
            .iter()
            .any(|command| matches!(command, Command::Segments { .. })),
        "no crosshair over the margin"
    );
    assert_eq!(legend(&commands), "close 10.00", "the last value");

    // Over the legend, in the top margin, and in the bottom one.
    for y in [17.0, 130.0] {
        chart
            .input(&graph, &pointer(PointerAction::Moved, 70.0, y), SIZE)
            .unwrap();
        let commands = chart.draw(&graph, SIZE).unwrap();
        assert!(
            !commands
                .iter()
                .any(|command| matches!(command, Command::Segments { .. })),
            "no crosshair at y {y}"
        );
        assert_eq!(legend(&commands), "close 10.00", "the last value at y {y}");
    }
}

#[test]
fn the_crosshair_shows_on_the_edges_of_the_plot() {
    let (graph, rows) = graph(10, true).unwrap();
    let mut chart = ShownChart::new(vec![plot(rows, "close")]);
    // The plot runs from the top margin to the bottom one, both edges included.
    for y in [24.0, 124.0] {
        assert!(
            (f64::from(y) - MARGIN).abs() < f64::EPSILON
                || (f64::from(y) - (f64::from(SIZE.height) - MARGIN)).abs() < f64::EPSILON,
            "y {y} is on an edge of the plot"
        );
        chart
            .input(&graph, &pointer(PointerAction::Moved, 70.0, y), SIZE)
            .unwrap();
        let commands = chart.draw(&graph, SIZE).unwrap();
        assert!(
            commands
                .iter()
                .any(|command| matches!(command, Command::Segments { .. })),
            "a crosshair at y {y}"
        );
    }
}

#[test]
fn a_chart_in_part_of_a_window_draws_there() {
    let (graph, rows) = graph(10, true).unwrap();
    let chart = ShownChart::new(vec![plot(rows, "close")]);
    let area = |left: f64, right: f64| Area {
        x: Span::new(left, right),
        y: Span::new(10.0, 158.0),
    };
    let commands = chart.draw_in(&graph, area(248.0, 496.0)).unwrap();
    let Some(Command::Text { origin, .. }) = commands.last() else {
        panic!("no legend: {commands:?}");
    };
    assert_eq!(
        *origin,
        Point::new(272.0, 27.0),
        "the legend's corner moved with the chart"
    );
    assert_eq!(
        commands.len(),
        3,
        "the background, a line and the legend: {commands:?}"
    );
    assert_eq!(
        commands.first(),
        Some(&Command::FillRects {
            color: Paint::Token(ColorToken::Background),
            rects: vec![Rect {
                x: 248.0,
                y: 10.0,
                width: 248.0,
                height: 148.0,
            }],
        }),
        "the background fills the chart's area first"
    );
    let narrow = chart.draw_in(&graph, area(248.0, 290.0)).unwrap();
    assert_eq!(narrow.len(), 2, "too narrow for the margins: {narrow:?}");
    let short = Area {
        x: Span::new(0.0, 248.0),
        y: Span::new(100.0, 140.0),
    };
    let short = chart.draw_in(&graph, short).unwrap();
    assert_eq!(short.len(), 2, "too short for the margins: {short:?}");
}

#[test]
fn a_view_panned_past_the_data_draws_no_lines_and_can_come_back() {
    let (graph, rows) = graph(10, true).unwrap();
    let mut chart = ShownChart::new(vec![plot(rows, "close")]);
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
        range(chart.viewport()),
        Some((90, 180)),
        "the last row at the left edge"
    );
    chart
        .input(&graph, &pointer(PointerAction::Moved, 0.0, 50.0), SIZE)
        .unwrap();
    assert_eq!(
        range(chart.viewport()),
        Some((101, 191)),
        "past the last row"
    );
    let commands = chart.draw(&graph, SIZE).unwrap();
    assert_eq!(
        commands.len(),
        2,
        "the background and the legend: {commands:?}"
    );
    chart
        .input(&graph, &pointer(PointerAction::Moved, 224.0, 50.0), SIZE)
        .unwrap();
    assert_eq!(range(chart.viewport()), Some((0, 90)), "dragged back");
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
    let chart = ShownChart::new(vec![plot(node, "close")]);
    let commands = chart.draw(&graph, SIZE).unwrap();
    assert_eq!(
        commands.len(),
        2,
        "the background and the legend: {commands:?}"
    );
}

#[test]
fn a_plot_of_a_missing_column_fails_to_draw() {
    let (graph, rows) = graph(10, true).unwrap();
    let chart = ShownChart::new(vec![plot(rows, "volume")]);
    let error = chart.draw(&graph, SIZE).unwrap_err();
    assert_eq!(
        error.to_string(),
        "can't plot: the dataset has no f64 column `volume`"
    );
}

#[test]
fn every_row_shows_until_the_user_moves_the_view() {
    let (graph, rows) = graph(10, true).unwrap();
    let chart = ShownChart::new(vec![plot(rows, "close")]);
    let viewport = chart.current_viewport(&graph).unwrap().unwrap();
    assert_eq!(range(Some(viewport)), Some((0, 90)), "every row");
    assert_eq!(
        chart.view.visible_values(&graph, &viewport).unwrap(),
        Some(Span::new(1.0, 10.0)),
        "the closes"
    );
}

#[test]
fn one_row_gets_a_nanosecond_of_room() {
    let (graph, rows) = graph(1, true).unwrap();
    let chart = ShownChart::new(vec![plot(rows, "close")]);
    let viewport = chart.current_viewport(&graph).unwrap();
    assert_eq!(
        range(viewport),
        Some((0, 1)),
        "the row's time and a nanosecond after"
    );
    let commands = chart.draw(&graph, SIZE).unwrap();
    assert_eq!(legend(&commands), "close 1.00", "the row's value");
}

#[test]
fn the_view_shows_and_moves_the_charts_range() {
    let (graph, rows) = graph(10, true).unwrap();
    let mut chart = ShownChart::new(vec![plot(rows, "close")]);
    chart.chart.viewport = Some(Viewport::new(Timestamp(20), Timestamp(40)).unwrap());
    let commands = chart.draw(&graph, SIZE).unwrap();
    assert_eq!(legend(&commands), "close 10.00", "the last value");
    let first_point = leaves(&commands)
        .into_iter()
        .find_map(|command| match command {
            Command::Polyline { points, .. } => points.first().copied(),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Clip { .. } => None,
        });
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
        range(chart.viewport()),
        Some((18, 38)),
        "panned from the range"
    );
}

#[test]
fn a_click_doesnt_stop_a_chart_following_new_rows() {
    let (graph, rows) = graph(10, true).unwrap();
    let mut chart = ShownChart::new(vec![plot(rows, "close")]);
    let pressed = pointer(PointerAction::Pressed(Button::Primary), 124.0, 50.0);
    chart.input(&graph, &pressed, SIZE).unwrap();
    let still = pointer(PointerAction::Moved, 124.0, 50.0);
    chart.input(&graph, &still, SIZE).unwrap();
    assert_eq!(chart.viewport(), None, "a move to the same point");
    let moved = pointer(PointerAction::Moved, 144.0, 50.0);
    chart.input(&graph, &moved, SIZE).unwrap();
    assert!(chart.viewport().is_some(), "a drag stops it");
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
    let (graph, rows) = graph(10, true).unwrap();
    for case in TOUCH_CASES {
        let mut chart = ShownChart::new(vec![plot(rows, "close")]);
        for (step, &(phase, finger, x, changed)) in case.touches.iter().enumerate() {
            let input = touch(phase, finger, x);
            assert_eq!(
                chart.input(&graph, &input, SIZE).unwrap(),
                changed,
                "{}: touch {step} changed the chart",
                case.name
            );
        }
        assert_eq!(range(chart.viewport()), case.range, "{}", case.name);
    }
}

#[test]
fn fingers_zoom_from_a_spread_of_sixteen_pixels() {
    let (graph, rows) = graph(10, true).unwrap();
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
        let mut chart = ShownChart::new(vec![plot(rows, "close")]);
        for input in [
            touch(TouchPhase::Started, 1, first),
            touch(TouchPhase::Started, 2, second),
            touch(TouchPhase::Moved, 2, to),
        ] {
            chart.input(&graph, &input, SIZE).unwrap();
        }
        let shown = range(chart.viewport()).map(|(start, end)| end - start);
        assert!(
            shown.is_some_and(|shown| shown.abs_diff(width) <= 1),
            "{name}: {shown:?} ns shown"
        );
    }
}

#[test]
fn a_pinch_that_moves_nothing_keeps_a_chart_following_new_rows() {
    let (graph, rows) = graph(10, true).unwrap();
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
        let mut chart = ShownChart::new(vec![plot(rows, "close")]);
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
        assert_eq!(chart.viewport(), None, "{name} set a viewport");
    }
}

#[test]
fn a_finger_off_the_screen_pans_nothing() {
    let (graph, rows) = graph(10, true).unwrap();
    for x in [f32::NAN, f32::INFINITY] {
        let mut chart = ShownChart::new(vec![plot(rows, "close")]);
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
    let (graph, rows) = graph(10, true).unwrap();
    let mut chart = ShownChart::new(vec![plot(rows, "close")]);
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
