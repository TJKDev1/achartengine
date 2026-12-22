use achart_draw::Command;
use achart_draw::theme::{ColorToken, MotionToken};
use achart_frontend_canvas::{Call, Recorder, TextSize};
use achart_web::input::Modifiers;
use achart_web::{Mode, Point};

use super::{Chart, FeedEdit, Packed, split};
use crate::value::Value;

/// A minute, in milliseconds.
const MINUTE: f64 = 60_000.0;

/// A chart of 400 by 300 pixels, whose plot runs from 24 to 344 across and 24 to 276 down.
fn chart() -> Chart {
    let mut chart = Chart::new().unwrap();
    chart.set_size(400.0, 300.0).unwrap();
    chart
}

/// `count` bars a minute apart from minute `first`, packed: the times, then the opens, highs,
/// lows, closes and volumes. Bar `i` opens at `10 + i` and closes half a point up.
fn bars(first: i32, count: i32) -> (Vec<f64>, Vec<f64>) {
    let minutes = first..first + count;
    let time = minutes.clone().map(|i| f64::from(i) * MINUTE).collect();
    let open = |i: i32| 10.0 + f64::from(i);
    let columns: [&dyn Fn(i32) -> f64; 5] = [
        &open,
        &|i| open(i) + 1.5,
        &|i| open(i) - 1.0,
        &|i| open(i) + 0.5,
        &|_| 100.0,
    ];
    let values = columns
        .iter()
        .flat_map(|column| minutes.clone().map(column))
        .collect();
    (time, values)
}

/// `value`'s items, for a value that is a list.
fn items(value: Value) -> Vec<Value> {
    match value {
        Value::List(items) => items,
        other @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::Text(_)) => {
            panic!("{other:?} isn't a list")
        }
    }
}

/// The kind of each event in `events`, the first item of each.
fn kinds(events: Value) -> Vec<String> {
    items(events)
        .into_iter()
        .map(|event| items(event).swap_remove(0).into_text().unwrap())
        .collect()
}

/// Adds a feed of `count` bars from minute `first` and returns its id.
fn add_bars(chart: &mut Chart, first: i32, count: i32) -> f64 {
    let (time, values) = bars(first, count);
    let added = chart
        .add_feed(
            "bars",
            Packed {
                time: &time,
                values: &values,
            },
            1.0,
        )
        .unwrap();
    items(added).first().and_then(Value::as_number).unwrap()
}

/// Does `edit` to `feed` with `count` bars from minute `first`.
fn edit(
    chart: &mut Chart,
    edit: FeedEdit,
    feed: f64,
    (first, count): (i32, i32),
) -> Result<Value, String> {
    let (time, values) = bars(first, count);
    chart.edit_feed(
        edit,
        feed,
        Packed {
            time: &time,
            values: &values,
        },
        2.0,
    )
}

/// A chart of 30 bars with candles, and an SMA of 5 of their closes drawn as a line.
fn candles_and_sma() -> Chart {
    let mut chart = chart();
    let feed = add_bars(&mut chart, 0, 30);
    let period = vec!["period".into(), Value::Number(5.0)];
    let added = chart
        .add_indicator("achart.sma", feed, period, 2.0)
        .unwrap();
    assert_eq!(
        added,
        Value::List(vec![1.0.into(), Value::List(Vec::new())]),
        "the SMA"
    );
    let candles = chart.add_series("chart.candles", feed, 0.0, Vec::new());
    assert_eq!(candles, Ok(0.0), "the candles");
    let column = vec!["column".into(), "sma".into()];
    assert_eq!(
        chart.add_series("chart.line", 1.0, 0.0, column),
        Ok(1.0),
        "the line"
    );
    chart
}

/// The commands of the chart's frame, with the commands inside each clip in place of the clip.
fn frame(chart: &mut Chart) -> Vec<Command> {
    fn leaves(commands: Vec<Command>) -> Vec<Command> {
        commands
            .into_iter()
            .flat_map(|command| match command {
                Command::Clip { commands, .. } => leaves(commands),
                Command::FillRects { .. }
                | Command::FillTriangles { .. }
                | Command::Segments { .. }
                | Command::Polyline { .. }
                | Command::StrokeRects { .. }
                | Command::Shadow { .. }
                | Command::Text { .. } => vec![command],
            })
            .collect()
    }
    let redraw = chart.session.draw();
    assert_eq!(redraw.events, [], "nothing went wrong");
    leaves(redraw.commands)
}

