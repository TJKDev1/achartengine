#![expect(
    clippy::float_cmp,
    reason = "the pixels compared are whole, exact in f32"
)]

use achart_draw::Color;

use super::last_values::price_lines;
use super::*;
use crate::chart::legend_room::legend_size;
use crate::chart::{LabelMeasure, Reading};

/// The plot spans pixels 24 down to 376.
const TALL: Size = Size::new(600, 400);
/// A legend row is 14 pixels tall, and the room for it ends 8 pixels lower.
const ONE_ROW: f32 = 24.0 + 14.0 + 8.0;
const TEN_PIXELS: FixedMeasure = FixedMeasure {
    char_width: 10.0,
    ascent: 9.0,
    descent: 3.0,
};

/// A chart of a line of `closes`, one a microsecond.
fn line_of(closes: &[f64]) -> (Graph, ShownChart) {
    let points: Vec<_> = (0..).step_by(1000).zip(closes.iter().copied()).collect();
    close_series_chart(&points)
}

/// Gives the chart's one axis `margins`.
fn set_margins(chart: &mut Chart, margins: AxisMargins) {
    let axis = *chart.panes.axis(AXIS).unwrap();
    chart.panes.set_axis(YAxis { margins, ..axis }).unwrap();
}

fn measured(graph: &mut Graph, chart: &mut ShownChart) -> Vec<Command> {
    chart
        .draw_measured(graph, TALL, &Theme::default(), &TEN_PIXELS)
        .unwrap()
}

/// The points of the chart's first line.
fn drawn(graph: &mut Graph, chart: &mut ShownChart) -> Vec<Point> {
    lines(&measured(graph, chart))[0].clone()
}

/// The fills behind the legend's rows, which are see-through.
fn backings(commands: &[Command]) -> Vec<Rect> {
    let mut backings = Vec::new();
    for command in commands {
        if let Command::FillRects { color, rects } = command
            && let Paint::Color(Color { a: 200, .. }) = color
        {
            backings.extend(rects);
        }
    }
    backings
}

/// Falling closes, so the highest ones are under the legend.
const FALLING: [f64; 11] = [
    20.0, 19.0, 18.0, 17.0, 16.0, 15.0, 14.0, 13.0, 12.0, 11.0, 10.0,
];

#[test]
fn bars_under_the_legend_stay_below_it() {
    let (mut graph, mut chart) = line_of(&FALLING);
    let points = drawn(&mut graph, &mut chart);
    assert!(
        (points[0].y - ONE_ROW).abs() < 1e-3,
        "the highest is right below the legend: {points:?}"
    );
    assert_eq!(points[10].y, 376.0, "and the lowest where it was");
    assert_eq!(
        backings(&measured(&mut graph, &mut chart)),
        [],
        "no backing"
    );
    chart.view.set_show_legend(false);
    let points = drawn(&mut graph, &mut chart);
    assert_eq!(
        points[0].y, 24.0,
        "without a legend the line fills the pane"
    );
}

#[test]
fn bars_beside_the_legend_keep_the_whole_height() {
    let rising: Vec<f64> = FALLING.iter().rev().copied().collect();
    let (mut graph, mut chart) = line_of(&rising);
    let points = drawn(&mut graph, &mut chart);
    assert_eq!(
        (points[0].y, points[10].y),
        (376.0, 24.0),
        "rising closes fill the pane"
    );

    // The legend is sized for "close 10.00", 110 pixels rounded up to 128, and starts 4 pixels into
    // the plot. With 8 more and half a bar it reaches pixel 167. Closes are about 54 pixels apart,
    // so it covers the ones at 1 to 3 but not at 4.
    for (peak, is_under) in [(1, true), (3, true), (4, false)] {
        let mut closes = [10.0; 11];
        closes[peak] = 20.0;
        let (mut graph, mut chart) = line_of(&closes);
        let top = drawn(&mut graph, &mut chart)[peak].y;
        let expected = if is_under { ONE_ROW } else { 24.0 };
        assert!((top - expected).abs() < 1e-3, "a peak at row {peak}: {top}");
    }
}

