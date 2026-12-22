#![expect(
    clippy::float_cmp,
    reason = "the pixels compared are whole or halves, exact in f32"
)]

use achart_draw::theme::{BuiltIn, DashToken, Mode};
use achart_draw::{Color, Dash, DashPattern, Length, Stroke};
use achart_view::Latest;
use core::time::Duration;

use super::super::last_values::{TagLine, ValueTag, insert_if_fits, separate};
use super::*;
use crate::testing::Kinds;

/// The colour of a tag's text on a draw without a theme.
const PLAIN_INK: Paint = Paint::Token(ColorToken::Background);

/// The y and the colour of each last-price line, checking that it is dashed and spans `x`.
fn price_lines(commands: &[Command], x: [f32; 2]) -> Vec<(f32, Paint)> {
    let mut lines = Vec::new();
    for command in commands {
        let Command::Segments { stroke, segments } = command else {
            continue;
        };
        if stroke.dash == Dash::Token(DashToken::Grid) || stroke.dash == Dash::SOLID {
            continue;
        }
        let dashed = Stroke {
            color: stroke.color,
            width: Length::Token(LengthToken::ThinLineWidth),
            dash: Dash::Pattern(DashPattern::new(&[2.0, 3.0]).unwrap()),
        };
        assert_eq!(*stroke, dashed, "a thin dashed line");
        for [from, to] in segments {
            assert_eq!(
                [*from, *to],
                [Point::new(x[0], from.y), Point::new(x[1], from.y)],
                "a level line across the plot"
            );
            lines.push((from.y, stroke.color));
        }
    }
    lines
}

/// A tag as drawn: its fill and the texts on it.
#[derive(Debug, PartialEq)]
struct Tag<'a> {
    fill: Paint,
    rect: Rect,
    texts: Vec<(&'a str, Paint, Point)>,
}

/// The tags in draw order: each fill after the background, with the texts inside it.
fn tags(commands: &[Command]) -> Vec<Tag<'_>> {
    let mut tags = Vec::new();
    for command in commands.iter().skip(1) {
        if let Command::FillRects { color, rects } = command {
            assert_eq!(rects.len(), 1, "a tag is one rectangle");
            let rect = rects[0];
            let inside = |at: Point| {
                (rect.x..rect.x + rect.width).contains(&at.x)
                    && (rect.y..rect.y + rect.height).contains(&at.y)
            };
            tags.push(Tag {
                fill: *color,
                rect,
                texts: texts(commands)
                    .filter(|&(_, _, origin)| inside(origin))
                    .collect(),
            });
        }
    }
    tags
}

/// The first line of each tag.
fn tag_values(commands: &[Command]) -> Vec<&str> {
    tags(commands).iter().map(|tag| tag.texts[0].0).collect()
}

/// A chart of ten rows with a line of each of `columns` that draws the last values.
fn with_last_values(columns: &[&str]) -> (Graph, ShownChart, Vec<SeriesId>) {
    let (graph, mut chart, series) = shown(10, columns);
    chart.view.set_last_values(LastValues::default());
    (graph, chart, series)
}

/// Puts the chart's one axis on the fixed range from `low` to `high`.
fn fix_axis(chart: &mut Chart, low: f64, high: f64) {
    let axis = *chart.panes.axis(AXIS).unwrap();
    let y = YRange::Fixed(Span::new(low, high));
    chart.panes.set_axis(YAxis { y, ..axis }).unwrap();
}

/// A chart of one line of `closes`, drawing the last values. `None` is a missing close.
fn closes(closes: &[Option<f64>]) -> LegendHarness {
    let times = (0..).take(closes.len()).map(Timestamp).collect();
    let dataset = Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::with_validity(
                "close",
                ColumnValues::F64(closes.iter().map(|close| close.unwrap_or(-1.0)).collect()),
                Validity::from_bools(closes.iter().map(Option::is_some)),
            ),
        ],
        Some("time"),
    )
    .unwrap();
    let mut harness = LegendHarness::new(dataset, Vec::new(), &[("line", b"close")]);
    harness.view.set_last_values(LastValues::default());
    harness
}