/// How many candle bodies the chart draws.
fn bodies(chart: &mut Chart) -> usize {
    let body = [
        ColorToken::CandleUpBody.into(),
        ColorToken::CandleDownBody.into(),
    ];
    frame(chart)
        .iter()
        .filter_map(|command| {
            let Command::FillRects { color, rects } = command else {
                return None;
            };
            body.contains(color).then_some(rects.len())
        })
        .sum()
}

/// How many points each line the chart draws has.
fn lines(chart: &mut Chart) -> Vec<usize> {
    frame(chart)
        .iter()
        .filter_map(|command| {
            let Command::Polyline { points, .. } = command else {
                return None;
            };
            Some(points.len())
        })
        .collect()
}

#[test]
fn bars_reach_candles_and_an_sma_of_the_period_given() {
    let mut chart = candles_and_sma();
    assert_eq!(bodies(&mut chart), 30, "a body for each bar");
    assert_eq!(lines(&mut chart), [26], "an average from the fifth bar on");
}

#[test]
fn points_feed_a_line() {
    let mut chart = chart();
    let time = [0.0, MINUTE, 2.0 * MINUTE];
    let values = [1.0, 2.0, f64::NAN];
    let added = chart
        .add_feed(
            "points",
            Packed {
                time: &time,
                values: &values,
            },
            1.0,
        )
        .unwrap();
    assert_eq!(
        added,
        Value::List(vec![0.0.into(), Value::List(Vec::new())]),
        "feed 0"
    );
    let column = vec!["column".into(), "value".into()];
    chart.add_series("chart.line", 0.0, 0.0, column).unwrap();
    assert_eq!(
        lines(&mut chart),
        [2],
        "the two values, without the missing one"
    );
}

#[test]
fn each_feed_edit_changes_the_rows() {
    let mut chart = chart();
    let feed = add_bars(&mut chart, 0, 3);
    chart
        .add_series("chart.candles", feed, 0.0, Vec::new())
        .unwrap();
    let steps = [
        ("setData", FeedEdit::SetData, (0, 2), 2),
        ("append", FeedEdit::Append, (2, 1), 3),
        (
            "updateLast, from minute 2 to 3",
            FeedEdit::UpdateLast,
            (3, 1),
            3,
        ),
        ("prepend", FeedEdit::Prepend, (-1, 1), 4),
    ];
    for (case, how, rows, expected) in steps {
        let events = edit(&mut chart, how, feed, rows).unwrap();
        assert_eq!(events, Value::List(Vec::new()), "{case}: no events");
        assert_eq!(bodies(&mut chart), expected, "{case}");
    }
}

#[test]
fn feed_calls_that_dont_fit_are_refused() {
    let mut chart = chart();
    let feed = add_bars(&mut chart, 0, 3);
    let period = vec!["period".into(), Value::Number(2.0)];
    chart
        .add_indicator("achart.ema", feed, period, 2.0)
        .unwrap();
    let packed = |time: &'static [f64], values: &'static [f64]| Packed { time, values };
    let schema = chart.add_feed("ticks", packed(&[], &[]), 3.0);
    assert_eq!(
        schema,
        Err("a feed takes `bars` or `points`, not `ticks`".to_owned()),
        "a schema the engine lacks"
    );
    let short = chart.add_feed("points", packed(&[0.0, 1.0], &[1.0]), 3.0);
    assert_eq!(
        short,
        Err("2 rows of 1 column need 2 values, not 1".to_owned()),
        "too few values"
    );
    let cases = [
        (
            "a feed the chart lacks",
            5.0,
            (3, 1),
            "node 5 isn't a feed of this chart",
        ),
        (
            "an indicator",
            1.0,
            (3, 1),
            "node 1 isn't a feed of this chart",
        ),
        (
            "an id that isn't one",
            1.5,
            (3, 1),
            "`1.5` isn't the id of a node",
        ),
        ("an id below 0", -1.0, (3, 1), "`-1` isn't the id of a node"),
        (
            "rows before the feed's last",
            feed,
            (0, 1),
            "row 0 is dated before the rows the feed has",
        ),
    ];
    for (case, feed, rows, expected) in cases {
        let refused = edit(&mut chart, FeedEdit::Append, feed, rows);
        assert_eq!(refused, Err(expected.to_owned()), "{case}");
    }
}