#[test]
fn a_log_axis_leaves_the_same_room() {
    let (mut graph, mut chart) = line_of(&FALLING);
    chart.chart.panes = log_panes();
    let points = drawn(&mut graph, &mut chart);
    assert!(
        (points[0].y - ONE_ROW).abs() < 1e-3,
        "the highest close is right below the legend: {points:?}"
    );
    assert_eq!(points[10].y, 376.0, "the lowest stays at the bottom");
}

#[test]
fn the_crosshair_doesnt_move_the_scale() {
    let (mut graph, mut chart) = line_of(&FALLING);
    let points = drawn(&mut graph, &mut chart);
    let draws = chart.draws();
    for x in [30.0, 200.0, 500.0] {
        let moved = pointer(PointerAction::Moved, x, 200.0);
        chart.input(&graph, &moved, TALL).unwrap();
        assert_eq!(drawn(&mut graph, &mut chart), points, "at {x}");
    }
    assert_eq!(chart.draws(), draws, "no series drew again");
}

/// The value `chart` reads at `point`.
fn value_at(graph: &Graph, chart: &ShownChart, point: Point) -> f64 {
    let shown = (chart.id, &chart.chart);
    let found = chart
        .view
        .point_at((graph, &chart.series), shown, TALL.area(), point);
    found.unwrap().unwrap().value.unwrap()
}

#[test]
fn a_point_reads_the_value_the_scale_shows_there() {
    let (mut graph, mut chart) = line_of(&FALLING);
    let points = drawn(&mut graph, &mut chart);
    let value = value_at(&graph, &chart, points[0]);
    assert!((value - 20.0).abs() < 1e-3, "{value} where 20 is drawn");
}

#[test]
fn a_moved_legend_keeps_the_bars_below_its_last_row() {
    let (mut graph, mut chart) = line_of(&FALLING);
    chart.view.set_legend_origin(Some(Point::new(30.0, 60.0)));
    let points = drawn(&mut graph, &mut chart);
    let bottom = 60.0 + 14.0 + 8.0;
    assert!(
        (points[0].y - bottom).abs() < 1e-3,
        "below the moved legend: {points:?}"
    );
}

#[test]
fn a_fixed_axis_stays_and_the_legend_gets_a_backing() {
    let (mut graph, mut chart) = line_of(&FALLING);
    fix_axis(&mut chart.chart, 10.0, 20.0);
    let commands = measured(&mut graph, &mut chart);
    assert_eq!(lines(&commands)[0][0].y, 24.0, "the user's range");
    // The legend is sized as 128 pixels from pixel 28, with 3 more on each side.
    let row = Rect {
        x: 25.0,
        y: 24.0,
        width: 134.0,
        height: 14.0,
    };
    let found = backings(&commands);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!((found[0].y - row.y).abs() < 1e-3, "{found:?}");
    assert_eq!((found[0].x, found[0].width), (row.x, row.width));
    assert_eq!(found[0].height, row.height);
    let behind = commands.iter().position(|command| {
        matches!(
            command,
            Command::FillRects {
                color: Paint::Color(_),
                ..
            }
        )
    });
    let text = commands.iter().position(
        |command| matches!(command, Command::Text { content, .. } if content == "close 10"),
    );
    assert!(behind.unwrap() < text.unwrap(), "behind the text");
}

#[test]
fn a_legend_over_half_the_pane_gets_a_backing_instead() {
    let (mut graph, mut chart) = line_of(&FALLING);
    // The plot is 352 pixels tall, so the legend may reach down to 200.
    for (origin, backed) in [(177.0, false), (178.0, false), (179.0, true)] {
        chart.view.set_legend_origin(Some(Point::new(30.0, origin)));
        let commands = measured(&mut graph, &mut chart);
        assert_eq!(!backings(&commands).is_empty(), backed, "from {origin}");
        let top = lines(&commands)[0][0].y;
        assert_eq!(
            top == 24.0,
            backed,
            "from {origin}: the line starts at {top}"
        );
    }
}

#[test]
fn an_axis_with_a_top_margin_uses_it_for_the_room() {
    // The top margin reaches down to 24 + 352 * 0.05 = 41.6, above the legend's bottom, and to
    // 24 + 352 * 0.5 = 200, far below it.
    for (top, expected) in [(0.05, ONE_ROW), (0.5, 200.0)] {
        let (mut graph, mut chart) = line_of(&FALLING);
        set_margins(&mut chart.chart, AxisMargins { top, bottom: 0.0 });
        let points = drawn(&mut graph, &mut chart);
        assert!((points[0].y - expected).abs() < 1e-3, "{top}: {points:?}");
    }
}

