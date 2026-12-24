#![expect(
    clippy::float_cmp,
    reason = "the pixels compared are whole or halves, exact in f32"
)]

use super::*;
use crate::chart::crosshair_marks::overlap;

const MINUTE: i64 = 60_000_000_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// Texts 6 pixels a character, 9 above their baseline and 3 below it, so a value's tag is 16 tall
/// and a time's is 18.
const MEASURE: FixedMeasure = FixedMeasure {
    char_width: 6.0,
    ascent: 9.0,
    descent: 3.0,
};

/// A tag as drawn: its text, where that starts, and the rectangle its fill covers.
#[derive(Debug, PartialEq)]
struct Tag {
    text: String,
    origin: Point,
    rect: Rect,
}

/// The crosshair's tags in draw order, which are the last things under the legend.
fn tags(commands: &[Command]) -> Vec<Tag> {
    let mut tags = Vec::new();
    for pair in commands.windows(2) {
        let [
            Command::FillTriangles { color, triangles },
            Command::Text {
                content,
                origin,
                color: ink,
                ..
            },
        ] = pair
        else {
            continue;
        };
        if *color != ColorToken::Accent.into() {
            continue;
        }
        assert_eq!(*ink, ColorToken::OnAccent.into(), "{content}");
        let xs = || triangles.iter().flatten().map(|point| point.x);
        let ys = || triangles.iter().flatten().map(|point| point.y);
        let (x, y) = (
            xs().fold(f32::INFINITY, f32::min),
            ys().fold(f32::INFINITY, f32::min),
        );
        let rect = Rect {
            x,
            y,
            width: xs().fold(f32::NEG_INFINITY, f32::max) - x,
            height: ys().fold(f32::NEG_INFINITY, f32::max) - y,
        };
        let middle = Point::new(x + rect.width / 2.0, y + rect.height / 2.0);
        assert!(
            triangles.iter().all(|triangle| triangle[0] == middle),
            "a fan from its middle"
        );
        tags.push(Tag {
            text: content.clone(),
            origin: *origin,
            rect,
        });
    }
    tags
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// What `chart` draws measured with the pointer at `at`, or without it.
fn drawn(graph: &mut Graph, chart: &mut ShownChart, at: Option<(f32, f32)>) -> Vec<Command> {
    let theme = Theme::default();
    // The first draw sets the gutters the pointer is read with.
    chart.draw_measured(graph, SIZE, &theme, &MEASURE).unwrap();
    let event = match at {
        Some((x, y)) => pointer(PointerAction::Moved, x, y),
        None => pointer(PointerAction::Left, 0.0, 0.0),
    };
    chart.input(graph, &event, SIZE).unwrap();
    chart.draw_measured(graph, SIZE, &theme, &MEASURE).unwrap()
}

/// A chart of rows at `times`, whose close is 1, 2, 3, …, on an axis fixed from 0 to 100, which a
/// pixel is one of.
fn at_times(times: Vec<i64>) -> (Graph, ShownChart) {
    let mut graph = Graph::new();
    let source = rows(&mut graph, times).unwrap();
    graph.step(Timestamp(0)).unwrap();
    let (id, _) = chart(&mut graph, source, &["close"]).unwrap();
    let mut chart = ShownChart::new(id);
    fix_axis(&mut chart.chart, 0.0, 100.0);
    (graph, chart)
}

/// The texts of the tags with the pointer at the middle of the plot of rows at `times`.
fn texts_at(times: Vec<i64>, x: f32) -> Vec<String> {
    let (mut graph, mut chart) = at_times(times);
    let commands = drawn(&mut graph, &mut chart, Some((x, 74.0)));
    tags(&commands).into_iter().map(|tag| tag.text).collect()
}

#[test]
fn the_value_and_the_time_under_the_crosshair_have_tags_on_the_axes() {
    let (mut graph, mut chart) = at_times((0..11).map(|row| row * HOUR).collect());
    // The labels go up to "100", 18 wide, so the plot runs from 24 to 248 and the row at 5 hours
    // is in its middle, at 136.
    let commands = drawn(&mut graph, &mut chart, Some((130.0, 64.0)));
    assert_eq!(
        crosshair(&commands),
        Some(&vec![
            [Point::new(136.0, 24.0), Point::new(136.0, 124.0)],
            [Point::new(24.0, 64.0), Point::new(248.0, 64.0)],
        ])
    );
    let time = "1/1/1970 5:00 AM";
    assert_eq!(
        tags(&commands),
        [
            Tag {
                text: "60".into(),
                // Beside the plot as the axis labels are, with its middle on the line.
                origin: Point::new(254.0, 67.0),
                rect: rect(250.0, 56.0, 28.0, 16.0),
            },
            Tag {
                text: time.into(),
                // 16 characters of 6, and 8 on either side of them.
                origin: Point::new(88.0, 139.0),
                rect: rect(80.0, 127.0, 112.0, 18.0),
            },
        ]
    );
    let left = drawn(&mut graph, &mut chart, None);
    assert_eq!(tags(&left), [], "none without the pointer");
    let label = placed_labels(&left)
        .into_iter()
        .find(|(text, _)| text.contains("AM"));
    assert_eq!(
        label.expect("a time label").1.y,
        139.0,
        "the time is on the line of the labels"
    );
}

#[test]
fn an_axis_label_under_a_tag_isnt_drawn() {
    let (mut graph, mut chart) = at_times((0..11).map(|row| row * HOUR).collect());
    let labels = |graph: &mut Graph, chart: &mut ShownChart, at| -> Vec<String> {
        placed_labels(&drawn(graph, chart, at))
            .into_iter()
            .map(|(text, _)| String::from(text))
            .collect()
    };
    let every = labels(&mut graph, &mut chart, None);
    assert_eq!(every, ["0", "50", "100", "1970", "6:00 AM"]);
    // The time's tag lies over 6:00 AM. The value 50 is at pixel 74 with a label 12 tall, which the
    // value's tag, 16 tall, reaches from less than 14 pixels away.
    let far = ["0", "50", "100", "1970"];
    let near = ["0", "100", "1970"];
    for (y, expected) in [
        (74.0, &near[..]),
        (62.0, &near[..]),
        (86.0, &near[..]),
        (40.0, &far[..]),
    ] {
        let left = labels(&mut graph, &mut chart, Some((136.0, y)));
        assert_eq!(left, expected, "with the pointer at {y}");
    }
}

#[test]
fn boxes_overlap_when_they_share_any_area() {
    let tag = rect(10.0, 20.0, 30.0, 40.0);
    for (label, shared) in [
        (rect(15.0, 25.0, 5.0, 5.0), true),
        (rect(0.0, 0.0, 100.0, 100.0), true),
        (rect(39.0, 59.0, 5.0, 5.0), true),
        (rect(6.0, 16.0, 5.0, 5.0), true),
        // Beside each of its edges, where they only touch.
        (rect(40.0, 25.0, 5.0, 5.0), false),
        (rect(5.0, 25.0, 5.0, 5.0), false),
        (rect(15.0, 60.0, 5.0, 5.0), false),
        (rect(15.0, 15.0, 5.0, 5.0), false),
    ] {
        assert_eq!(overlap(tag, label), shared, "{label:?}");
        assert_eq!(overlap(label, tag), shared, "{label:?} the other way");
    }
}

#[test]
fn a_draw_that_measures_nothing_has_the_lines_alone() {
    let (mut graph, mut chart) = at_times(vec![0, HOUR]);
    chart
        .input(&graph, &pointer(PointerAction::Moved, 100.0, 60.0), SIZE)
        .unwrap();
    let commands = chart.draw(&mut graph, SIZE).unwrap();
    assert!(crosshair(&commands).is_some());
    assert_eq!(tags(&commands), []);
}

#[test]
fn a_tag_of_the_time_stays_inside_the_plots_width() {
    let (mut graph, mut chart) = at_times((0..11).map(|row| row * HOUR).collect());
    // "12:00 AM" is a character longer than "5:00 AM", and "10:00 AM" too.
    for (x, left) in [(24.0, 24.0), (248.0, 130.0)] {
        let commands = drawn(&mut graph, &mut chart, Some((x, 60.0)));
        let time = tags(&commands).pop().expect("the time");
        assert_eq!(time.rect, rect(left, 127.0, 118.0, 18.0), "at {x}");
        assert_eq!(time.origin.x, left + 8.0);
    }
}

#[test]
fn the_value_is_of_the_pane_under_the_pointer() {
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
    // The upper pane runs from 24 to 74 with 1 to 10, the lower from 74 to 124 with 0.5 to 5.
    for (y, value) in [(24.0, "10"), (49.0, "6"), (99.0, "3"), (124.0, "1")] {
        let commands = drawn(&mut graph, &mut chart, Some((100.0, y)));
        let tags = tags(&commands);
        assert_eq!(tags.len(), 2, "one value and the time");
        assert_eq!(tags[0].text, value, "at {y}");
        let lines = crosshair(&commands).expect("lines");
        assert_eq!((lines[0][0].y, lines[0][1].y), (24.0, 124.0));
    }
}

#[test]
fn a_value_has_one_decimal_more_than_the_labels_where_the_column_has_room() {
    let (mut graph, mut chart) = at_times(vec![0, HOUR]);
    // The value at the pointer, 40 % up the axis, and the width of the widest label.
    for (high, value) in [
        // "100" is 18 wide, which takes one of 32, and "40.0" needs 34.
        (100.0, "40"),
        // "1.0" is 18 wide too, and "0.40" needs 34.
        (1.0, "0.4"),
        // The labels are like `1e-9`, and the value has too many digits for the column, so the time
        // has the only tag.
        (1e-9, "1/1/1970 12:00 AM"),
        // "1,000" is 30 wide, which takes a column of 48. It comes last, since a column gets
        // narrower only after a while.
        (1000.0, "400.0"),
    ] {
        fix_axis(&mut chart.chart, 0.0, high);
        let commands = drawn(&mut graph, &mut chart, Some((100.0, 84.0)));
        assert_eq!(tags(&commands)[0].text, value, "up to {high}");
    }
}

#[test]
fn a_log_axis_gives_the_value_at_the_pointer() {
    let (mut graph, rows) = graph(10, true).unwrap();
    let (chart_id, _) = chart(&mut graph, rows, &["close"]).unwrap();
    let mut chart = ShownChart::with_panes(chart_id, log_panes());
    // Halfway between 1 and 10 by ratio.
    let commands = drawn(&mut graph, &mut chart, Some((100.0, 74.0)));
    let value = &tags(&commands)[0].text;
    assert_eq!(value, "3");
}

#[test]
fn a_tag_is_on_each_side_with_an_axis_and_a_hidden_axis_has_none() {
    let (mut graph, rows) = graph(10, true).unwrap();
    let mut panes = PaneLayout::default();
    let left = panes.add_axis(PANE, AxisSide::Left).unwrap();
    let (chart_id, _) = chart(&mut graph, rows, &["close"]).unwrap();
    let mut half = line(rows, "half", chart_id);
    half.placements[0].axis = left;
    graph.add_series(half).unwrap();
    let mut chart = ShownChart::with_panes(chart_id, panes);
    let commands = drawn(&mut graph, &mut chart, Some((100.0, 74.0)));
    let both = tags(&commands);
    assert_eq!(both.len(), 3);
    assert_eq!((&*both[0].text, &*both[1].text), ("3", "6"));
    // The left column is 24 wide, and its text ends 6 before the plot.
    assert_eq!(both[0].rect, rect(2.0, 66.0, 20.0, 16.0));
    assert_eq!(both[0].origin, Point::new(12.0, 77.0));

    for axis in [left, AXIS] {
        let hidden = YAxis {
            side: AxisSide::Hidden,
            ..*chart.chart.panes.axis(axis).unwrap()
        };
        chart.chart.panes.set_axis(hidden).unwrap();
    }
    let commands = drawn(&mut graph, &mut chart, Some((100.0, 74.0)));
    let time_alone = tags(&commands);
    assert_eq!(time_alone.len(), 1, "{time_alone:?}");
}

#[test]
fn a_chart_that_follows_another_shows_the_time_alone() {
    let (mut graph, mut chart) = at_times((0..11).map(|row| row * HOUR).collect());
    drawn(&mut graph, &mut chart, None);
    chart.view.follow(Some(Timestamp(5 * HOUR)));
    let commands = drawn(&mut graph, &mut chart, None);
    let texts: Vec<_> = tags(&commands).into_iter().map(|tag| tag.text).collect();
    assert_eq!(texts, ["1/1/1970 5:00 AM"]);
}

#[test]
fn a_finger_shows_no_tags() {
    let (mut graph, mut chart) = at_times((0..11).map(|row| row * HOUR).collect());
    drawn(&mut graph, &mut chart, None);
    let finger = touch(TouchPhase::Started, 1, 130.0);
    chart.input(&graph, &finger, SIZE).unwrap();
    let theme = Theme::default();
    let commands = chart
        .draw_measured(&mut graph, SIZE, &theme, &MEASURE)
        .unwrap();
    assert_eq!(tags(&commands), []);
}

#[test]
fn the_tag_lies_over_the_last_values_tag() {
    let (mut graph, mut chart) = at_times((0..11).map(|row| row * HOUR).collect());
    chart.view.set_last_values(LastValues::default());
    // The last close is 11, at pixel 113.
    let commands = drawn(&mut graph, &mut chart, Some((130.0, 113.0)));
    let last = commands.iter().position(
        |command| matches!(command, Command::FillRects { rects, .. } if rects[0].x == 248.0),
    );
    let crosshair = commands.iter().position(|command| {
        matches!(command, Command::FillTriangles { color, .. } if *color == ColorToken::Accent.into())
    });
    assert!(last.expect("a last value") < crosshair.expect("a tag"));
}

#[test]
fn the_time_shows_what_the_bars_need() {
    let every = |step: i64| (0..11).map(|row| row * step).collect::<Vec<_>>();
    for (step, time) in [
        (DAY, "1/6/1970"),
        (7 * DAY, "2/5/1970"),
        // A day an hour short, as when clocks go forward.
        (23 * HOUR, "1/5/1970"),
        (23 * HOUR - 1, "1/5/1970 6:59 PM"),
        (MINUTE, "1/1/1970 12:05 AM"),
        (MINUTE - 1, "1/1/1970 12:04:59 AM"),
        (1_000_000_000, "1/1/1970 12:00:05 AM"),
        (250_000_000, "1/1/1970 12:00:01.250 AM"),
    ] {
        let texts = texts_at(every(step), 136.0);
        assert_eq!(texts.last().map(String::as_str), Some(time), "{step}");
    }
}

#[test]
fn bars_beside_a_weekend_still_show_their_time_of_day() {
    // Hours before and after two days without bars.
    let times = vec![0, HOUR, 2 * HOUR, 50 * HOUR, 51 * HOUR, 52 * HOUR];
    let (mut graph, mut chart) = at_times(times);
    for x in [24.0, 32.0, 248.0] {
        let commands = drawn(&mut graph, &mut chart, Some((x, 60.0)));
        let time = tags(&commands).pop().expect("the time").text;
        assert!(time.contains(":00 "), "{time} at {x}");
    }
    let only = texts_at(vec![0], 100.0);
    assert!(
        only.last().is_some_and(|time| time.contains(":00 ")),
        "{only:?}"
    );
}