#[test]
fn packed_rows_split_into_columns() {
    let none: [&[f64]; 3] = [&[], &[], &[]];
    assert_eq!(
        split(
            Packed {
                time: &[],
                values: &[]
            },
            3
        ),
        Ok(none.to_vec()),
        "no rows"
    );
    let two: [&[f64]; 2] = [&[1.0, 2.0], &[3.0, 4.0]];
    let packed = Packed {
        time: &[0.0, 1.0],
        values: &[1.0, 2.0, 3.0, 4.0],
    };
    assert_eq!(
        split(packed, 2),
        Ok(two.to_vec()),
        "two rows of two columns"
    );
    assert_eq!(
        split(
            Packed {
                time: &[],
                values: &[1.0]
            },
            1
        ),
        Err("0 rows of 1 column need 0 values, not 1".to_owned()),
        "values for no rows"
    );
}

#[test]
fn indicators_and_series_that_dont_fit_are_refused() {
    let mut chart = chart();
    let feed = add_bars(&mut chart, 0, 3);
    let rsi = chart.add_indicator("achart.rsi", feed, Vec::new(), 2.0);
    assert_eq!(
        rsi,
        Err(
            "the chart has no kind `achart.rsi` built in; a plugin's kind needs the full engine"
                .to_owned()
        ),
        "a plugin's kind"
    );
    let settings = vec!["period".into(), Value::Number(0.5)];
    let fraction = chart.add_indicator("achart.sma", feed, settings, 2.0);
    assert_eq!(
        fraction,
        Err("the setting `period` of `achart.sma` takes a whole number".to_owned()),
        "a period that isn't whole"
    );
    let gone = chart.add_indicator("achart.sma", 9.0, Vec::new(), 2.0);
    assert_eq!(
        gone,
        Err("the chart has no node 9".to_owned()),
        "an input the chart lacks"
    );
    let cases = [
        (
            "a pane that isn't one",
            "chart.candles",
            (feed, -1.0),
            "`-1` isn't the id of a pane",
        ),
        (
            "a pane the chart lacks",
            "chart.candles",
            (feed, 3.0),
            "the chart has no pane 3",
        ),
        (
            "an input that isn't one",
            "chart.candles",
            (0.5, 0.0),
            "`0.5` isn't the id of a node",
        ),
        (
            "a series the package lacks",
            "chart.ohlc",
            (feed, 0.0),
            "the chart has no kind `chart.ohlc` built in; a plugin's kind needs the full engine",
        ),
    ];
    for (case, kind, (input, pane), expected) in cases {
        let refused = chart.add_series(kind, input, pane, Vec::new());
        assert_eq!(refused, Err(expected.to_owned()), "{case}");
    }
}

#[test]
fn nodes_series_and_panes_come_and_go() {
    let mut chart = candles_and_sma();
    assert_eq!(
        chart.add_pane(0.5),
        Ok(2.0),
        "the second pane, after the first and its axis"
    );
    assert_eq!(
        chart.add_pane(0.0),
        Err("a height must be a finite number above zero".to_owned()),
        "a pane of no height"
    );
    let column = vec!["column".into(), "sma".into()];
    assert_eq!(
        chart.add_series("chart.line", 1.0, 2.0, column),
        Ok(2.0),
        "in the new pane"
    );
    assert_eq!(chart.remove_series(2.0), Ok(()), "the new line");
    assert_eq!(
        chart.remove_series(2.0),
        Err("the chart has no series 2".to_owned()),
        "again"
    );
    assert_eq!(
        chart.remove_series(-1.0),
        Err("`-1` isn't the id of a series".to_owned()),
        "an id that isn't one"
    );
    assert_eq!(chart.remove_series(1.0), Ok(()), "the SMA's line");
    assert_eq!(
        chart.remove_node(1.0, 3.0),
        Ok(Value::List(Vec::new())),
        "the SMA"
    );
    assert_eq!(
        chart.remove_node(1.0, 4.0),
        Err("the chart has no node 1".to_owned()),
        "again"
    );
    assert_eq!(lines(&mut chart), Vec::<usize>::new(), "no line left");
    assert_eq!(bodies(&mut chart), 30, "the candles stay");
}