#[test]
fn larger_text_covers_more_bars() {
    // The close at 4 is right of the legend until the text is twice as large.
    let mut closes = [10.0; 11];
    closes[4] = 20.0;
    let (mut graph, mut chart) = line_of(&closes);
    let mut top = |theme: &Theme| {
        let commands = chart
            .draw_measured(&mut graph, TALL, theme, &EmSquare)
            .unwrap();
        lines(&commands)[0][4].y
    };
    assert_eq!(
        top(&Theme::default()),
        24.0,
        "default text leaves the close free"
    );
    let mut layer = Layer::new("large");
    layer.set(LengthToken::TextXs, Value::parse("20").unwrap());
    let y = top(&Theme::default().with(layer));
    assert!(y > 24.0, "larger text covers it: {y}");
}

#[test]
fn equal_low_bars_under_the_legend_leave_the_scale_alone() {
    // A fit over equal closes is widened by 1%, to well above the highest of them.
    // The legend covers the first four of eleven closes.
    for (low, high) in [(1, 1), (4, 7)] {
        let mut closes = vec![100.0; low];
        closes.extend(vec![100.5; high]);
        let (mut graph, mut chart) = line_of(&closes);
        let points = drawn(&mut graph, &mut chart);
        assert_eq!(points[0].y, 376.0, "{low} low: {points:?}");
        assert_eq!(points[low].y, 24.0, "{low} low: {points:?}");
    }
}

#[test]
fn drawing_again_keeps_the_scale() {
    // On the first draw the value labels have the fallback width, and on the second their own.
    for peak in 1..10 {
        let mut closes = [1.0; 11];
        closes[peak] = 2.0;
        let (mut graph, mut chart) = line_of(&closes);
        let first = drawn(&mut graph, &mut chart)[peak].y;
        let again = drawn(&mut graph, &mut chart)[peak].y;
        assert_eq!(first, again, "a peak at {peak}");
    }
}

#[test]
fn an_axis_over_part_of_the_pane_decides_on_its_own_about_the_backing() {
    // The axis has the pixels from 24 to 200, and half of it ends at 112. The legend is 14 pixels
    // tall and keeps 8 more free.
    let half = AxisMargins {
        top: 0.0,
        bottom: 0.5,
    };
    for (margins, origin, is_backed) in [
        (half, 85.0, false),
        (half, 95.0, true),
        (AxisMargins::default(), 95.0, false),
    ] {
        let (mut graph, mut chart) = line_of(&FALLING);
        chart.view.set_legend_origin(Some(Point::new(30.0, origin)));
        set_margins(&mut chart.chart, margins);
        let commands = measured(&mut graph, &mut chart);
        assert_eq!(!backings(&commands).is_empty(), is_backed, "from {origin}");
        let is_full = lines(&commands)[0][0].y == 24.0;
        assert_eq!(is_full, is_backed, "from {origin}: room or a backing");
    }
}

#[test]
fn a_fixed_axis_below_the_legend_needs_no_backing() {
    // The legend takes the upper 22 of the plot's 352 pixels, a sixteenth.
    for (top, is_backed) in [(0.06, true), (0.0625, false), (0.5, false)] {
        let (mut graph, mut chart) = line_of(&FALLING);
        fix_axis(&mut chart.chart, 10.0, 20.0);
        set_margins(&mut chart.chart, AxisMargins { top, bottom: 0.0 });
        let commands = measured(&mut graph, &mut chart);
        assert_eq!(!backings(&commands).is_empty(), is_backed, "from {top}");
    }
}