#[test]
fn the_main_series_has_a_line_and_every_series_a_tag() {
    let (mut graph, mut chart, series) = with_last_values(&["close", "half"]);
    fix_axis(&mut chart.chart, 0.0, 20.0);
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    // The last close is 10 and the last half 5, on 100 pixels from 0 at 124 up to 20 at 24.
    let price = ColorToken::LastPrice.into();
    assert_eq!(price_lines(&commands, [24.0, 224.0]), [(74.0, price)]);
    // A tag fills its axis's 56 pixels, 14 for its line of text and 2 on each side of it.
    let tag = |fill, value, y: f32| Tag {
        fill,
        rect: Rect {
            x: 224.0,
            y: y - 9.0,
            width: 56.0,
            height: 18.0,
        },
        texts: vec![(value, PLAIN_INK, Point::new(230.0, y + 4.0))],
    };
    let line = ColorToken::Line.into();
    assert_eq!(
        tags(&commands),
        [tag(price, "10", 74.0), tag(line, "5", 99.0)]
    );

    chart.view.snap_to(Some(series[1]));
    let snapped = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(
        tags(&snapped),
        tags(&commands),
        "whatever the crosshair snaps to"
    );
}

/// Two bars, the last from 2 to a close of 5, and a high of 9.
fn rising_bars() -> Dataset {
    let rows = [(0, [1.0, 9.0, 1.0, 2.0]), (10, [2.0, 9.0, 1.0, 5.0])];
    ohlc_dataset(&rows, None)
}

