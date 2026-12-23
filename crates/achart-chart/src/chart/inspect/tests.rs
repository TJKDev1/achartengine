use achart_core::{ChartId, Graph, Placement, SeriesId};
use achart_draw::input::PointerAction;
use achart_draw::text::{Measure, Metrics, Run};
use achart_draw::theme::{ColorToken, DashToken, LengthToken, Mode, Theme, Token};
use achart_draw::{Command, Point, Rect};
use achart_view::{Chart, ChartRange, PaneLayout};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::super::DIVIDER_STROKE;
use super::super::grid::GRID_STROKE;
use super::{DrawList, Inspected, Part, naming_settings};
use crate::testing::{Kinds, PANE, chart, decode, graph, leaves, line, pointer};
use crate::{ChartView, SeriesInstances, Size};

/// The window the chart fills.
const SIZE: Size = Size::new(280, 148);

/// Measures every character as 6 pixels wide, with an ascent of 8 and a descent of 2.
struct Monospace;

impl Measure for Monospace {
    fn measure(&self, run: &Run<'_>) -> Metrics {
        #[expect(
            clippy::cast_precision_loss,
            reason = "the labels are a few characters long"
        )]
        let advance = 6.0 * run.content.chars().count() as f32;
        Metrics {
            advance,
            ascent: 8.0,
            descent: 2.0,
            boundaries: Vec::new(),
        }
    }
}

/// A chart of ten rows with a line of `close` in the top pane and one of `half` in a second
/// pane under it, as a host holds it.
struct Inspecting {
    graph: Graph,
    view: ChartView,
    series: SeriesInstances,
    id: ChartId,
    chart: Chart,
    theme: Theme,
    /// The line in the top pane, then the one in the second.
    lines: [SeriesId; 2],
}

impl Inspecting {
    fn new() -> Self {
        let (mut graph, rows) = graph(10, true).unwrap();
        let mut panes = PaneLayout::default();
        let (lower, lower_axis) = panes.add_pane(1, 1.0).unwrap();
        let (id, upper) = chart(&mut graph, rows, &["close"]).unwrap();
        let mut half = line(rows, "half", id);
        half.placements = vec![Placement {
            chart: id,
            pane: lower,
            axis: lower_axis,
        }];
        let half = graph.add_series(half).unwrap();
        Self {
            graph,
            view: ChartView::new(),
            series: SeriesInstances::new(),
            id,
            chart: Chart {
                range: ChartRange::All,
                panes,
                link: None,
            },
            theme: Theme::new(Mode::Dark),
            lines: [upper[0], half],
        }
    }

    /// Draws as a host does each frame.
    fn draw(&mut self) -> Vec<Command> {
        self.series
            .before_frame(&mut self.graph, &mut Kinds, &[self.id]);
        self.view
            .draw_measured(
                (&self.graph, &mut self.series),
                (self.id, &self.chart),
                SIZE,
                (&self.theme, &Monospace),
            )
            .unwrap()
    }

    fn inspect(&mut self, x: f32, y: f32) -> Option<Inspected> {
        self.view
            .inspect(
                (&self.graph, &mut self.series),
                (self.id, &self.chart),
                (SIZE.area(), Point::new(x, y)),
                (&self.theme, &Monospace),
            )
            .unwrap()
    }
}