#[test]
fn a_titled_row_is_as_wide_as_its_pieces_and_mark() {
    let (mut graph, mut chart) = line_of(&FALLING);
    let id = graph.series_in_order().next().unwrap().0;
    let title = LegendTitle {
        name: "EMA".into(),
        detail: "20".into(),
    };
    chart.series.set_legend_titles(vec![(id, title)]);
    measured(&mut graph, &mut chart);
    let measure = FixedMeasure {
        char_width: 12.0,
        ..TEN_PIXELS
    };
    let reading = Reading::of(&graph, &chart.series, chart.id);
    let labels = LabelMeasure {
        theme: &Theme::default(),
        measure: &measure,
        kept: &RefCell::default(),
    };
    let pane = chart.chart.panes.panes()[0].id;
    // "EMA 20 10.00" is 144 pixels and the mark takes more than 16, which rounds up to 192.
    let rows = chart.view.legend_rows(reading, pane, (None, 2));
    let (width, height) = legend_size(&rows, labels);
    assert_eq!((width, height), (192.0, 14.0));
}

#[test]
fn a_legend_moved_right_covers_bars_by_their_place_in_the_plot() {
    // The plot starts at pixel 24 and is 520 pixels wide with the fallback width for the labels. The
    // legend ends at 66 + 128 + 8 = 202, which with half a bar more is just left of the close at 4.
    for (peak, is_under) in [(3, true), (4, false)] {
        let mut closes = [10.0; 11];
        closes[peak] = 20.0;
        let (mut graph, mut chart) = line_of(&closes);
        chart.view.set_legend_origin(Some(Point::new(66.0, 24.0)));
        let top = drawn(&mut graph, &mut chart)[peak].y;
        assert_eq!(top > 24.0, is_under, "a peak at {peak}: {top}");
    }
}

/// Where a line of closes at `low` draws the one at `peak`, which is `step` higher, and where the
/// legend's text ends.
fn peak_and_legend_end(times: &[i64], low: f64, step: f64, peak: usize) -> (Point, f32) {
    let points: Vec<_> = times
        .iter()
        .enumerate()
        .map(|(row, &time)| (time, if row == peak { low + step } else { low }))
        .collect();
    let (mut graph, mut chart) = close_series_chart(&points);
    chart.view.set_last_values(LastValues {
        line: false,
        tags: false,
    });
    // The second draw has the value labels' own width.
    measured(&mut graph, &mut chart);
    let commands = measured(&mut graph, &mut chart);
    let text_end = commands
        .iter()
        .find_map(|command| {
            if let Command::Text {
                origin, content, ..
            } = command
                && content.starts_with("close")
            {
                let characters = u8::try_from(content.len()).unwrap();
                return Some(origin.x + 10.0 * f32::from(characters));
            }
            None
        })
        .unwrap();
    (lines(&commands)[0][peak], text_end)
}

#[test]
fn bars_under_a_legend_with_long_values_stay_below_it() {
    // The first needs six decimals, and the second value labels far wider than the fallback.
    let times: Vec<i64> = (0..200).map(|row| row * 1000).collect();
    for (low, step) in [(1.1, 0.000_02), (100_000.0, 0.2)] {
        let mut covered = 0;
        for peak in (40..70).step_by(2) {
            let (top, end) = peak_and_legend_end(&times, low, step, peak);
            if top.x <= end {
                covered += 1;
                assert!(top.y >= ONE_ROW - 0.01, "{low}: {top:?} under {end}");
            }
        }
        assert!(covered > 3, "{low}: the legend covers {covered} of them");
    }
}

#[test]
fn a_gap_in_time_under_the_legend_covers_no_bars_beside_it() {
    // The legend ends at pixel 164. In the first chart the gap is around that pixel, from the second
    // bar at 43 to the third at 212. In the second it starts at the ninth bar, at pixel 174.
    let gap_there = (0..2).chain(10..30).map(|row| row * 1000).collect();
    let gap_after = (0..9).chain(20..30).map(|row| row * 1000).collect();
    let cases: [(Vec<i64>, _, _); 2] = [(gap_there, 1, 2), (gap_after, 7, 8)];
    for (times, under, beside) in cases {
        let (top, _) = peak_and_legend_end(&times, 10.0, 10.0, under);
        assert!(top.y > 24.0, "the bar at {under}: {top:?}");
        let (top, _) = peak_and_legend_end(&times, 10.0, 10.0, beside);
        assert_eq!(top.y, 24.0, "the bar at {beside}: {top:?}");
    }
}

