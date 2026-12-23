#![expect(
    clippy::float_cmp,
    reason = "a grid line and its label take the same pixel, to the bit"
)]

use achart_draw::theme::DashToken;
use achart_draw::{Dash, Length, Stroke};

use super::*;
use crate::GridLines;

const BOTH: GridLines = GridLines {
    horizontal: true,
    vertical: true,
};

/// The grid's lines and the index of its command, if there is a grid. A second command in the
/// grid's stroke fails the test.
fn grid(commands: &[Command]) -> Option<(usize, &Vec<[Point; 2]>)> {
    let stroke = Stroke {
        color: Paint::Token(ColorToken::Grid),
        width: Length::Token(LengthToken::ThinLineWidth),
        dash: Dash::Token(DashToken::Grid),
    };
    let mut grids = commands
        .iter()
        .enumerate()
        .filter_map(|(index, command)| match command {
            Command::Segments {
                stroke: found,
                segments,
            } if *found == stroke => Some((index, segments)),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        });
    let first = grids.next();
    assert_eq!(grids.next(), None, "one command draws the whole grid");
    first
}

/// The x of each line down the plot and the y of each line across it, checking that they span
/// `x` and `y`.
fn grid_positions(commands: &[Command], x: [f32; 2], y: [f32; 2]) -> (Vec<f32>, Vec<f32>) {
    let (mut down, mut across) = (Vec::new(), Vec::new());
    for [from, to] in grid(commands)
        .map(|(_, lines)| lines.as_slice())
        .unwrap_or_default()
    {
        if from.x == to.x {
            assert_eq!([from.y, to.y], y, "a vertical line runs the plot's height");
            down.push(from.x);
        } else {
            assert_eq!(from.y, to.y, "a grid line is upright or level");
            assert_eq!([from.x, to.x], x, "a horizontal line runs the plot's width");
            across.push(from.y);
        }
    }
    (down, across)
}

/// The x of each time label and the y of each value label's tick on an unmeasured draw.
fn labelled_positions(commands: &[Command], plot_bottom: f32) -> (Vec<f32>, Vec<f32>) {
    let (mut times, mut values) = (Vec::new(), Vec::new());
    for (_, origin) in placed_labels(commands) {
        if origin.y == plot_bottom + super::super::TIME_LABEL_DROP {
            times.push(origin.x);
        } else {
            values.push(origin.y - super::super::LABEL_DROP);
        }
    }
    (times, values)
}

#[test]
fn a_grid_line_runs_through_every_labelled_tick_behind_the_series() {
    let (graph, id) = one_chart();
    let mut on_sessions = ShownChart::new(id);
    on_sessions
        .view
        .set_sessions(sessions(&[(0, 30), (60, 100)]))
        .unwrap();
    let (two_graph, mut two_panes) = two_pane_chart();
    // The lower pane's highest tick would be on the divider, so its label would be left out.
    let lower = two_panes.chart.panes.panes()[1].axes[0];
    let margins = AxisMargins {
        top: 0.2,
        bottom: 0.0,
    };
    let lowered = YAxis { margins, ..lower };
    two_panes.chart.panes.set_axis(lowered).unwrap();
    let log = ShownChart::with_panes(id, log_panes());
    for (mut graph, mut chart, least_across, case) in [
        (graph, ShownChart::new(id), 2, "one pane"),
        (two_graph, two_panes, 3, "two panes"),
        (one_chart().0, log, 2, "a log axis"),
        (one_chart().0, on_sessions, 2, "session time"),
    ] {
        // Away from the window's corner, so the plot spans pixels 324 to 748 across and 224 to
        // 424 down.
        let area = Area {
            x: Span::new(300.0, 804.0),
            y: Span::new(200.0, 448.0),
        };
        let commands = chart.draw_in(&mut graph, area).unwrap();
        let (down, across) = grid_positions(&commands, [324.0, 748.0], [224.0, 424.0]);
        assert!(down.len() >= 2, "{case}: {} lines down", down.len());
        assert!(
            across.len() >= least_across,
            "{case}: {} lines across",
            across.len()
        );
        assert_eq!(
            (down, across),
            labelled_positions(&commands, 424.0),
            "{case}"
        );
        let first_series = commands
            .iter()
            .position(|command| matches!(command, Command::Clip { .. }));
        assert_eq!(
            (grid(&commands).map(|(index, _)| index), first_series),
            (Some(1), Some(2)),
            "{case}: over the background and under the first series"
        );
    }
}