#[test]
fn a_range_returns_its_events() {
    let mut chart = candles_and_sma();
    let shown = chart
        .set_range(Some((-5.0 * MINUTE, 10.0 * MINUTE)))
        .unwrap();
    let expected = Value::List(vec![
        Value::List(vec![
            "range".into(),
            (-5.0 * MINUTE).into(),
            (10.0 * MINUTE).into(),
        ]),
        Value::List(vec!["older".into(), 0.0.into(), 0.0.into()]),
    ]);
    assert_eq!(
        shown, expected,
        "the range, which reaches before the feed's first row"
    );
    let all = chart.set_range(None).unwrap();
    assert_eq!(kinds(all.clone()), ["range"], "every row again");
    assert_eq!(
        items(items(all).swap_remove(0)).get(1),
        Some(&Value::Null),
        "no range"
    );
    let backwards = chart.set_range(Some((MINUTE, 0.0)));
    assert!(
        backwards
            .unwrap_err()
            .starts_with("a chart can't show 60000 to 0"),
        "backwards"
    );
}

#[test]
fn the_locale_and_zone_change_once() {
    let mut chart = chart();
    let mut fields: Vec<String> = [
        ",",
        ".",
        "thousands",
        "-",
        "%",
        "k",
        "M",
        "B",
        "T",
        "–",
        "dmy",
        ".",
        ":",
        "",
        "",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    fields.extend((1..=12).map(|month| format!("m{month}")));
    assert_eq!(
        chart.set_locale(fields.clone(), true),
        Ok(true),
        "a new locale"
    );
    assert_eq!(chart.set_locale(fields, true), Ok(false), "the same again");
    assert_eq!(
        chart.set_locale(Vec::new(), true),
        Err("a locale has 27 fields, not 0".to_owned()),
        "no fields"
    );
    assert_eq!(chart.set_zone(3600.0, &[], &[]), Ok(true), "a new zone");
    assert_eq!(
        chart.set_zone(3600.0, &[], &[]),
        Ok(false),
        "the same again"
    );
    assert_eq!(
        chart.set_zone(0.5, &[], &[]),
        Err("a UTC offset is a whole number of seconds, not 0.5".to_owned()),
        "half a second"
    );
}

#[test]
fn themes_modes_and_motion_return_warnings() {
    let mut chart = chart();
    let names = ["achart".to_owned(), "page".to_owned()];
    let texts = [
        "color.up = \"#00ff00\"\ncolour.down = \"#ff0000\"".to_owned(),
        "base = \"achart\"\n[light]\ncolor.background = \"#ffffff\"".to_owned(),
    ];
    let unknown = Value::List(vec![
        0.0.into(),
        Value::Null,
        "`colour.down` isn't a token, so it is skipped".into(),
    ]);
    assert_eq!(
        chart.set_theme(&names, &texts),
        Ok(Value::List(vec![unknown.clone()])),
        "the unknown name in the bottom layer"
    );
    assert_eq!(
        chart.set_theme(&names, &texts[..1]),
        Err("a theme stack has a name for each layer, not 2 names for 1 layer".to_owned()),
        "a name too many"
    );
    let light = items(chart.set_mode("light").unwrap());
    assert_eq!(light.first(), Some(&unknown), "the light mode's warnings");
    assert_eq!(chart.session.theme().mode(), Mode::Light, "light");
    chart.set_mode("dark").unwrap();
    assert_eq!(chart.session.theme().mode(), Mode::Dark, "dark");
    assert_eq!(
        chart.set_mode("system"),
        Err("a mode is `light` or `dark`, not `system`".to_owned()),
        "the wrapper follows the system's mode itself"
    );
    assert_eq!(
        chart.set_reduced_motion(true),
        Value::List(vec![unknown]),
        "the same warnings"
    );
    assert_eq!(
        chart.session.theme().motion(MotionToken::Normal),
        0,
        "no motion"
    );
}

/// Halfway down the plot, at bar `i` of 30 bars across it.
fn at_bar(i: f32) -> Point {
    Point {
        x: 24.0 + 320.0 * i / 29.0,
        y: 150.0,
    }
}

/// The reaction's redraw and the kind of each of its events.
fn reaction(value: Result<Value, String>) -> (Value, Vec<String>) {
    let mut fields = items(value.unwrap()).into_iter();
    let redraw = fields.next().unwrap();
    (redraw, kinds(fields.next().unwrap()))
}

#[test]
fn pointer_input_returns_whether_to_redraw_and_its_events() {
    let mut chart = candles_and_sma();
    chart.session.draw();
    let none = Modifiers::NONE;
    let (redraw, moved) = reaction(chart.pointer("move", 0, at_bar(10.0), none));
    assert_eq!(redraw, Value::Bool(true), "the crosshair moved");
    assert_eq!(moved, ["crosshair"], "to bar 10");
    let (_, pressed) = reaction(chart.pointer("down", 0, at_bar(10.0), none));
    assert_eq!(pressed, Vec::<String>::new(), "a press");
    let (_, released) = reaction(chart.pointer("up", 0, at_bar(10.0), none));
    assert_eq!(released, ["click"], "a click on bar 10");
    let (redraw, zoomed) = reaction(chart.wheel(1, (0.0, -1.0), at_bar(14.5), none));
    assert_eq!(redraw, Value::Bool(true), "zoomed in");
    assert_eq!(
        zoomed.first().map(String::as_str),
        Some("range"),
        "a notch: {zoomed:?}"
    );
    let (_, home) = reaction(chart.key("down", "Home", "Home", none));
    assert_eq!(
        home.first().map(String::as_str),
        Some("range"),
        "every row again: {home:?}"
    );
    let (redraw, panned) = reaction(chart.key("down", "ArrowLeft", "ArrowLeft", none));
    assert_eq!(redraw, Value::Bool(true), "Left pans earlier");
    assert_eq!(
        panned.first().map(String::as_str),
        Some("range"),
        "Left range: {panned:?}"
    );
    let (redraw, zoomed) = reaction(chart.key("down", "+", "=", Modifiers::SHIFT));
    assert_eq!(redraw, Value::Bool(true), "Shift++ zooms in");
    assert_eq!(
        zoomed.first().map(String::as_str),
        Some("range"),
        "+ range: {zoomed:?}"
    );
    let (redraw, out) = reaction(chart.key("down", "-", "-", none));
    assert_eq!(redraw, Value::Bool(true), "- zooms out");
    assert_eq!(
        out.first().map(String::as_str),
        Some("range"),
        "- range: {out:?}"
    );
    let (redraw, ignored) = reaction(chart.key("down", "-", "-", Modifiers::CONTROL));
    assert_eq!(redraw, Value::Bool(false), "Ctrl+- is ignored");
    assert_eq!(ignored, Vec::<String>::new(), "no events for Ctrl+-");
}

#[test]
fn a_tap_is_a_click_and_unknown_input_is_refused() {
    let mut chart = candles_and_sma();
    chart.session.draw();
    let (_, started) = reaction(chart.touch("start", 3, at_bar(5.0)));
    assert_eq!(started, Vec::<String>::new(), "a finger down");
    let (_, ended) = reaction(chart.touch("end", 3, at_bar(5.0)));
    assert!(ended.contains(&"click".to_owned()), "a tap: {ended:?}");
    let none = Modifiers::NONE;
    let refused = [
        (
            "a pointer action",
            chart.pointer("click", 0, at_bar(0.0), none),
        ),
        ("a touch phase", chart.touch("hold", 3, at_bar(0.0))),
        (
            "a wheel mode",
            chart.wheel(5, (0.0, 1.0), at_bar(0.0), none),
        ),
        ("a key state", chart.key("press", "a", "a", none)),
    ];
    for (case, refusal) in refused {
        assert!(refusal.is_err(), "{case}: {refusal:?}");
    }
}

#[test]
fn draw_paints_the_canvas_at_its_ratio() {
    let mut chart = candles_and_sma();
    let mut canvas = Recorder::default();
    assert_eq!(
        chart.draw(&mut canvas, 2.0),
        Value::List(Vec::new()),
        "no events"
    );
    let transform_at = canvas
        .calls
        .iter()
        .position(|call| {
            *call
                == Call::SetTransform {
                    scale: 2.0,
                    x: 0.0,
                    y: 0.0,
                }
        })
        .expect("sets the transform at ratio 2");
    assert!(
        canvas.calls[..transform_at]
            .iter()
            .any(|call| matches!(call, Call::MeasureText(_))),
        "first draw measures labels before painting"
    );
    assert!(
        canvas.calls.len() > 30,
        "the candles and the line: {}",
        canvas.calls.len()
    );

    let mut cached = Recorder::default();
    assert_eq!(
        chart.draw(&mut cached, 2.0),
        Value::List(Vec::new()),
        "no events on second draw"
    );
    assert_eq!(
        cached.calls.first(),
        Some(&Call::SetTransform {
            scale: 2.0,
            x: 0.0,
            y: 0.0,
        }),
        "cached second draw skips measuring and starts with SetTransform"
    );
}

/// A recorder with characters of `width` pixels, `ascent` above and `descent` below the baseline.
fn recorder_of(width: f64, ascent: f64, descent: f64) -> Recorder {
    Recorder {
        char_size: TextSize {
            width,
            ascent,
            descent,
        },
        ..Recorder::default()
    }
}

/// The `x` of the first `FillText` call for `label` in `recorder`.
fn fill_text_x(recorder: &Recorder, label: &str) -> f64 {
    recorder
        .calls
        .iter()
        .find_map(|call| {
            if let Call::FillText(text, x, _) = call
                && text == label
            {
                Some(*x)
            } else {
                None
            }
        })
        .unwrap_or_else(|| panic!("expected FillText({label:?})"))
}

/// How many `MeasureText` calls `recorder` recorded.
fn measure_calls(recorder: &Recorder) -> usize {
    recorder
        .calls
        .iter()
        .filter(|call| matches!(call, Call::MeasureText(_)))
        .count()
}

#[test]
fn clear_measure_cache_triggers_fresh_measurement_and_updates_label_layout() {
    let mut chart = candles_and_sma();

    let mut narrow = recorder_of(8.0, 9.0, 3.0);
    chart.draw(&mut narrow, 1.0);
    assert!(measure_calls(&narrow) > 0, "first draw measures labels");
    // The candles' tag "38.5" is the widest: 32px at 8px/char -> 44 -> stepped 48 ->
    // plot.x.max = 352 -> x = 358.
    let narrow_x = fill_text_x(&narrow, "30");
    assert!(
        (narrow_x - 358.0).abs() < 1e-3,
        "label x reflects narrow canvas font: {narrow_x}"
    );

    let mut cached_wide = recorder_of(25.0, 14.0, 4.0);
    chart.draw(&mut cached_wide, 1.0);
    assert_eq!(measure_calls(&cached_wide), 0, "cache avoids repeat calls");
    assert!(
        (fill_text_x(&cached_wide, "30") - narrow_x).abs() < 1e-3,
        "layout stays cached until cleared"
    );

    chart.clear_measure_cache();
    let mut wide = recorder_of(25.0, 14.0, 4.0);
    chart.draw(&mut wide, 1.0);
    assert!(
        measure_calls(&wide) > 0,
        "clearing cache forces fresh measurement"
    );
    // "38.5" at 25px/char = 100px -> 112 -> plot.x.max = 288 -> x = 294.
    let wide_x = fill_text_x(&wide, "30");
    assert!(
        (wide_x - 294.0).abs() < 1e-3,
        "label shifts left for wider loaded font: {wide_x}"
    );
}

#[test]
fn a_size_must_be_finite() {
    let mut chart = chart();
    assert_eq!(
        chart.set_size(f64::NAN, 1.0),
        Err("a chart can't be NaN by 1 pixels: a size is a finite number, at least 0".to_owned()),
        "NaN"
    );
}

#[test]
fn settings_that_dont_fit_a_kinds_schema_are_refused() {
    let mut chart = chart();
    let feed = add_bars(&mut chart, 0, 3);
    let series = |name: &str, value: Value| vec![name.into(), value];
    let cases = [
        (
            "a histogram colouring it lacks",
            "chart.histogram",
            series("colors", "bogus".into()),
            "the settings don't fit `chart.histogram`: the setting `colors` must be one of its \
             options",
        ),
        (
            "bars wider than their room",
            "chart.histogram",
            series("bar_fraction", Value::Number(5.0)),
            "the settings don't fit `chart.histogram`: the setting `bar_fraction` must be from 0 \
             to 1",
        ),
        (
            "bars of NaN",
            "chart.histogram",
            series("bar_fraction", Value::Number(f64::NAN)),
            "the settings don't fit `chart.histogram`: the setting `bar_fraction` must be from 0 \
             to 1",
        ),
        (
            "an area down to infinity",
            "chart.area",
            series("base", Value::Number(f64::INFINITY)),
            "the settings don't fit `chart.area`: the setting `base` must be from",
        ),
        (
            "a baseline at minus infinity",
            "chart.baseline",
            series("base", Value::Number(f64::NEG_INFINITY)),
            "the settings don't fit `chart.baseline`: the setting `base` must be from",
        ),
        (
            "a setting the kind lacks",
            "chart.candles",
            series("wick", Value::Number(1.0)),
            "the settings don't fit `chart.candles`: the setting `wick` isn't in the schema",
        ),
    ];
    for (case, kind, settings, expected) in cases {
        let refused = chart.add_series(kind, feed, 0.0, settings).unwrap_err();
        // An f64 range's ends print in full, so the message is checked up to them.
        assert!(refused.starts_with(expected), "{case}: {refused}");
    }
}

#[test]
fn an_indicator_period_its_schema_refuses_is_refused() {
    let mut chart = chart();
    let feed = add_bars(&mut chart, 0, 3);
    let period = vec!["period".into(), Value::Number(0.0)];
    let zero = chart.add_indicator("achart.sma", feed, period, 2.0);
    assert_eq!(
        zero,
        Err(
            "the settings don't fit `achart.sma`: the setting `period` must be from 1 to \
             4294967295"
                .to_owned()
        ),
        "a period of 0"
    );
}

#[test]
fn a_series_of_a_column_its_input_lacks_is_refused() {
    let mut chart = chart();
    let time = [0.0];
    let points = chart
        .add_feed(
            "points",
            Packed {
                time: &time,
                values: &[1.0],
            },
            1.0,
        )
        .unwrap();
    let points = items(points).first().and_then(Value::as_number).unwrap();
    let refused = chart.add_series("chart.line", points, 0.0, Vec::new());
    assert_eq!(
        refused,
        Err(
            "a `chart.line` series can't read its input: the output bound to input 0 has no \
             column named `close`"
                .to_owned()
        ),
        "a line of close on points"
    );
    assert_eq!(
        chart.output_columns(points),
        Ok(vec!["time".to_owned(), "value".to_owned()]),
        "the column to pick instead"
    );
    assert_eq!(
        chart.output_columns(4.0),
        Err("the chart has no node 4".to_owned()),
        "a node the chart lacks"
    );
}

#[test]
fn set_legend_hides_and_restores_pane_legends() {
    let mut chart = candles_and_sma();
    let legend_count = |chart: &mut Chart| {
        frame(chart)
            .into_iter()
            .filter(|command| {
                matches!(
                    command,
                    Command::Text { color, .. }
                        if *color == ColorToken::Neutral.into() || *color == ColorToken::Line.into()
                )
            })
            .count()
    };
    assert!(legend_count(&mut chart) > 0, "default chart draws legends");

    chart.set_legend(false);
    assert_eq!(legend_count(&mut chart), 0, "hidden legend emits no text");
    assert_eq!(bodies(&mut chart), 30, "candles still draw");
    assert_eq!(lines(&mut chart), [26], "SMA line still draws");

    chart.set_legend(true);
    assert!(
        legend_count(&mut chart) > 0,
        "re-enabling legend draws it again"
    );
}