#[test]
fn a_bar_is_as_wide_as_the_bars_around_the_legend_s_end() {
    // The first and the last three bars are a pixel apart, and the others 54. The legend and the
    // gap after it end at pixel 164. The bar at pixel 187 starts left of that, and the next one, at
    // 242, doesn't.
    let middle = (40..=320).step_by(40);
    let times: Vec<i64> = (0..3).chain(middle).chain(398..=400).collect();
    let (top, _) = peak_and_legend_end(&times, 10.0, 10.0, 5);
    assert_eq!(top.x.round(), 187.0);
    assert!(top.y > 24.0, "it reaches under the legend: {top:?}");
    let (top, _) = peak_and_legend_end(&times, 10.0, 10.0, 6);
    assert_eq!(top.y, 24.0, "the next bar: {top:?}");
}

#[test]
fn a_bar_reaching_under_the_legend_from_the_next_session_is_covered() {
    // The rows at 0 to 11 µs, in sessions that leave out 100 µs after the third.
    let mut points: Vec<_> = (0..3).map(|row| (row * 1000, 10.0)).collect();
    points.extend((0..9).map(|row| (103_000 + row * 1000, 10.0)));
    points[3].1 = 20.0;
    let (mut graph, mut chart) = close_series_chart(&points);
    chart
        .view
        .set_sessions(sessions(&[(0, 3000), (103_000, 112_000)]))
        .unwrap();
    let points = drawn(&mut graph, &mut chart);
    assert!(points[3].x > 163.0, "right of the legend: {points:?}");
    assert!(points[3].x < 200.0, "by less than half a bar: {points:?}");
    assert!((points[3].y - ONE_ROW).abs() < 1e-3, "{points:?}");
}

#[test]
fn a_chart_with_one_bar_keeps_it_below_the_legend() {
    let (mut graph, rows) = graph(1, true).unwrap();
    // The bar goes from 0.5 to 1.
    let (id, _) = chart(&mut graph, rows, &["close", "half"]).unwrap();
    let mut shown = ShownChart::new(id);
    measured(&mut graph, &mut shown);
    let below_two_rows = Point::new(28.0, 24.0 + 2.0 * 14.0 + 8.0);
    let value = value_at(&graph, &shown, below_two_rows);
    assert!((value - 1.0).abs() < 1e-6, "{value} right below the legend");
}

#[test]
fn an_axis_without_series_needs_no_backing() {
    let (mut graph, mut chart) = line_of(&FALLING);
    let pane = chart.chart.panes.panes()[0].id;
    let empty = chart.chart.panes.add_axis(pane, AxisSide::Left).unwrap();
    let axis = *chart.chart.panes.axis(empty).unwrap();
    let y = YRange::Fixed(Span::new(10.0, 20.0));
    chart.chart.panes.set_axis(YAxis { y, ..axis }).unwrap();
    assert_eq!(backings(&measured(&mut graph, &mut chart)), []);
}

#[test]
fn an_unmeasured_draw_takes_back_the_room() {
    let (mut graph, mut chart) = line_of(&FALLING);
    assert!(drawn(&mut graph, &mut chart)[0].y > 24.0, "measured");
    let commands = chart.draw(&mut graph, TALL).unwrap();
    let top = lines(&commands)[0][0];
    assert_eq!(top.y, 24.0, "unmeasured");
    let value = value_at(&graph, &chart, top);
    assert!((value - 20.0).abs() < 1e-3, "{value} where 20 is drawn");
}

#[test]
fn drawing_again_reuses_the_fits() {
    let (mut graph, mut chart) = two_pane_chart();
    measured(&mut graph, &mut chart);
    assert_eq!(
        chart.view.axis_fits_computed, 4,
        "each axis over its bars and over those under the legend"
    );
    measured(&mut graph, &mut chart);
    assert_eq!(chart.view.axis_fits_computed, 4, "all kept");
    assert_eq!(chart.view.axis_fits.len(), 4);
}