#[test]
fn a_time_tick_without_room_for_its_label_keeps_its_line() {
    let (mut graph, mut chart, _) = shown(10, &["close"]);
    chart.draw(&mut graph, SIZE).unwrap();
    let measured = |graph: &mut Graph, chart: &mut ShownChart, char_width| {
        let measure = FixedMeasure {
            char_width,
            ascent: 8.0,
            descent: 2.0,
        };
        let commands = chart
            .draw_measured(graph, Size::new(900, 148), &Theme::default(), &measure)
            .unwrap();
        let time_y = super::super::LABEL_GAP + measure.ascent + 124.0;
        let labels = placed_labels(&commands)
            .iter()
            .filter(|(_, origin)| origin.y == time_y)
            .count();
        let lines = grid(&commands).unwrap().1;
        (labels, lines.iter().filter(|[a, b]| a.x == b.x).count())
    };
    let (labels, lines) = measured(&mut graph, &mut chart, 1.0);
    assert_eq!(labels, lines, "narrow labels all fit");
    let (labels, lines) = measured(&mut graph, &mut chart, 12.0);
    assert!(
        0 < labels && labels < lines,
        "{labels} of {lines} labels fit"
    );
}

#[test]
fn each_direction_turns_off_on_its_own() {
    let (mut graph, id) = one_chart();
    let mut chart = ShownChart::new(id);
    assert_eq!(chart.view.grid_lines(), BOTH, "both by default");
    let with_grid = chart.draw(&mut graph, SIZE).unwrap();
    let all = grid_positions(&with_grid, [24.0, 224.0], [24.0, 124.0]);
    assert!(!chart.view.set_grid_lines(BOTH), "nothing changed");
    for (horizontal, vertical) in [(true, false), (false, true), (false, false), (true, true)] {
        let lines = GridLines {
            horizontal,
            vertical,
        };
        assert!(chart.view.set_grid_lines(lines), "{lines:?} is a change");
        assert_eq!(chart.view.grid_lines(), lines);
        let commands = chart.draw(&mut graph, SIZE).unwrap();
        let expected = (
            if vertical { all.0.clone() } else { Vec::new() },
            if horizontal {
                all.1.clone()
            } else {
                Vec::new()
            },
        );
        assert_eq!(
            grid_positions(&commands, [24.0, 224.0], [24.0, 124.0]),
            expected,
            "{lines:?}"
        );
        assert_eq!(
            grid(&commands).is_some(),
            horizontal || vertical,
            "{lines:?}: no empty command"
        );
        assert_eq!(
            labels(&commands),
            labels(&with_grid),
            "{lines:?}: labels stay"
        );
    }
    assert_eq!(chart.draws(), 1, "a switch draws no series again");
}

/// The tick heights of the labels on the right and on the left of [`both_axes_chart`], whose
/// plot starts at pixel 24 or later.
fn ticks_by_side(commands: &[Command]) -> (Vec<f32>, Vec<f32>) {
    let (left, right): (Vec<_>, Vec<_>) = placed_labels(commands)
        .into_iter()
        .filter(|(_, origin)| origin.y < 124.0 + super::super::TIME_LABEL_DROP)
        .partition(|(_, origin)| origin.x < 24.0);
    let heights = |labels: Vec<(&str, Point)>| {
        labels
            .iter()
            .map(|(_, origin)| origin.y - super::super::LABEL_DROP)
            .collect()
    };
    (heights(right), heights(left))
}

#[test]
fn only_the_first_labelled_axis_of_a_pane_has_lines() {
    let (mut graph, mut chart) = both_axes_chart();
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    let (right, left) = ticks_by_side(&commands);
    assert!(!left.is_empty(), "the left axis has labels too");
    assert_ne!(right, left, "at other heights");
    // Labels on both sides leave the plot pixels 56 to 224.
    let (_, across) = grid_positions(&commands, [56.0, 224.0], [24.0, 124.0]);
    assert_eq!(across, right, "the right axis is the pane's first");
}

/// Gives an axis with one thing changed.
type ChangeAxis = fn(YAxis) -> YAxis;