#[test]
fn the_main_series_is_the_one_the_readout_shows() {
    let dataset = rising_bars();
    let blank = legend_bound(dataset.schema(), &[]);
    let kinds = [("blank", &b""[..]), ("line", b"close"), ("line", b"high")];
    let mut harness = LegendHarness::new(dataset, vec![("blank", blank)], &kinds);
    harness.view.set_last_values(LastValues::default());
    let commands = harness.draw(SIZE);
    let readout = harness
        .view
        .readout(
            (&harness.graph, &harness.series),
            (harness.id, &harness.chart),
            SIZE.area(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(readout.value, "5", "the first series with a legend");
    let main: Vec<_> = tags(&commands)
        .into_iter()
        .filter(|tag| tag.fill == ColorToken::LastPriceUp.into())
        .map(|tag| tag.texts[0].0)
        .collect();
    assert_eq!(main, ["5"]);
    assert_eq!(price_lines(&commands, [24.0, 224.0]).len(), 1);
}

#[test]
fn the_main_series_is_one_of_the_others_in_a_lower_pane() {
    let (mut graph, mut chart) = two_pane_chart();
    chart.view.set_last_values(LastValues::default());
    let (main, ..) = graph.series_in_pane(chart.id, PANE).next().unwrap();
    let lower = &chart.chart.panes.panes()[1];
    let mut both = graph.series(main).unwrap().clone();
    both.placements.push(Placement {
        chart: chart.id,
        pane: lower.id,
        axis: lower.axes[0].id,
    });
    graph.set_series(main, both).unwrap();
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(price_lines(&commands, [24.0, 224.0]).len(), 1);
    let main_tags: Vec<_> = tags(&commands)
        .iter()
        .filter(|tag| tag.fill == ColorToken::LastPrice.into())
        .map(|tag| tag.rect.y)
        .collect();
    assert_eq!(main_tags, [24.0], "in the top pane alone");
}

#[test]
fn a_value_that_isnt_a_close_has_no_direction() {
    let mut harness = LegendHarness::new(rising_bars(), Vec::new(), &[("line", b"high")]);
    harness.view.set_last_values(LastValues::default());
    let commands = harness.draw(SIZE);
    assert_eq!(tags(&commands)[0].fill, ColorToken::LastPrice.into());
}

/// A chart of a line of ten closes on its axis from 1 to 10 and on a second axis on `side` from
/// 0 to 20.
fn on_two_axes(side: AxisSide) -> (Graph, ShownChart) {
    let (mut graph, rows) = graph(10, true).unwrap();
    let (id, series) = chart(&mut graph, rows, &["close"]).unwrap();
    let mut panes = PaneLayout::default();
    let second = panes.add_axis(PANE, side).unwrap();
    let axis = *panes.axis(second).unwrap();
    let y = YRange::Fixed(Span::new(0.0, 20.0));
    panes.set_axis(YAxis { y, ..axis }).unwrap();
    let mut both = graph.series(series[0]).unwrap().clone();
    both.placements.push(Placement {
        chart: id,
        pane: PANE,
        axis: second,
    });
    graph.set_series(series[0], both).unwrap();
    let mut chart = ShownChart::with_panes(id, panes);
    chart.view.set_last_values(LastValues::default());
    (graph, chart)
}

#[test]
fn a_main_series_on_two_axes_has_one_line_and_a_tag_on_each() {
    let (mut graph, mut chart) = on_two_axes(AxisSide::Left);
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    let price = ColorToken::LastPrice.into();
    assert_eq!(
        price_lines(&commands, [56.0, 224.0]),
        [(24.0, price)],
        "on the first axis, whose range ends at 10"
    );
    assert_eq!(tag_values(&commands), ["10", "10"]);
}

#[test]
fn the_first_axis_of_the_main_series_has_the_time_left_and_goes_first() {
    let (mut graph, mut chart) = on_two_axes(AxisSide::Right);
    chart.view.set_bar_time_left(Some(Duration::from_secs(252)));
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    let drawn = tags(&commands);
    let lines: Vec<_> = drawn.iter().map(|tag| tag.texts.len()).collect();
    assert_eq!(lines, [2, 1], "the first axis's tag is the higher one");
    // The plot is 24 pixels tall, room for one tag without its time left.
    let commands = chart.draw(&mut graph, Size::new(280, 72)).unwrap();
    let drawn = tags(&commands);
    assert_eq!(drawn.len(), 1, "{drawn:?}");
    assert_eq!(drawn[0].rect.y, 24.0, "at the first axis's value");
}

#[test]
fn the_line_and_the_tags_turn_off_on_their_own() {
    let (mut graph, mut chart, _) = with_last_values(&["close"]);
    assert_eq!(chart.view.last_values(), LastValues::default());
    assert!(
        !chart.view.set_last_values(LastValues::default()),
        "the same"
    );
    for (line, tags_on) in [(false, true), (true, false), (false, false), (true, true)] {
        let marks = LastValues {
            line,
            tags: tags_on,
        };
        assert!(chart.view.set_last_values(marks), "{marks:?} is a change");
        assert_eq!(chart.view.last_values(), marks);
        let commands = chart.draw(&mut graph, SIZE).unwrap();
        assert_eq!(
            (
                price_lines(&commands, [24.0, 224.0]).len(),
                tags(&commands).len()
            ),
            (usize::from(line), usize::from(tags_on)),
            "{marks:?}"
        );
    }
    assert_eq!(chart.draws(), 1, "a switch draws no series again");
}

#[test]
fn a_bar_colours_the_last_price_by_its_direction() {
    for (open, close, token, case) in [
        (100.0, 103.0, ColorToken::LastPriceUp, "a rise"),
        (
            100.0,
            100.0,
            ColorToken::LastPriceUp,
            "no change, as candles",
        ),
        (100.0, 99.0, ColorToken::LastPriceDown, "a fall"),
    ] {
        let rows = [
            (0, [100.0, 105.0, 98.0, 101.0]),
            (10, [open, 105.0, 98.0, close]),
        ];
        let dataset = ohlc_dataset(&rows, None);
        let neutral = ColorToken::Neutral.into();
        let bound = legend_bound(
            dataset.schema(),
            &[("open", "O", neutral), ("close", "C", neutral)],
        );
        let mut harness = LegendHarness::new(dataset, vec![("ohlc", bound)], &[("ohlc", b"")]);
        harness.view.set_last_values(LastValues::default());
        let commands = harness.draw(SIZE);
        let lines = price_lines(&commands, [24.0, 224.0]);
        assert_eq!(lines.len(), 1, "{case}");
        assert_eq!(lines[0].1, token.into(), "{case}: the line");
        assert_eq!(tags(&commands)[0].fill, token.into(), "{case}: the tag");
        assert_eq!(
            tag_values(&commands),
            [close.to_string()],
            "{case}: the close"
        );
    }
}

#[test]
fn a_value_that_cant_be_shown_has_no_marks() {
    let marks = |harness: &mut LegendHarness| {
        let commands = harness.draw(SIZE);
        (
            price_lines(&commands, [24.0, 224.0]).len(),
            tags(&commands).len(),
        )
    };
    let shown = (1, 1);
    let hidden = (0, 0);
    let mut empty = closes(&[]);
    assert_eq!(marks(&mut empty), hidden, "no rows");
    let mut missing = closes(&[Some(1.0), Some(2.0), None]);
    assert_eq!(marks(&mut missing), hidden, "a missing last value");
    let mut gap = closes(&[Some(1.0), None, Some(2.0)]);
    assert_eq!(marks(&mut gap), shown, "a gap before it");

    let mut fixed = closes(&[Some(1.0), Some(10.0)]);
    for (low, high, expected, case) in [
        (0.0, 20.0, shown, "in the range"),
        (0.0, 10.0, shown, "at its top"),
        (10.0, 20.0, shown, "at its bottom"),
        (0.0, 9.0, hidden, "above it"),
        (11.0, 20.0, hidden, "under it"),
    ] {
        fix_axis(&mut fixed.chart, low, high);
        assert_eq!(marks(&mut fixed), expected, "{case}");
    }

    let mut log = closes(&[Some(1.0), Some(10.0), Some(0.0)]);
    log.chart
        .panes
        .set_axis_scale(AXIS, AxisScale::Log)
        .unwrap();
    assert_eq!(marks(&mut log), hidden, "zero on a log axis");
}

#[test]
fn a_log_axis_puts_the_marks_on_the_value() {
    let mut harness = closes(&[Some(1.0), Some(10.0), Some(2.0)]);
    harness.chart.panes = log_panes();
    let commands = harness.draw(SIZE);
    let y = log_pixel(2.0);
    let price = ColorToken::LastPrice.into();
    assert_eq!(price_lines(&commands, [24.0, 224.0]), [(y, price)]);
    let tag = &tags(&commands)[0];
    assert!((tag.rect.y + 9.0 - y).abs() < 1e-3, "{tag:?} around {y}");
}

#[test]
fn bars_scrolled_off_to_the_right_keep_their_marks_while_the_axis_shows_them() {
    let (mut graph, mut chart, _) = with_last_values(&["close"]);
    chart.chart.range = ChartRange::Fixed(Viewport::new(Timestamp(0), Timestamp(45)).unwrap());
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(tag_values(&commands), [""; 0], "the axis fits lower closes");
    fix_axis(&mut chart.chart, 0.0, 20.0);
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(tag_values(&commands), ["10"]);
    assert_eq!(price_lines(&commands, [24.0, 224.0]).len(), 1);
}

#[test]
fn the_crosshair_doesnt_change_the_marks() {
    let (mut graph, mut chart, _) = with_last_values(&["close"]);
    let before = chart.draw(&mut graph, SIZE).unwrap();
    let moved = pointer(PointerAction::Moved, 60.0, 50.0);
    chart.input(&graph, &moved, SIZE).unwrap();
    let after = chart.draw(&mut graph, SIZE).unwrap();
    assert_ne!(legend(&before), legend(&after), "the legend moved");
    assert_eq!(tags(&before), tags(&after));
    assert_eq!(chart.draws(), 1, "no series drew again");
}

#[test]
fn tags_go_on_the_side_of_their_axis_and_a_hidden_one_has_none() {
    let (mut graph, mut chart) = both_axes_chart();
    chart.view.set_last_values(LastValues::default());
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    let across: Vec<_> = tags(&commands)
        .iter()
        .map(|tag| {
            assert_eq!(
                tag.rect.y, 24.0,
                "at the top of its axis, whatever the other side has"
            );
            (tag.rect.x, tag.rect.width, tag.texts[0].2.x)
        })
        .collect();
    assert_eq!(across, [(224.0, 56.0, 230.0), (0.0, 56.0, 6.0)]);

    let axis = *chart.chart.panes.axis(AXIS).unwrap();
    let side = AxisSide::Hidden;
    chart.chart.panes.set_axis(YAxis { side, ..axis }).unwrap();
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(tag_values(&commands), ["5"], "the left axis's");
    assert_eq!(
        price_lines(&commands, [56.0, 256.0]).len(),
        1,
        "the line needs no labels"
    );
}

#[test]
fn each_pane_keeps_its_tags_inside() {
    let (mut graph, mut chart) = two_pane_chart();
    chart.view.set_last_values(LastValues::default());
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    // The panes meet at pixel 74. The top pane's axis runs from 0.5 to 10 and the lower one's
    // from 0.5 to 5, so 10 is at the top of one and 5 at the top of the other.
    let tops: Vec<_> = tags(&commands)
        .iter()
        .map(|tag| (tag.texts[0].0, tag.rect.y))
        .collect();
    assert_eq!(tops.len(), 3, "{tops:?}");
    assert_eq!(tops[0], ("10", 24.0));
    assert_eq!(tops[1].0, "5");
    assert_eq!(tops[2], ("5", 74.0));
    assert_eq!(price_lines(&commands, [24.0, 224.0]).len(), 1);
}

#[test]
fn a_tag_leaves_out_the_axis_labels_under_it() {
    let (mut graph, mut chart, _) = with_last_values(&["close"]);
    fix_axis(&mut chart.chart, 0.0, 20.0);
    let drawn = |graph: &mut Graph, chart: &mut ShownChart| {
        let commands = chart.draw(graph, SIZE).unwrap();
        labels(&commands)
            .into_iter()
            .filter(|label| ["0", "10", "20"].contains(label))
            .map(String::from)
            .collect::<Vec<_>>()
    };
    assert_eq!(drawn(&mut graph, &mut chart), ["0", "20"], "10 is tagged");
    // A label is 14 pixels tall and a tag 18, so they overlap when less than 16 pixels apart.
    // On this range 100 pixels show 60, which puts 0 16.7 pixels from the tag at 10.
    fix_axis(&mut chart.chart, -30.0, 30.0);
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert!(labels(&commands).contains(&"0"), "0 is 16.7 pixels away");
    chart.view.set_last_values(LastValues {
        line: true,
        tags: false,
    });
    fix_axis(&mut chart.chart, 0.0, 20.0);
    assert_eq!(drawn(&mut graph, &mut chart), ["0", "10", "20"], "no tags");
}

#[test]
fn a_tag_covers_a_label_as_far_as_their_edges_overlap() {
    // The tag fills pixels 41 to 59, and a label is 14 pixels tall.
    let tag = value_tag(0, 1, 50.0, false);
    let covers = |y| tag.covers(AxisSide::Right, y, None);
    for (y, expected) in [
        (34.0, false),
        (34.5, true),
        (50.0, true),
        (65.5, true),
        (66.0, false),
    ] {
        assert_eq!(covers(y), expected, "a label at {y}");
    }
    assert!(!tag.covers(AxisSide::Left, 50.0, None), "the other side");
    for ascent in [0.0, f32::INFINITY, f32::NAN] {
        let metrics = Metrics {
            advance: 10.0,
            ascent,
            descent: 0.0,
            boundaries: Vec::new(),
        };
        let covers = |y| tag.covers(AxisSide::Right, y, Some(&metrics));
        assert!(
            covers(34.5) && !covers(34.0),
            "an ascent of {ascent} counts as an unmeasured line"
        );
    }
}

#[test]
fn a_tag_leaves_out_a_label_of_the_next_pane() {
    let (mut graph, mut chart) = two_pane_chart();
    // The panes meet at pixel 74, where the lower one labels the top of its range.
    let lower = chart.chart.panes.panes()[1].axes[0];
    let y = YRange::Fixed(Span::new(0.0, 100.0));
    chart.chart.panes.set_axis(YAxis { y, ..lower }).unwrap();
    fix_axis(&mut chart.chart, 10.0, 20.0);
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert!(labels(&commands).contains(&"100"), "without tags");
    chart.view.set_last_values(LastValues::default());
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(tags(&commands)[0].rect.y, 56.0, "at the top pane's bottom");
    assert!(!labels(&commands).contains(&"100"), "{commands:?}");
}

#[test]
fn the_time_left_is_written_under_the_main_value_alone() {
    let (mut graph, mut chart, _) = with_last_values(&["close", "half"]);
    fix_axis(&mut chart.chart, 0.0, 20.0);
    assert!(!chart.view.set_bar_time_left(None), "none yet");
    let left = Duration::from_secs(252);
    assert!(chart.view.set_bar_time_left(Some(left)));
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    let drawn = tags(&commands);
    assert_eq!(
        drawn[0].texts,
        [
            ("10", PLAIN_INK, Point::new(230.0, 78.0)),
            ("04:12", PLAIN_INK, Point::new(230.0, 92.0)),
        ],
        "the value stays on its pixel"
    );
    assert_eq!((drawn[0].rect.y, drawn[0].rect.height), (65.0, 32.0));
    assert_eq!(drawn[1].texts.len(), 1, "another series' tag");
    assert!(chart.view.set_bar_time_left(None), "taken away");
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert_eq!(tags(&commands)[0].texts.len(), 1);
}

#[test]
fn the_time_left_changes_once_a_second_and_ends_with_the_bar() {
    let mut view = ChartView::new();
    let mut text_at = |millis| {
        let changed = view.set_bar_time_left(Some(Duration::from_millis(millis)));
        (view.bar_time_left.clone().unwrap(), changed)
    };
    for (millis, text, changed) in [
        (180_000_000, "2d 2h", true),
        (86_400_000, "1d 0h", true),
        (86_399_000, "23:59:59", true),
        (3_852_000, "1:04:12", true),
        (3_600_000, "1:00:00", true),
        (3_599_000, "59:59", true),
        (61_000, "01:01", true),
        (60_500, "01:01", false),
        (60_000, "01:00", true),
        (1, "00:01", true),
        (0, "00:00", true),
    ] {
        assert_eq!(
            text_at(millis),
            (String::from(text), changed),
            "{millis} ms"
        );
    }
}

#[test]
fn a_measured_tag_fits_its_text_and_widens_its_axis() {
    let (mut graph, mut chart, _) = with_last_values(&["close"]);
    fix_axis(&mut chart.chart, 0.0, 20.0);
    let measure = FixedMeasure {
        char_width: 10.0,
        ascent: 9.0,
        descent: 3.0,
    };
    let theme = Theme::default();
    let commands = chart
        .draw_measured(&mut graph, SIZE, &theme, &measure)
        .unwrap();
    // "20" is 20 pixels wide, and 6 pixels lie on each side of it: 32.
    let tag = &tags(&commands)[0];
    assert_eq!((tag.rect.x, tag.rect.width), (248.0, 32.0));
    assert_eq!((tag.rect.y, tag.rect.height), (66.0, 16.0));
    // The baseline is half of 9 less 3 under the middle.
    assert_eq!(tag.texts[0].2, Point::new(254.0, 77.0));

    chart
        .view
        .set_bar_time_left(Some(Duration::from_secs(4000)));
    let commands = chart
        .draw_measured(&mut graph, SIZE, &theme, &measure)
        .unwrap();
    // "1:06:40" is 70 pixels wide, so the axis takes 82, rounded up to 88.
    let tag = &tags(&commands)[0];
    assert_eq!((tag.rect.x, tag.rect.width), (192.0, 88.0));
    assert_eq!((tag.rect.y, tag.rect.height), (66.0, 28.0));
    assert_eq!(tag.texts[1].2, Point::new(198.0, 89.0));
}

#[test]
fn a_measured_tag_on_the_left_ends_at_the_plot() {
    let (mut graph, mut chart) = both_axes_chart();
    chart.view.set_last_values(LastValues::default());
    let measure = FixedMeasure {
        char_width: 6.0,
        ascent: 8.0,
        descent: 2.0,
    };
    let commands = chart
        .draw_measured(&mut graph, SIZE, &Theme::default(), &measure)
        .unwrap();
    let drawn = tags(&commands);
    let left = drawn.iter().find(|tag| tag.rect.x == 0.0).unwrap();
    let (text, _, origin) = left.texts[0];
    assert_eq!(
        origin.x + text_width(text, 6.0) + super::super::LABEL_GAP,
        left.rect.width,
        "the text ends where the labels do"
    );
}

#[test]
fn the_text_of_a_tag_reads_on_any_series_colour_in_every_theme() {
    let measure = FixedMeasure {
        char_width: 6.0,
        ascent: 8.0,
        descent: 2.0,
    };
    for built_in in BuiltIn::ALL {
        for mode in Mode::ALL {
            let theme = built_in.theme(mode);
            for colour in [
                Paint::Token(ColorToken::Series3),
                Paint::Color(Color::rgb(0x76, 0x76, 0x76)),
                Paint::Color(Color::rgb(0xff, 0xd0, 0x00)),
                Paint::Color(Color::rgb(0x14, 0x24, 0x5c)),
            ] {
                let dataset = ohlc_dataset(&[(0, [1.0, 9.0, 1.0, 2.0]), (10, [2.0; 4])], None);
                let bound = legend_bound(dataset.schema(), &[("close", "C", colour)]);
                let kinds = [("ohlc", &b""[..]), ("ohlc", &b""[..])];
                let mut harness = LegendHarness::new(dataset, vec![("ohlc", bound)], &kinds);
                harness.view.set_last_values(LastValues::default());
                let commands = harness.draw_measured(SIZE, &theme, &measure);
                let drawn = tags(&commands);
                assert_eq!(drawn.len(), 2, "the main series' tag and the other's");
                assert_eq!(drawn[1].fill, colour);
                for tag in drawn {
                    let resolve = |paint| theme.paint(paint, Theme::BACKGROUND_STEP);
                    let ratio = resolve(tag.fill).contrast(resolve(tag.texts[0].1));
                    assert!(
                        ratio >= 4.5,
                        "{} in {mode}: {ratio:.2} on {:?}",
                        built_in.name(),
                        tag.fill
                    );
                }
            }
        }
    }
}

/// The tag of series `index` on the right axis, with `lines` lines of text, for a value at pixel
/// `y`.
fn value_tag(index: u64, lines: usize, y: f64, is_main: bool) -> ValueTag {
    let line = || TagLine {
        content: String::new(),
        metrics: None,
    };
    ValueTag {
        series: SeriesId(index),
        side: AxisSide::Right,
        fill: ColorToken::Line.into(),
        is_main,
        value: line(),
        time_left: (lines == 2).then(line),
        top: y - 9.0,
    }
}

/// Places tags with the lines of text and pixels in `wanted` in a pane from pixel 0 to `room`,
/// the one at index `main` for the main series, and returns each one's index and top, topmost
/// first.
fn placed(wanted: &[(usize, f64)], main: Option<u64>, room: f64) -> Vec<(u64, f64)> {
    let mut tags = Vec::new();
    // The main series is the first with a value.
    for wants_main in [true, false] {
        for (index, &(lines, y)) in (0..).zip(wanted) {
            let is_main = main == Some(index);
            if is_main == wants_main {
                insert_if_fits(&mut tags, value_tag(index, lines, y, is_main), room);
            }
        }
    }
    separate(&mut tags, AxisSide::Right, Span::new(0.0, room));
    tags.iter().map(|tag| (tag.series.0, tag.top)).collect()
}

#[test]
fn overlapping_tags_move_apart_around_the_main_series() {
    // A tag of one line is 18 pixels tall and wants its top 9 above its value; one of two lines
    // is 32 tall.
    let cases = [
        (
            vec![(1, 20.0), (1, 60.0)],
            None,
            vec![(0, 11.0), (1, 51.0)],
            "tags with room stay",
        ),
        (
            vec![(1, 50.0), (1, 52.0), (1, 51.0)],
            None,
            vec![(0, 41.0), (2, 59.0), (1, 77.0)],
            "without the main series they move down, in the order of their values",
        ),
        (
            vec![(1, 48.0), (1, 50.0), (1, 52.0)],
            Some(1),
            vec![(0, 23.0), (1, 41.0), (2, 59.0)],
            "the others make room for the main series",
        ),
        (
            vec![(2, 50.0), (1, 60.0)],
            Some(0),
            vec![(0, 41.0), (1, 73.0)],
            "the time left takes room too",
        ),
        (
            vec![(1, 0.0), (1, 100.0)],
            None,
            vec![(0, 0.0), (1, 82.0)],
            "tags at the pane's edges stay inside it",
        ),
        (
            vec![(1, 5.0), (1, 6.0), (1, 7.0)],
            Some(2),
            vec![(0, 0.0), (1, 18.0), (2, 36.0)],
            "the main series moves when the tags above it need the room",
        ),
        (
            vec![(1, 93.0), (1, 94.0), (1, 95.0)],
            Some(0),
            vec![(0, 46.0), (1, 64.0), (2, 82.0)],
            "or those under it",
        ),
        (
            vec![(1, 50.0), (1, 50.0)],
            None,
            vec![(0, 41.0), (1, 59.0)],
            "equal values keep the order of their series",
        ),
    ];
    for (wanted, main, expected, case) in cases {
        assert_eq!(placed(&wanted, main, 100.0), expected, "{case}");
    }
}

#[test]
fn a_pane_without_room_keeps_the_main_tag_and_then_the_first() {
    let four = [(1, 10.0), (1, 20.0), (1, 30.0), (1, 40.0)];
    let kept = |main, room| -> Vec<u64> {
        placed(&four, main, room)
            .into_iter()
            .map(|(index, _)| index)
            .collect()
    };
    assert_eq!(kept(None, 72.0), [0, 1, 2, 3], "just enough room");
    assert_eq!(kept(None, 71.0), [0, 1, 2], "the last is left out");
    assert_eq!(kept(Some(3), 40.0), [0, 3], "the main series goes first");
    assert_eq!(kept(Some(3), 17.0), [0; 0], "no room for any");
    // With its time left the main series' tag is 32 pixels tall.
    let tall = [(1, 10.0), (2, 20.0), (1, 30.0)];
    assert_eq!(
        placed(&tall, Some(1), 50.0),
        [(0, 0.0), (1, 18.0)],
        "both lines"
    );
    assert_eq!(placed(&tall, Some(1), 32.0), [(1, 0.0)], "just enough room");
    assert_eq!(
        placed(&tall, Some(1), 31.0),
        [(1, 11.0)],
        "the value without the time left"
    );
    assert_eq!(
        placed(&[(1, 9.0), (2, 9.0), (1, 9.0)], Some(0), 40.0),
        [(0, 0.0), (2, 18.0)],
        "a lower tag that still fits"
    );
}

#[test]
fn inspect_names_the_marks_and_their_series() {
    use crate::Part;
    let (mut graph, mut chart, series) = with_last_values(&["close", "half"]);
    fix_axis(&mut chart.chart, 0.0, 20.0);
    chart
        .series
        .before_frame(&mut graph, &mut Kinds, &[chart.id]);
    let measure = FixedMeasure {
        char_width: 6.0,
        ascent: 8.0,
        descent: 2.0,
    };
    let theme = Theme::default();
    let mut inspect = |x, y| {
        let found = chart
            .view
            .inspect(
                (&graph, &mut chart.series),
                (chart.id, &chart.chart),
                (SIZE.area(), Point::new(x, y)),
                (&theme, &measure),
            )
            .unwrap()
            .unwrap();
        (found.part, found.part.series(), found.tokens[0])
    };
    let [main, other] = series[..] else {
        panic!("two series");
    };
    assert_eq!(
        inspect(150.0, 74.0),
        (
            Part::LastPriceLine(main),
            Some(main),
            ColorToken::LastPrice.into()
        )
    );
    assert_eq!(
        inspect(278.0, 74.0),
        (
            Part::ValueTag(main),
            Some(main),
            ColorToken::LastPrice.into()
        )
    );
    assert_eq!(
        inspect(278.0, 99.0),
        (Part::ValueTag(other), Some(other), ColorToken::Line.into())
    );
}

#[test]
fn the_marks_follow_the_newest_bar_of_a_range_with_room() {
    // Bars 20 pixels apart with two of room, so the newest row is 40 pixels before the edge.
    let latest = ChartRange::Latest(Latest::new(20.0, 2.0).unwrap());
    for count in [10, 11, 30] {
        let (mut graph, mut chart, series) = shown(count, &["close"]);
        chart.view.set_last_values(LastValues::default());
        chart.view.snap_to(series.first().copied());
        chart.chart.range = latest;
        let commands = chart.draw(&mut graph, SIZE).unwrap();
        let newest = *lines(&commands)[0].last().unwrap();
        assert_eq!(newest.x, 184.0, "{count} rows: the newest has its room");
        assert_eq!(
            price_lines(&commands, [24.0, 224.0]),
            [(newest.y, ColorToken::LastPrice.into())],
            "{count} rows: a line at its value, through the room to the axis"
        );
        let shown = tags(&commands);
        assert_eq!(shown.len(), 1, "{count} rows: one tag");
        let tag = &shown[0].rect;
        assert_eq!(
            tag.x, 224.0,
            "{count} rows: on the axis, not beside the bar"
        );
        assert!(
            (tag.y..=tag.y + tag.height).contains(&newest.y),
            "{count} rows: {tag:?} is at {newest:?}"
        );
        assert_eq!(tag_values(&commands), [count.to_string()]);
        assert_eq!(chart.chart.range, latest, "{count} rows: the range stays");
    }
}