#[test]
fn raising_a_second_pane_s_axis_keeps_the_first_pane_s_line_and_decimals() {
    // The upper axis needs four decimals, and the last close needs none.
    let small = (0..11).rev().map(|step| 1.0 + f64::from(step) * 0.0001);
    let times = (0..11).map(|row| Timestamp(row * 1000)).collect();
    let dataset = Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("small", ColumnValues::F64(small.collect())),
            Column::new("close", ColumnValues::F64(FALLING.to_vec())),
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
    let mut panes = PaneLayout::default();
    let (pane, axis) = panes.add_pane(1, 1.0).unwrap();
    let (id, _) = chart(&mut graph, node, &["small"]).unwrap();
    let mut lower = line(node, "close", id);
    (lower.placements[0].pane, lower.placements[0].axis) = (pane, axis);
    graph.add_series(lower).unwrap();
    let mut chart = ShownChart::with_panes(id, panes);
    chart.view.set_last_values(LastValues::default());

    let commands = measured(&mut graph, &mut chart);
    let series = lines(&commands);
    let (upper, lower) = (&series[0], &series[1]);
    assert!(upper[0].y >= ONE_ROW - 0.01, "raised: {upper:?}");
    // The panes meet at pixel 200.
    assert!(lower[0].y >= 176.0 + ONE_ROW - 0.01, "raised: {lower:?}");

    let dashed = price_lines(&commands, [24.0, upper[10].x]);
    assert_eq!(dashed.len(), 1, "{dashed:?}");
    assert!((dashed[0].0 - upper[10].y).abs() < 1e-3, "{dashed:?}");
    let legends: Vec<&str> = texts(&commands).map(|(content, ..)| content).collect();
    assert!(legends.contains(&"small 1.0000"), "{legends:?}");
}

/// The pixels the last-price line runs between, or `None` if it isn't drawn.
fn price_line(commands: &[Command]) -> Option<[f32; 2]> {
    commands.iter().find_map(|command| {
        let Command::Segments { stroke, segments } = command else {
            return None;
        };
        let [[from, to]] = segments.as_slice() else {
            return None;
        };
        let is_price = stroke.color == Paint::Token(ColorToken::LastPrice);
        is_price.then_some([from.x, to.x])
    })
}

/// A chart of a line of `closes` with its last-price line.
fn priced(closes: &[f64]) -> (Graph, ShownChart) {
    let (graph, mut chart) = line_of(closes);
    chart.view.set_last_values(LastValues::default());
    (graph, chart)
}

/// The pixel the last-price line starts at, or `None` if it isn't drawn.
fn line_start(graph: &mut Graph, chart: &mut ShownChart) -> Option<f32> {
    price_line(&measured(graph, chart)).map(|[from, _]| from)
}

/// Rising closes, so the last price is at the top of the plot, beside the legend.
const RISING: [f64; 3] = [10.0, 15.0, 20.0];

#[test]
fn the_last_price_line_starts_right_of_a_legend_it_would_cross() {
    let (mut graph, mut chart) = priced(&RISING);
    let commands = measured(&mut graph, &mut chart);
    let mut drawn = texts(&commands).map(|(content, ..)| content);
    assert!(drawn.any(|text| text == "close 20"), "a value of 20");
    // It counts as "close 20.00", 110 pixels wide from pixel 28, which rounds up to 112, and there
    // is a gap of 8.
    let beside = Some(28.0 + 112.0 + 8.0);
    assert_eq!(
        line_start(&mut graph, &mut chart),
        beside,
        "beside the legend's own row"
    );
    chart.view.set_legend_origin(Some(Point::new(30.0, 60.0)));
    assert_eq!(
        line_start(&mut graph, &mut chart),
        Some(30.0 + 112.0 + 8.0),
        "above a moved legend, where an app draws"
    );
    chart.view.set_legend_origin(None);
    chart.view.set_show_legend(false);
    let across = line_start(&mut graph, &mut chart);
    assert_eq!(across, Some(24.0), "no legend to cross");

    let (mut graph, mut chart) = priced(&FALLING);
    assert_eq!(
        line_start(&mut graph, &mut chart),
        across,
        "below the legend"
    );
}