#[test]
fn a_first_axis_without_labels_gives_its_lines_to_the_next() {
    let hidden = |axis| YAxis {
        side: AxisSide::Hidden,
        ..axis
    };
    // The step for two ticks is 50, and no multiple of it lies in the range.
    let between_ticks = |axis| YAxis {
        y: YRange::Fixed(Span::new(101.0, 149.0)),
        ..axis
    };
    let cases: [(ChangeAxis, f32, &str); 2] = [
        (hidden, 256.0, "a hidden axis"),
        (between_ticks, 224.0, "an axis without ticks"),
    ];
    for (change, plot_right, case) in cases {
        let (mut graph, mut chart) = both_axes_chart();
        let axis = *chart.chart.panes.axis(AXIS).unwrap();
        chart.chart.panes.set_axis(change(axis)).unwrap();
        let commands = chart.draw(&mut graph, SIZE).unwrap();
        let (right, left) = ticks_by_side(&commands);
        assert_eq!(right, [0.0; 0], "{case} has no labels");
        assert!(!left.is_empty(), "{case}: the next axis has");
        let (_, across) = grid_positions(&commands, [56.0, plot_right], [24.0, 124.0]);
        assert_eq!(across, left, "{case}");
    }
}

#[test]
fn a_chart_without_rows_has_no_grid() {
    let (mut graph, mut chart, _) = shown(0, &["close"]);
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(grid(&commands), None);
}

/// A change to the chart or its window's size.
type Edit = fn(&mut ShownChart, &mut Size);

#[test]
fn only_what_moves_the_ticks_builds_the_grid_again() {
    let (mut graph, mut chart) = two_pane_chart();
    let first = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(chart.view.grids_built, 1, "the first draw");
    for x in [40.0, 120.0, 200.0] {
        let moved = pointer(PointerAction::Moved, x, 50.0);
        chart.input(&graph, &moved, SIZE).unwrap();
        let commands = chart.draw(&mut graph, SIZE).unwrap();
        assert!(crosshair(&commands).is_some(), "a crosshair at {x}");
        assert_eq!(grid(&commands), grid(&first), "the same grid at {x}");
    }
    chart.view.set_locale(Locale {
        decimal_separator: ',',
        ..Locale::default()
    });
    chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(
        chart.view.grids_built, 1,
        "neither the crosshair nor a locale moves a tick"
    );

    let mut size = SIZE;
    let changes: [(&str, Edit); 6] = [
        ("a wider window", |_, size| size.width += 100),
        ("a taller window", |_, size| size.height += 100),
        ("a pan", |chart, _| {
            chart.chart.range =
                ChartRange::Fixed(Viewport::new(Timestamp(5), Timestamp(75)).unwrap());
        }),
        ("a fixed range", |chart, _| {
            let axis = *chart.chart.panes.axis(AXIS).unwrap();
            let y = YRange::Fixed(Span::new(1.0, 20.0));
            chart.chart.panes.set_axis(YAxis { y, ..axis }).unwrap();
        }),
        ("a log axis", |chart, _| {
            chart
                .chart
                .panes
                .set_axis_scale(AXIS, AxisScale::Log)
                .unwrap();
        }),
        ("a pane fewer", |chart, _| {
            let lower = chart.chart.panes.panes()[1].id;
            chart.chart.panes.remove_pane(lower).unwrap();
        }),
    ];
    for (built, (case, change)) in (2..).zip(changes) {
        change(&mut chart, &mut size);
        let commands = chart.draw(&mut graph, size).unwrap();
        assert_eq!(chart.view.grids_built, built, "{case}");
        assert_matches_fresh(&graph, &mut chart, size, &commands, case);
    }
}

#[test]
fn a_zone_moves_the_vertical_lines_with_the_day() {
    const HOUR: i64 = 3_600_000_000_000;
    let mut graph = Graph::new();
    let node = rows(&mut graph, (0..96).map(|hour| hour * HOUR).collect()).unwrap();
    graph.step(Timestamp(0)).unwrap();
    let (id, _) = chart(&mut graph, node, &["close"]).unwrap();
    let mut chart = ShownChart::new(id);
    let utc = chart.draw(&mut graph, SIZE).unwrap();
    chart.view.set_zone(ZoneOffsets::fixed(3 * 3600).unwrap());
    let east = chart.draw(&mut graph, SIZE).unwrap();
    assert_ne!(grid(&utc), grid(&east), "midnight is three hours earlier");
    assert_eq!(
        grid_positions(&east, [24.0, 224.0], [24.0, 124.0]),
        labelled_positions(&east, 124.0)
    );
}