/// The midpoint of the first leg of line `index` of `commands`, in draw order.
fn on_line(commands: &[Command], index: usize) -> Point {
    leaves(commands)
        .into_iter()
        .filter_map(|command| match command {
            Command::Polyline { points, .. } => match points.as_slice() {
                [a, b, ..] => Some(Point::new(f32::midpoint(a.x, b.x), f32::midpoint(a.y, b.y))),
                _ => None,
            },
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .nth(index)
        .unwrap()
}

/// The middle of the first text of `commands` with `color`, and its content.
fn on_text(commands: &[Command], wanted: ColorToken) -> (Point, String) {
    commands
        .iter()
        .find_map(|command| match command {
            Command::Text {
                origin,
                content,
                color,
                ..
            } if *color == wanted.into() => {
                Some((Point::new(origin.x + 3.0, origin.y - 3.0), content.clone()))
            }
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .unwrap()
}

/// The middle of the text drawn lowest, a time label under the plot.
fn lowest_text(commands: &[Command]) -> Point {
    commands
        .iter()
        .filter_map(|command| match command {
            Command::Text { origin, .. } => Some(Point::new(origin.x + 3.0, origin.y - 3.0)),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .unwrap()
}

/// The y of the line between the two panes.
fn divider_y(commands: &[Command]) -> (f32, f32) {
    commands
        .iter()
        .find_map(|command| match command {
            Command::Segments { stroke, segments } if *stroke == DIVIDER_STROKE => segments
                .first()
                .map(|[a, b]| (f32::midpoint(a.x, b.x), a.y)),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .unwrap()
}

#[test]
fn a_point_on_a_line_names_its_series_tokens_and_settings() {
    let mut shown = Inspecting::new();
    let commands = shown.draw();
    let at = on_line(&commands, 0);
    let found = shown.inspect(at.x, at.y).unwrap();
    assert_eq!(
        found.part,
        Part::Series(shown.lines[0]),
        "the top pane's line"
    );
    let expected: Vec<Token> = vec![
        ColorToken::Line.into(),
        LengthToken::LineWidth.into(),
        DashToken::Series1.into(),
    ];
    assert_eq!(found.tokens, expected, "colour, width and dashes");
    let settings = decode(b"close").unwrap();
    assert_eq!(
        naming_settings(&found.command, &settings),
        ["color", "line_style"],
        "the settings that name its colour and its dashes"
    );
    assert_eq!(
        found.part.series(),
        Some(shown.lines[0]),
        "the part's series"
    );
}

/// A point on a vertical grid line away from the legend.
fn grid_point(commands: &[Command]) -> Point {
    commands
        .iter()
        .find_map(|command| match command {
            Command::Segments { stroke, segments } if *stroke == GRID_STROKE => segments
                .iter()
                .find(|[a, b]| (a.x - b.x).abs() < 1.0 && a.x > 100.0)
                .map(|[top, _]| Point::new(top.x, top.y + 10.0)),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .unwrap()
}

#[test]
fn chart_parts_name_their_tokens() {
    let mut shown = Inspecting::new();
    let commands = shown.draw();
    let (divider_x, divider) = divider_y(&commands);
    let (label, _) = on_text(&commands, ColorToken::AxisText);
    let time_label = lowest_text(&commands);
    let lower_line = on_line(&commands, 1);
    let cases = [
        (
            Point::new(2.0, 2.0),
            Part::Background,
            ColorToken::Background,
            "the margin",
        ),
        (
            Point::new(divider_x, divider),
            Part::PaneDividers,
            ColorToken::Divider,
            "the line between panes",
        ),
        (
            label,
            Part::ValueLabels(PANE),
            ColorToken::AxisText,
            "a value label",
        ),
        (
            time_label,
            Part::TimeLabels,
            ColorToken::AxisText,
            "a time label",
        ),
        (
            lower_line,
            Part::Series(shown.lines[1]),
            ColorToken::Line,
            "the second pane's line",
        ),
    ];
    for (point, part, colour, case) in cases {
        let found = shown.inspect(point.x, point.y).unwrap();
        assert_eq!(found.part, part, "{case}");
        assert_eq!(found.tokens.first(), Some(&colour.into()), "{case}");
        let series = match part {
            Part::Series(series) => Some(series),
            Part::Background
            | Part::Grid
            | Part::ValueLabels(_)
            | Part::PaneDividers
            | Part::TimeLabels
            | Part::LastPriceLine(_)
            | Part::ValueTag(_)
            | Part::Legend(_) => None,
        };
        assert_eq!(found.part.series(), series, "{case}: its series");
    }
    assert_eq!(shown.inspect(-5.0, 2.0), None, "outside the chart");
    assert_eq!(
        shown.inspect(2.0, 2.0).unwrap().tokens,
        [ColorToken::Background.into()]
    );
}

#[test]
fn a_grid_line_names_the_grid_and_its_tokens() {
    let mut shown = Inspecting::new();
    let commands = shown.draw();
    let grid = grid_point(&commands);
    let found = shown.inspect(grid.x, grid.y).unwrap();
    assert_eq!(found.part, Part::Grid, "a grid line");
    assert_eq!(found.part.series(), None, "the grid is no series'");
    let expected: Vec<Token> = vec![
        ColorToken::Grid.into(),
        LengthToken::ThinLineWidth.into(),
        DashToken::Grid.into(),
    ];
    assert_eq!(
        found.tokens, expected,
        "the grid's colour, width and dashes"
    );
}

#[test]
fn each_legend_line_names_its_series() {
    let mut shown = Inspecting::new();
    let commands = shown.draw();
    let legend = commands
        .iter()
        .filter_map(|command| match command {
            Command::Text { origin, color, .. } if *color == ColorToken::Line.into() => {
                Some(Point::new(origin.x + 3.0, origin.y - 3.0))
            }
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect::<Vec<_>>();
    let [upper, lower] = legend.as_slice() else {
        panic!("a legend line in each pane: {legend:?}");
    };
    let found = shown.inspect(upper.x, upper.y).unwrap();
    assert_eq!(
        found.part,
        Part::Legend(shown.lines[0]),
        "the top pane's legend"
    );
    let found = shown.inspect(lower.x, lower.y).unwrap();
    assert_eq!(
        found.part,
        Part::Legend(shown.lines[1]),
        "the second pane's legend"
    );
}

#[test]
fn the_crosshair_under_the_pointer_gives_way_to_what_it_crosses() {
    let mut shown = Inspecting::new();
    let at = on_line(&shown.draw(), 0);
    shown
        .view
        .input(
            &shown.graph,
            (shown.id, &mut shown.chart),
            &pointer(PointerAction::Moved, at.x, at.y),
            SIZE,
        )
        .unwrap();
    let commands = shown.draw();
    let crosshair = commands.iter().any(|command| {
        matches!(command, Command::Segments { stroke, .. }
            if stroke.color == ColorToken::Crosshair.into())
    });
    assert!(crosshair, "the crosshair is drawn at the pointer");
    let found = shown.inspect(at.x, at.y).unwrap();
    assert_eq!(
        found.part,
        Part::Series(shown.lines[0]),
        "the line under it"
    );
}

#[test]
fn only_an_inspect_draw_records_parts_and_it_draws_the_same_list() {
    let mut shown = Inspecting::new();
    let before = shown.draw();
    assert!(!shown.view.recorded_parts, "a normal draw records no parts");
    assert!(shown.inspect(2.0, 2.0).is_some(), "the margin");
    assert!(shown.view.recorded_parts, "an inspect draw does");
    let after = shown.draw();
    assert!(
        !shown.view.recorded_parts,
        "and the next normal draw doesn't"
    );
    assert_eq!(before, after, "the inspect draw changed nothing");
}

#[test]
fn a_part_that_drew_nothing_gives_way_to_the_next() {
    let mut list = DrawList::drawing();
    list.mark(Part::Background);
    assert_eq!(list.part_at(0), None, "a normal list has no parts");
    let mut list = DrawList::inspecting();
    list.mark(Part::Background);
    list.commands.push(Command::Clip {
        offset: Point::new(0.0, 0.0),
        rect: Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        },
        commands: Vec::new(),
    });
    list.mark(Part::TimeLabels);
    list.mark(Part::Legend(SeriesId(7)));
    let first = list.commands.first().cloned().unwrap();
    list.commands.push(first);
    let cases = [
        (0, Some(Part::Background)),
        (1, Some(Part::Legend(SeriesId(7)))),
        (5, Some(Part::Legend(SeriesId(7)))),
    ];
    for (index, expected) in cases {
        assert_eq!(list.part_at(index), expected, "command {index}");
    }
}

#[test]
fn naming_settings_matches_values_and_leaves_solid_lines_unnamed() {
    use achart_core::settings::Settings;
    use achart_draw::{Color, Dash, Length, Paint, Stroke};
    let settings = Settings::new()
        .with("body", "#010203")
        .with("border", "#010203")
        .with("style", "solid")
        .with("dashes", "{dash.series-2}")
        .with("width", 2_i64);
    let line = |dash: Dash| Command::Segments {
        stroke: Stroke {
            color: Paint::Color(Color::rgb(1, 2, 3)),
            width: Length::Pixels(1.0),
            dash,
        },
        segments: Vec::new(),
    };
    let cases = [
        (
            line(Dash::SOLID),
            vec!["body", "border"],
            "solid names no style",
        ),
        (
            line(Dash::Token(DashToken::Series2)),
            vec!["body", "border", "dashes"],
            "a dash token names its setting",
        ),
        (
            Command::FillRects {
                color: Paint::Token(ColorToken::Up),
                rects: Vec::new(),
            },
            Vec::new(),
            "a colour no setting names",
        ),
    ];
    for (command, expected, case) in cases {
        assert_eq!(naming_settings(&command, &settings), expected, "{case}");
    }
}