#[test]
fn the_last_price_line_starts_right_of_the_header_or_the_legend_whichever_is_wider() {
    let (mut graph, mut chart) = priced(&RISING);
    let origin = Some(Point::new(30.0, 60.0));
    assert!(chart.view.set_header_width(Some(150.0)), "changed");
    assert_eq!(
        line_start(&mut graph, &mut chart),
        Some(28.0 + 112.0 + 8.0),
        "a width counts only with an origin"
    );
    chart.view.set_legend_origin(origin);
    for (width, start) in [
        // The legend is wider.
        (80.0, 150.0),
        (112.0, 150.0),
        // Rounded up to a multiple of 4, with a gap of 8.
        (112.5, 154.0),
        (150.0, 190.0),
        (152.0, 190.0),
        (152.5, 194.0),
    ] {
        chart.view.set_header_width(Some(width));
        assert_eq!(chart.view.header_width(), Some(width));
        let from = line_start(&mut graph, &mut chart);
        assert_eq!(from, Some(start), "beside a header {width} wide");
    }
    assert!(!chart.view.set_header_width(Some(152.5)), "the same");

    // Without the legend it clears the header alone, which ends where the legend would start.
    chart.view.set_show_legend(false);
    assert_eq!(line_start(&mut graph, &mut chart), Some(194.0));
    chart.view.set_header_width(None);
    assert_eq!(line_start(&mut graph, &mut chart), Some(24.0), "across");
}

#[test]
fn a_header_width_that_isnt_finite_and_above_0_is_none() {
    let mut view = ChartView::new();
    for width in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        assert!(!view.set_header_width(Some(width)), "{width}: as before");
        assert_eq!(view.header_width(), None, "{width}");
    }
    assert!(view.set_header_width(Some(1.0)));
    assert!(view.set_header_width(Some(f32::NAN)), "gone again");
    assert_eq!(view.header_width(), None);
}

#[test]
fn a_value_that_ends_in_zeros_doesnt_move_the_last_price_line() {
    // Without a precision, 20 and 20.25 are written with as many decimals as they need.
    let start = |last: f64| {
        let (mut graph, mut chart) = priced(&[10.0, 19.75, last]);
        line_start(&mut graph, &mut chart)
    };
    assert_eq!(start(20.0), Some(148.0));
    assert_eq!(start(20.25), Some(148.0));

    let (mut graph, mut chart) = priced(&[10.0, 19.75, 20.0]);
    measured(&mut graph, &mut chart);
    let on_the_second = pointer(PointerAction::Moved, 300.0, 200.0);
    chart.input(&graph, &on_the_second, TALL).unwrap();
    let commands = measured(&mut graph, &mut chart);
    assert_eq!(
        legend_text(&commands),
        ("close 19.75", 28.0),
        "110 pixels wide"
    );
    let from = price_line(&commands).map(|[from, _]| from);
    assert_eq!(from, Some(148.0), "right of the text, which ends at 138");
}

/// The text of the first legend row that starts with "close", and the pixel it starts at.
fn legend_text(commands: &[Command]) -> (&str, f32) {
    let mut rows = texts(commands).filter(|(content, ..)| content.starts_with("close"));
    let (text, _, origin) = rows.next().expect("a legend");
    (text, origin.x)
}

/// A source of rising closes of one decimal.
#[derive(Debug)]
struct OneDecimal;

impl OneDecimal {
    fn dataset() -> Dataset {
        let one_decimal = ColumnMeta {
            precision: Precision::Decimals(1),
            ..ColumnMeta::default()
        };
        let closes = ColumnValues::F64(vec![10.0, 20.0]);
        Dataset::new(
            vec![
                Column::new(
                    "time",
                    ColumnValues::Timestamp(vec![Timestamp(0), Timestamp(10)]),
                ),
                Column::new("close", closes).with_meta(one_decimal),
            ],
            Some("time"),
        )
        .unwrap()
    }
}

impl Node for OneDecimal {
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
fn a_column_with_a_precision_counts_as_it_is_written() {
    let mut graph = Graph::new();
    let description = NodeDescription {
        kind: "one decimal".into(),
        settings: Vec::new(),
        settings_version: 1,
    };
    let source = graph.add_node(Box::new(OneDecimal), description);
    graph.step(Timestamp(0)).unwrap();
    let (id, _) = chart(&mut graph, source, &["close"]).unwrap();
    let mut chart = ShownChart::new(id);
    chart.view.set_last_values(LastValues::default());
    let commands = measured(&mut graph, &mut chart);
    assert_eq!(legend_text(&commands).0, "close 20.0", "100 pixels wide");
    let from = price_line(&commands).map(|[from, _]| from);
    assert_eq!(from, Some(28.0 + 100.0 + 8.0));
}

#[test]
fn a_line_below_the_header_runs_across() {
    let (mut graph, mut chart) = priced(&RISING);
    chart.view.set_show_legend(false);
    chart.view.set_header_width(Some(100.0));
    // The last price is at 24, the top of the plot, and a header clears 8 pixels below its end.
    for (end, start) in [(20.0, 138.0), (16.5, 138.0), (16.0, 24.0), (0.0, 24.0)] {
        chart.view.set_legend_origin(Some(Point::new(30.0, end)));
        let from = line_start(&mut graph, &mut chart);
        assert_eq!(from, Some(start), "a header that ends at {end}");
    }
}

#[test]
fn a_header_is_placed_from_the_charts_own_area() {
    let (mut graph, mut chart) = priced(&RISING);
    chart.view.set_legend_origin(Some(Point::new(30.0, 60.0)));
    chart.view.set_header_width(Some(150.0));
    chart.view.set_show_legend(false);
    let area = Area {
        x: Span::new(500.0, 1100.0),
        y: Span::new(200.0, 600.0),
    };
    let charts = [chart.id];
    chart
        .series
        .before_frame(&mut graph, &mut chart.kinds, &charts);
    let commands = chart
        .view
        .draw_in_measured(
            (&graph, &mut chart.series),
            (chart.id, &chart.chart),
            area,
            (&Theme::default(), &TEN_PIXELS),
        )
        .unwrap();
    assert_eq!(
        price_line(&commands).map(|[from, _]| from),
        Some(500.0 + 30.0 + 152.0 + 8.0)
    );
}

#[test]
fn a_titled_rows_mark_counts_in_the_lines_start() {
    let (mut graph, mut chart) = priced(&RISING);
    let (id, _) = graph.series_in_order().next().unwrap();
    let title = LegendTitle {
        name: "EMA".into(),
        detail: "20".into(),
    };
    chart.series.set_legend_titles(vec![(id, title)]);
    // The mark and its space are 1.4 lines of 14 wide, and "EMA 20 20.00" is 120: 139.6, rounded up.
    assert_eq!(line_start(&mut graph, &mut chart), Some(28.0 + 140.0 + 8.0));
}

#[test]
fn the_last_price_line_starts_right_of_a_backing() {
    let (mut graph, mut chart) = priced(&RISING);
    fix_axis(&mut chart.chart, 10.0, 20.0);
    let commands = measured(&mut graph, &mut chart);
    let backing = backings(&commands)[0];
    let from = price_line(&commands).map(|[from, _]| from);
    assert_eq!(from, Some(28.0 + 128.0 + 8.0));
    assert!(from > Some(backing.x + backing.width), "{backing:?}");
}

#[test]
fn the_crosshair_doesnt_move_the_last_price_lines_start() {
    // The first closes have more digits, so the legend is wider under the crosshair.
    let (mut graph, mut chart) = priced(&[-1_234_567_890.25, -1_234_567_890.25, 20.0]);
    let still = price_line(&measured(&mut graph, &mut chart));
    assert!(still.is_some_and(|[from, _]| from > 24.0), "{still:?}");
    for x in [30.0, 300.0] {
        let moved = pointer(PointerAction::Moved, x, 200.0);
        chart.input(&graph, &moved, TALL).unwrap();
        assert_eq!(
            price_line(&measured(&mut graph, &mut chart)),
            still,
            "at {x}"
        );
    }
}

#[test]
fn a_legend_that_reaches_the_plots_end_leaves_no_last_price_line() {
    let (mut graph, mut chart) = priced(&RISING);
    // The user's range keeps the last price at the top, under the legend.
    fix_axis(&mut chart.chart, 10.0, 20.0);
    // The legend and its gap are 136 pixels wide, and the plot ends at pixel 568.
    for (x, shown) in [(431.0, Some([567.0, 568.0])), (432.0, None), (560.0, None)] {
        chart.view.set_legend_origin(Some(Point::new(x, 20.0)));
        let commands = measured(&mut graph, &mut chart);
        assert_eq!(price_line(&commands), shown, "from {x}");
    }
}
