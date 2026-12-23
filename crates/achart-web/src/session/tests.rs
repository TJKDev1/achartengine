use achart_chart::{LastValues, NativeSeries, SeriesInstance, SeriesKinds};
use achart_core::{
    Change, Context, Input as NodeInput, Node, NodeDescription, NodeError, NodeFactory, NodeId,
    PaneId, Schema, Settings, Timestamp,
};
use achart_draw::input::{Input, Modifiers, PointerAction, PointerEvent};
use achart_draw::text::{Measure, Metrics, Run};
use achart_draw::theme::{ColorToken, Mode, MotionToken};
use achart_draw::{Color, Command, Paint, Point};
use achart_frontend_canvas::{Call, Recorder, Surface, TextSize};
use achart_indicators::Sma;
use achart_market_series::Candles;
use achart_series::{Line, Series};
use achart_view::{LayoutError, Locale, ZoneOffsets};

use super::Session;
use crate::{
    CrosshairAt, Event, FeedError, FeedSchema, Rows, SettingsSchema, SettingsSchemas, ThemeError,
    ThemeText, ToSchema as _, WebError, decode_settings,
};

mod input;

const SMA: &str = "achart.sma";
const FAILS: &str = "test.fails";
const CANDLES: &str = "chart.candles";
const LINE: &str = "chart.line";
const BROKEN: &str = "test.broken";

/// A minute, in milliseconds.
const MINUTE: f64 = 60_000.0;

/// The kinds a package compiles in for the tests: an SMA and a node that always fails, and
/// candles, a line and a series that never starts.
struct Kinds;

impl NodeFactory for Kinds {
    fn build(
        &mut self,
        _node: NodeId,
        description: &NodeDescription,
    ) -> Result<Box<dyn Node>, NodeError> {
        let settings =
            decode_settings(&description.settings).map_err(|message| NodeError { message })?;
        let refused = |message: String| NodeError { message };
        match description.kind.as_str() {
            SMA => {
                let column = settings.str("column").map_err(|e| refused(e.to_string()))?;
                let period = settings.int("period").map_err(|e| refused(e.to_string()))?;
                let period = u32::try_from(period).map_err(|e| refused(e.to_string()))?;
                let sma =
                    Sma::new(column, period).ok_or_else(|| refused("a period of 0".into()))?;
                Ok(Box::new(sma))
            }
            FAILS => Ok(Box::new(Fails)),
            other => Err(refused(format!("no kind `{other}`"))),
        }
    }

    fn settings_version(&self, kind: &str) -> Option<u32> {
        [SMA, FAILS].contains(&kind).then_some(1)
    }
}

impl SeriesKinds for Kinds {
    fn start(&mut self, kind: &str) -> Option<Result<Box<dyn SeriesInstance>, String>> {
        let series: Box<dyn Series> = match kind {
            CANDLES => Box::new(Candles),
            LINE => Box::new(Line),
            BROKEN => return Some(Err("it never starts".into())),
            _ => return None,
        };
        Some(Ok(Box::new(NativeSeries::new(series, decode_settings))))
    }
}

impl SettingsSchemas for Kinds {
    fn settings_schema(&self, kind: &str) -> Option<SettingsSchema> {
        let schema = match kind {
            SMA => Sma::SETTINGS.to_schema(),
            CANDLES => Candles::SETTINGS.to_schema(),
            LINE => Line::SETTINGS.to_schema(),
            FAILS | BROKEN => SettingsSchema::default(),
            _ => return None,
        };
        Some(schema)
    }
}

/// A node that reads points and fails each update.
#[derive(Debug)]
struct Fails;

impl Node for Fails {
    fn inputs(&self) -> Vec<Schema> {
        vec![FeedSchema::Points.schema()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![FeedSchema::Points.schema()]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[NodeInput<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Err(NodeError {
            message: "it always fails".into(),
        })
    }
}

/// A session with the test kinds, 400 by 300 pixels, so its plot runs from 24 to 344 across and
/// from 24 to 276 down.
fn session() -> Session {
    let mut session = Session::new(Box::new(Kinds), Box::new(Kinds), Box::new(Kinds)).unwrap();
    session.set_size(400.0, 300.0).unwrap();
    session
}

/// The columns of `count` bars a minute apart from minute `first`. Bar `i` opens at `10 + i`
/// and closes half a point up on even bars and down on odd ones, a point inside its high and
/// low. Its volume is missing on every third bar.
fn bars(first: i32, count: i32) -> [Vec<f64>; 6] {
    let mut columns: [Vec<f64>; 6] = Default::default();
    for i in first..first + count {
        let open = 10.0 + f64::from(i);
        let close = if i % 2 == 0 { open + 0.5 } else { open - 0.5 };
        let volume = if i % 3 == 0 { f64::NAN } else { 100.0 };
        let row = [
            f64::from(i) * MINUTE,
            open,
            open.max(close) + 1.0,
            open.min(close) - 1.0,
            close,
            volume,
        ];
        for (column, value) in columns.iter_mut().zip(row) {
            column.push(value);
        }
    }
    columns
}

/// Calls `call` with `columns` as rows: the times, then the values.
fn with_rows<T>(columns: &[Vec<f64>], call: impl FnOnce(&Rows<'_>) -> T) -> T {
    let (time, values) = columns.split_first().unwrap();
    let values: Vec<&[f64]> = values.iter().map(Vec::as_slice).collect();
    call(&Rows {
        time,
        columns: &values,
    })
}

/// Adds a feed of `bars` at time `now`.
fn add_bars(session: &mut Session, bars: &[Vec<f64>], now: f64) -> NodeId {
    with_rows(bars, |rows| session.add_feed(FeedSchema::Bars, rows, now))
        .unwrap()
        .0
}

/// A node the session's graph no longer holds: a feed added at `now` and removed.
fn removed_feed(session: &mut Session, now: f64) -> NodeId {
    let no_values: &[f64] = &[];
    let rows = Rows {
        time: no_values,
        columns: &[no_values],
    };
    let (node, _) = session.add_feed(FeedSchema::Points, &rows, now).unwrap();
    session.remove_node(node, now).unwrap();
    node
}

/// The settings of an SMA of `close` over `period` rows.
fn sma_of_close(period: i64) -> Settings {
    Settings::new()
        .with("column", "close")
        .with("period", period)
}

/// A session of 30 bars, an SMA of 5 of their closes, and candles of the bars with a line of
/// the SMA in the top pane.
fn candles_and_sma() -> (Session, NodeId, NodeId) {
    let mut session = session();
    let feed = add_bars(&mut session, &bars(0, 30), 1.0);
    let (sma, events) = session
        .add_indicator(SMA, feed, &sma_of_close(5), 2.0)
        .unwrap();
    assert_eq!(events, [], "the SMA works");
    let candles = Settings::new().with("body_fraction", 0.7);
    session
        .add_series(CANDLES, feed, Session::TOP_PANE, &candles)
        .unwrap();
    let line = Settings::new().with("column", "sma");
    session
        .add_series(LINE, sma, Session::TOP_PANE, &line)
        .unwrap();
    (session, feed, sma)
}

/// Turns the last-price line and the tags off, for a test that counts the axes' and the legends'
/// texts.
fn draw_no_last_values(session: &mut Session) {
    session.view.set_last_values(LastValues {
        line: false,
        tags: false,
    });
}

/// The commands in `commands`, with the commands inside each clip in place of the clip.
fn leaves(commands: &[Command]) -> Vec<&Command> {
    commands
        .iter()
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

/// The times of `node`'s output, in milliseconds, and the values of its `column`.
fn output(session: &Session, node: NodeId, column: &str) -> (Vec<f64>, Vec<f64>) {
    let dataset = session.graph.output(node.output(0)).unwrap();
    let times = crate::time::key_times(dataset)
        .iter()
        .map(|&time| crate::time::to_millis(time))
        .collect();
    let found = &dataset.column(column).unwrap().values;
    let achart_core::ColumnValues::F64(values) = found else {
        panic!("{found:?}");
    };
    let values = values.clone();
    (times, values)
}

#[test]
fn rows_reach_a_draw_list_of_candles_and_an_sma() {
    let (mut session, _, sma) = candles_and_sma();
    let (times, averages) = output(&session, sma, "sma");
    assert_eq!(times.len(), 26, "an average from the fifth bar on");
    assert_eq!(
        averages.first(),
        Some(&12.1),
        "of closes 10.5, 10.5, 12.5, 12.5 and 14.5"
    );
    let redraw = session.draw();
    assert_eq!(redraw.events, [], "nothing went wrong");
    let leaves = leaves(&redraw.commands);
    let bodies: Vec<(Paint, usize)> = leaves
        .iter()
        .filter_map(|command| {
            let Command::FillRects { color, rects } = command else {
                return None;
            };
            (*color != ColorToken::Background.into()).then_some((*color, rects.len()))
        })
        .collect();
    assert_eq!(
        bodies,
        [
            (ColorToken::CandleUpBody.into(), 15),
            (ColorToken::CandleDownBody.into(), 15),
            (ColorToken::LastPriceDown.into(), 1),
            (ColorToken::Line.into(), 1),
        ],
        "a body for each bar, fifteen up and fifteen down, and a tag for each series"
    );
    let lines: Vec<usize> = leaves
        .iter()
        .filter_map(|command| {
            let Command::Polyline { points, .. } = command else {
                return None;
            };
            Some(points.len())
        })
        .collect();
    assert_eq!(lines, [26], "the SMA's line, a point for each average");
}

#[test]
fn a_feed_tells_its_schema() {
    let (mut session, feed, sma) = candles_and_sma();
    let gone = removed_feed(&mut session, 3.0);
    let rows = Rows {
        time: &[0.0],
        columns: &[&[1.0]],
    };
    let (points, _) = session.add_feed(FeedSchema::Points, &rows, 4.0).unwrap();
    assert_eq!(session.feed_schema(feed), Some(FeedSchema::Bars), "bars");
    assert_eq!(
        session.feed_schema(points),
        Some(FeedSchema::Points),
        "points"
    );
    assert_eq!(session.feed_schema(sma), None, "an indicator");
    assert_eq!(session.feed_schema(gone), None, "a removed feed");
}

#[test]
fn paint_draws_the_frame_on_a_canvas_and_returns_its_events() {
    let (mut session, feed, _) = candles_and_sma();
    session
        .add_series(BROKEN, feed, Session::TOP_PANE, &Settings::new())
        .unwrap();
    // The last-price line starts beside the legend only where the text is measured, and `draw`
    // below measures none.
    session.view.set_last_values(LastValues {
        line: false,
        tags: true,
    });
    let mut canvas = Recorder::default();
    let events = session.paint(&mut canvas, 2.0);
    assert!(
        matches!(events.as_slice(), [Event::Error(message)] if message.contains("it never starts")),
        "a series that doesn't start: {events:?}"
    );
    let first_transform = canvas
        .calls
        .iter()
        .position(|call| matches!(call, Call::SetTransform { .. }))
        .expect("paint sets the transform");
    let before_paint = &canvas.calls[..first_transform];
    assert!(
        before_paint
            .iter()
            .any(|call| matches!(call, Call::MeasureText(_))),
        "first paint measures axis labels on the canvas: {before_paint:?}"
    );
    let mut expected = Recorder::default();
    let surface = Surface {
        width: 400.0,
        height: 300.0,
        ratio: 2.0,
    };
    let commands = session.draw().commands;
    achart_frontend_canvas::draw(&commands, session.theme(), surface, &mut expected);
    assert!(
        expected.calls.len() > 2,
        "the frame draws candles: {:?}",
        expected.calls
    );
    assert_eq!(
        &canvas.calls[first_transform..],
        expected.calls.as_slice(),
        "the session's list on a canvas of its size, at the ratio given"
    );

    let mut cached = Recorder::default();
    let second_events = session.paint(&mut cached, 2.0);
    assert_eq!(second_events, [], "broken series reported once");
    assert_eq!(
        cached.calls, expected.calls,
        "second paint reuses cached measurements with zero measure_text calls"
    );
}

/// A recorder whose characters are `width` pixels wide on a line of `ascent` and `descent`.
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

/// The `(x, y)` of the first `FillText` call for `wanted` in `recorder`.
fn fill_text_pos(recorder: &Recorder, wanted: &str) -> (f64, f64) {
    recorder
        .calls
        .iter()
        .find_map(|call| {
            if let Call::FillText(text, x, y) = call
                && text == wanted
            {
                Some((*x, *y))
            } else {
                None
            }
        })
        .unwrap_or_else(|| panic!("expected FillText({wanted:?})"))
}

/// How many `MeasureText` calls `recorder` received.
fn measure_count(recorder: &Recorder) -> usize {
    recorder
        .calls
        .iter()
        .filter(|call| matches!(call, Call::MeasureText(_)))
        .count()
}

#[test]
fn paint_measures_labels_on_the_canvas_caches_them_and_remeasures_after_clear() {
    let (mut session, _, _) = candles_and_sma();
    draw_no_last_values(&mut session);
    // The legend's room would move the scale, and with it the labels.
    assert!(session.set_legend(false), "the legend was shown");

    // Frame 1: 10px/char. Right axis widest label "40" = 20px -> gutter max(24, 32) = 32 ->
    // plot.x.max = 368 -> label x = 374, baseline drop = (9 - 3) / 2 = 3.
    let mut narrow = recorder_of(10.0, 9.0, 3.0);
    assert_eq!(session.paint(&mut narrow, 1.0), [], "first paint ok");
    assert!(measure_count(&narrow) > 0, "first paint calls measure_text");
    let (narrow_x, narrow_y) = fill_text_pos(&narrow, "40");
    assert!(
        (narrow_x - 374.0).abs() < 1e-3 && (narrow_y - 27.0).abs() < 1e-3,
        "label position comes from canvas measure_text: ({narrow_x}, {narrow_y})"
    );

    // Frame 2: wider font WITHOUT clearing -> zero measure_text calls, layout stays cached.
    let mut cached_wide = recorder_of(25.0, 14.0, 4.0);
    assert_eq!(session.paint(&mut cached_wide, 1.0), [], "second paint ok");
    assert_eq!(
        measure_count(&cached_wide),
        0,
        "cached measurements avoid repeat measure_text calls"
    );
    assert_eq!(
        fill_text_pos(&cached_wide, "40"),
        (narrow_x, narrow_y),
        "cached layout is unchanged before clear_measure_cache"
    );

    // Frame 3: clear cache (font loaded) -> remeasures and updates axis width and baseline.
    // "40" at 25px/char = 50px -> 62 -> stepped 64 -> plot.x.max = 336 -> label x = 342, drop = 5.
    session.clear_measure_cache();
    let mut loaded_wide = recorder_of(25.0, 14.0, 4.0);
    assert_eq!(session.paint(&mut loaded_wide, 1.0), [], "third paint ok");
    assert!(
        measure_count(&loaded_wide) > 0,
        "clear_measure_cache forces fresh measure_text calls"
    );
    let (wide_x, wide_y) = fill_text_pos(&loaded_wide, "40");
    assert!(
        (wide_x - 342.0).abs() < 1e-3 && (wide_y - 29.0).abs() < 1e-3,
        "label moves to match loaded font after clear: ({wide_x}, {wide_y})"
    );
}

#[test]
fn draw_measured_uses_the_given_measure() {
    struct Wide;
    impl Measure for Wide {
        #[expect(
            clippy::cast_precision_loss,
            reason = "test labels are short and fit an f32 exactly"
        )]
        fn measure(&self, run: &Run<'_>) -> Metrics {
            Metrics {
                advance: run.content.chars().count() as f32 * 30.0,
                ascent: 10.0,
                descent: 2.0,
                boundaries: Vec::new(),
            }
        }
    }
    let (mut session, _, _) = candles_and_sma();
    draw_no_last_values(&mut session);
    let redraw = session.draw_measured(&Wide);
    assert_eq!(redraw.events, [], "no errors");
    // "40" is 2 chars * 30 = 60px -> gutter 72 -> plot.x.max = 328 -> label x = 334.
    let origin = redraw
        .commands
        .iter()
        .find_map(|command| {
            if let Command::Text {
                content, origin, ..
            } = command
                && content == "40"
            {
                Some(*origin)
            } else {
                None
            }
        })
        .expect("label 40");
    assert!(
        (origin.x - 334.0).abs() < 1e-3,
        "draw_measured places label using the given Measure: {origin:?}"
    );
}

#[test]
fn draw_measured_places_each_candle_legend_value_separately() {
    struct TenPx;
    impl Measure for TenPx {
        #[expect(
            clippy::cast_precision_loss,
            reason = "test labels are short and fit an f32 exactly"
        )]
        fn measure(&self, run: &Run<'_>) -> Metrics {
            Metrics {
                advance: run.content.chars().count() as f32 * 10.0,
                ascent: 9.0,
                descent: 3.0,
                boundaries: Vec::new(),
            }
        }
    }
    let (mut session, _, _) = candles_and_sma();
    draw_no_last_values(&mut session);
    let redraw = session.draw_measured(&TenPx);
    assert_eq!(redraw.events, [], "no errors");
    let legend: Vec<_> = redraw
        .commands
        .iter()
        .filter_map(|command| {
            let Command::Text {
                origin,
                content,
                color,
                ..
            } = command
            else {
                return None;
            };
            (*color != ColorToken::AxisText.into()).then_some((
                content.as_str(),
                *color,
                origin.x,
                origin.y,
            ))
        })
        .collect();
    let neutral: Paint = ColorToken::Neutral.into();
    assert_eq!(
        &legend[..4],
        [
            ("O 39", neutral, 28.0, 37.0),
            ("H 40", neutral, 78.0, 37.0),
            ("L 37.5", neutral, 128.0, 37.0),
            ("C 38.5", neutral, 198.0, 37.0),
        ],
        "candle legend values are emitted separately on one baseline: {legend:?}"
    );
    assert_eq!(
        legend.get(4).map(|&(_, color, x, y)| (color, x, y)),
        Some((ColorToken::Line.into(), 28.0, 51.0)),
        "SMA legend stacks on the next line: {legend:?}"
    );
}

#[test]
fn each_feed_call_changes_the_rows_and_the_indicator_follows() {
    let mut session = session();
    let feed = add_bars(&mut session, &bars(0, 6), 1.0);
    let (sma, _) = session
        .add_indicator(SMA, feed, &sma_of_close(5), 2.0)
        .unwrap();
    let minutes =
        |times: Vec<f64>| -> Vec<f64> { times.iter().map(|time| time / MINUTE).collect() };

    let events = with_rows(&bars(6, 2), |rows| session.append(feed, rows, 3.0)).unwrap();
    assert_eq!(events, [], "append");
    let (times, _) = output(&session, feed, "close");
    assert_eq!(
        minutes(times),
        [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0],
        "appended"
    );
    assert_eq!(output(&session, sma, "sma").0.len(), 4, "the SMA follows");

    let mut forming = bars(7, 1);
    forming[4] = vec![30.0];
    with_rows(&forming, |rows| session.update_last(feed, rows, 4.0)).unwrap();
    let (times, closes) = output(&session, feed, "close");
    assert_eq!(times.len(), 8, "the last row is replaced");
    assert_eq!(closes.last(), Some(&30.0), "with its new close");
    let (_, averages) = output(&session, sma, "sma");
    assert_eq!(
        averages.last(),
        Some(&((12.5 + 14.5 + 14.5 + 16.5 + 30.0) / 5.0)),
        "the SMA follows"
    );

    with_rows(&bars(-3, 3), |rows| session.prepend(feed, rows, 5.0)).unwrap();
    let (times, closes) = output(&session, feed, "close");
    assert_eq!(minutes(times).first(), Some(&-3.0), "older rows first");
    assert_eq!(closes.len(), 11, "before the rows there were");
    assert_eq!(output(&session, sma, "sma").0.len(), 7, "the SMA follows");

    with_rows(&bars(100, 2), |rows| session.set_data(feed, rows, 6.0)).unwrap();
    let (times, _) = output(&session, feed, "close");
    assert_eq!(minutes(times), [100.0, 101.0], "set data replaces the rows");
    assert!(
        output(&session, sma, "sma").0.is_empty(),
        "too few rows for an SMA"
    );
}

#[test]
fn rows_out_of_order_are_refused_and_the_graph_is_unchanged() {
    let mut session = session();
    let feed = add_bars(&mut session, &bars(0, 5), 1.0);
    let hash = session.graph.outputs_hash();
    let last_step = session.last_step;
    let mut unsorted = bars(10, 3);
    unsorted[0] = vec![10.0 * MINUTE, 12.0 * MINUTE, 11.0 * MINUTE];
    let cases = [
        (
            with_rows(&unsorted, |rows| session.set_data(feed, rows, 9.0)),
            FeedError::OutOfOrder { row: 2 },
            "setData of rows out of order",
        ),
        (
            with_rows(&bars(3, 2), |rows| session.append(feed, rows, 9.0)),
            FeedError::BeforeEnd { row: 0 },
            "an append before the last row",
        ),
        (
            with_rows(&bars(2, 1), |rows| session.update_last(feed, rows, 9.0)),
            FeedError::BeforeEnd { row: 0 },
            "an update before the row before the last",
        ),
    ];
    for (refused, error, case) in cases {
        assert_eq!(refused, Err(WebError::Feed(error)), "{case}");
        assert_eq!(
            session.graph.outputs_hash(),
            hash,
            "{case}: the rows are unchanged"
        );
        assert_eq!(session.last_step, last_step, "{case}: no step");
        let queued = session.feed(feed).map(|feed| feed.queue.borrow().len());
        assert_eq!(queued, Some(0), "{case}: nothing queued");
    }
    let gone = removed_feed(&mut session, 10.0);
    let missing = with_rows(&bars(5, 1), |rows| session.append(gone, rows, 11.0));
    assert_eq!(missing, Err(WebError::NoSuchFeed(gone)), "no such feed");
}

#[test]
fn points_feed_a_line() {
    let mut session = session();
    let rows = Rows {
        time: &[0.0, MINUTE, 2.0 * MINUTE, 3.0 * MINUTE, 4.0 * MINUTE],
        columns: &[&[1.0, 2.0, f64::NAN, 4.0, 5.0]],
    };
    let (feed, _) = session.add_feed(FeedSchema::Points, &rows, 1.0).unwrap();
    let line = Settings::new().with("column", "value");
    session
        .add_series(LINE, feed, Session::TOP_PANE, &line)
        .unwrap();
    let redraw = session.draw();
    assert_eq!(redraw.events, [], "nothing went wrong");
    let drawn = leaves(&redraw.commands)
        .into_iter()
        .filter(|command| matches!(command, Command::Polyline { .. }))
        .count();
    assert_eq!(drawn, 2, "the line breaks at the missing value");
    let refused = with_rows(&bars(3, 1), |rows| session.append(feed, rows, 2.0));
    assert_eq!(
        refused,
        Err(WebError::Feed(FeedError::Columns {
            expected: 1,
            found: 5
        })),
        "bars aren't points"
    );
}

#[test]
fn steps_never_go_back_in_time() {
    let mut session = session();
    let feed = add_bars(&mut session, &bars(0, 2), 5.0);
    assert_eq!(
        session.last_step,
        Some(Timestamp(5_000_000)),
        "at the page's time"
    );
    with_rows(&bars(2, 1), |rows| session.append(feed, rows, 3.0)).unwrap();
    assert_eq!(
        session.last_step,
        Some(Timestamp(5_000_001)),
        "a nanosecond after"
    );
    with_rows(&bars(3, 1), |rows| session.append(feed, rows, 7.0)).unwrap();
    assert_eq!(
        session.last_step,
        Some(Timestamp(7_000_000)),
        "the page's time again"
    );
    assert!(
        session.graph.journal().steps.is_empty(),
        "no journal is kept"
    );
    assert!(!session.graph.can_undo(), "nor an undo history");
}

#[test]
fn a_node_that_fails_is_an_error_event() {
    let mut session = session();
    let rows = Rows {
        time: &[0.0],
        columns: &[&[1.0]],
    };
    let (feed, _) = session.add_feed(FeedSchema::Points, &rows, 1.0).unwrap();
    let (_, events) = session
        .add_indicator(FAILS, feed, &Settings::new(), 2.0)
        .unwrap();
    assert_eq!(events.len(), 1, "{events:?}");
    let Some(Event::Error(message)) = events.first() else {
        panic!("{events:?}");
    };
    assert!(message.contains("it always fails"), "{message}");
}

#[test]
fn indicators_the_package_cant_build_or_connect_are_refused() {
    let mut session = session();
    let feed = add_bars(&mut session, &bars(0, 5), 1.0);
    let points = Rows {
        time: &[0.0],
        columns: &[&[1.0]],
    };
    let (point_feed, _) = session.add_feed(FeedSchema::Points, &points, 2.0).unwrap();
    let gone = removed_feed(&mut session, 2.5);
    let nodes = session.graph.descriptions().count();
    let unknown = session.add_indicator("achart.rsi", feed, &Settings::new(), 3.0);
    assert_eq!(
        unknown,
        Err(WebError::UnknownKind("achart.rsi".into())),
        "a kind the package lacks"
    );
    let no_input = session.add_indicator(SMA, gone, &sma_of_close(5), 3.0);
    assert_eq!(no_input, Err(WebError::NoSuchNode(gone)), "no input");
    let zero = session.add_indicator(SMA, feed, &sma_of_close(0), 3.0);
    assert_eq!(
        zero.map_err(|error| error.to_string()),
        Err(
            "the settings don't fit `achart.sma`: the setting `period` must be from 1 to \
             10000"
                .into()
        ),
        "a period the schema refuses"
    );
    let unfit = session.add_indicator(SMA, point_feed, &sma_of_close(5), 3.0);
    assert!(
        matches!(unfit, Err(WebError::Connect(_))),
        "points have no close: {unfit:?}"
    );
    assert_eq!(
        session.graph.descriptions().count(),
        nodes,
        "no node was added"
    );
    assert_eq!(
        session.last_step,
        Some(Timestamp(2_500_001)),
        "no step since the removal"
    );
}

#[test]
fn series_go_in_the_pane_asked_for() {
    let mut session = session();
    let feed = add_bars(&mut session, &bars(0, 10), 1.0);
    let gone = removed_feed(&mut session, 2.0);
    let lower = session.add_pane(0.5).unwrap();
    assert_ne!(lower, Session::TOP_PANE, "a new pane");
    let close = Settings::new().with("column", "close");
    let id = session.add_series(LINE, feed, lower, &close).unwrap();
    let placed = session.graph.series(id).unwrap();
    assert_eq!(placed.placements.len(), 1, "one placement");
    let placement = placed.placements.first().unwrap();
    assert_eq!(placement.pane, lower, "in the lower pane");
    let axis = session
        .chart
        .panes
        .pane(lower)
        .unwrap()
        .axes
        .first()
        .unwrap()
        .id;
    assert_eq!(placement.axis, axis, "on its axis");
    assert_eq!(placement.chart, session.chart_id, "on the session's chart");
    assert_eq!(placed.inputs, [feed.output(0)], "reading the feed");
    assert_eq!(placed.kind, LINE, "of the kind asked for");
    assert_eq!(
        decode_settings(&placed.settings),
        Ok(Line::SETTINGS.to_schema().fill_defaults(close.clone())),
        "with its settings and the defaults for the rest"
    );

    let cases = [
        (
            session.add_series(LINE, gone, lower, &close),
            WebError::NoSuchNode(gone),
            "no input",
        ),
        (
            session.add_series(LINE, feed, PaneId(77), &close),
            WebError::NoSuchPane(PaneId(77)),
            "no pane",
        ),
    ];
    for (refused, error, case) in cases {
        assert_eq!(refused, Err(error), "{case}");
    }
    assert_eq!(
        session.add_pane(0.0),
        Err(WebError::Layout(LayoutError::InvalidHeight)),
        "a pane needs a height"
    );
}

#[test]
fn a_series_of_a_kind_the_package_lacks_is_refused() {
    let mut session = session();
    let feed = add_bars(&mut session, &bars(0, 3), 1.0);
    let refused = session.add_series("chart.renko", feed, Session::TOP_PANE, &Settings::new());
    assert_eq!(
        refused,
        Err(WebError::UnknownKind("chart.renko".into())),
        "a kind the package lacks"
    );
    assert_eq!(
        session.graph.series_in_order().count(),
        0,
        "no series was added"
    );
}

#[test]
fn removed_nodes_and_series_leave_the_chart() {
    let (mut session, feed, sma) = candles_and_sma();
    let line = session
        .graph
        .series_in_order()
        .nth(1)
        .map(|(id, _)| id)
        .unwrap();
    assert_eq!(session.remove_series(line), Ok(()), "the SMA's line");
    assert_eq!(
        session.remove_series(line),
        Err(WebError::NoSuchSeries(line)),
        "removed already"
    );
    assert_eq!(session.remove_node(sma, 3.0), Ok(Vec::new()), "the SMA");
    assert!(
        session.graph.description(sma).is_none(),
        "the graph has no SMA"
    );
    assert_eq!(
        session.remove_node(sma, 4.0),
        Err(WebError::NoSuchNode(sma)),
        "removed already"
    );
    assert_eq!(
        session.last_step,
        Some(Timestamp(3_000_000)),
        "a removal steps"
    );
    let polylines = leaves(&session.draw().commands)
        .into_iter()
        .filter(|command| matches!(command, Command::Polyline { .. }))
        .count();
    assert_eq!(polylines, 0, "no line is drawn");
    session.remove_node(feed, 5.0).unwrap();
    let append = with_rows(&bars(30, 1), |rows| session.append(feed, rows, 6.0));
    assert_eq!(append, Err(WebError::NoSuchFeed(feed)), "the feed is gone");
}

#[test]
fn older_rows_at_the_first_rows_time_keep_the_feeds_row() {
    let mut session = session();
    let feed = add_bars(&mut session, &bars(0, 3), 1.0);
    let mut overlap = bars(-2, 3);
    overlap[4] = vec![1.0, 2.0, 99.0];
    with_rows(&overlap, |rows| session.prepend(feed, rows, 2.0)).unwrap();
    let (times, closes) = output(&session, feed, "close");
    assert_eq!(
        times,
        [-2.0 * MINUTE, -MINUTE, 0.0, MINUTE, 2.0 * MINUTE],
        "two older rows, and the feed's row at minute 0 once"
    );
    assert_eq!(
        closes.get(2),
        Some(&10.5),
        "the feed's own close at minute 0"
    );
}

#[test]
#[expect(clippy::float_cmp, reason = "the sizes are exact")]
fn a_size_is_finite_and_not_below_zero() {
    let mut session = session();
    for (width, height) in [(-1.0, 10.0), (10.0, f64::NAN), (f64::INFINITY, 10.0)] {
        let refused = session.set_size(width, height);
        let Err(WebError::BadSize {
            width: refused_width,
            height: refused_height,
        }) = refused
        else {
            panic!("{width} by {height}: {refused:?}");
        };
        assert_eq!(
            (refused_width.to_bits(), refused_height.to_bits()),
            (width.to_bits(), height.to_bits()),
            "{width} by {height}: the size given"
        );
    }
    assert_eq!(session.area.x.max(), 400.0, "the size stays");
    session.set_size(0.0, 0.0).unwrap();
    assert_eq!(
        (session.area.x.max(), session.area.y.max()),
        (0.0, 0.0),
        "nothing is a size"
    );
}

#[test]
fn locale_and_zone_come_from_the_page() {
    let mut session = session();
    let zone = ZoneOffsets::new(3600, Vec::new()).unwrap();
    assert!(session.set_zone(zone.clone()), "a new zone");
    assert!(!session.set_zone(zone), "the same zone");
    let locale = Locale {
        decimal_separator: ',',
        ..Locale::default()
    };
    assert!(session.set_locale(locale.clone()), "a new locale");
    assert!(!session.set_locale(locale), "the same locale");
}

/// A theme of two layers: the bottom one sets `color.up` green and an unknown name, and the
/// page's sets a white background in light mode on top.
fn green_up(session: &mut Session) -> Vec<crate::ThemeWarning> {
    let base = ThemeText {
        name: "achart",
        text: "color.up = \"#00ff00\"\ncolour.down = \"#ff0000\"",
    };
    let page = ThemeText {
        name: "page",
        text: "base = \"achart\"\n[light]\ncolor.background = \"#ffffff\"",
    };
    session.set_theme(&[base, page]).unwrap()
}

/// The warning about the unknown name in [`green_up`]'s bottom layer.
fn unknown_name() -> crate::ThemeWarning {
    crate::ThemeWarning {
        layer: Some(0),
        token: None,
        message: "`colour.down` isn't a token, so it is skipped".into(),
    }
}

#[test]
fn a_theme_stack_draws_and_returns_its_warnings() {
    let mut session = session();
    assert_eq!(
        green_up(&mut session),
        [unknown_name()],
        "only the unknown name, in the dark default mode"
    );
    assert_eq!(
        session.theme().color(ColorToken::Up),
        Color::rgb(0, 255, 0),
        "the bottom layer's green"
    );
    assert_eq!(session.theme().mode(), Mode::Dark, "the default mode");
    assert_ne!(
        session.theme().color(ColorToken::Background),
        Color::rgb(255, 255, 255),
        "the light section isn't drawn in dark mode"
    );
}

#[test]
fn a_mode_switch_returns_that_modes_warnings() {
    let mut session = session();
    green_up(&mut session);
    let light = session.set_mode(Mode::Light);
    assert_eq!(
        light.first(),
        Some(&unknown_name()),
        "set_mode(Light) repeats the unknown-token warning first: {light:?}"
    );
    assert!(
        light
            .iter()
            .any(|warning| warning.token == Some(ColorToken::Up.into()) && warning.layer.is_none()),
        "set_mode(Light) adds the green's low contrast on white: {light:?}"
    );
    assert_eq!(session.theme().mode(), Mode::Light, "light");
    assert_eq!(
        session.theme().color(ColorToken::Background),
        Color::rgb(255, 255, 255),
        "the light section's background"
    );
}

#[test]
fn reduced_motion_stops_every_duration_and_returns_the_warnings() {
    let mut session = session();
    green_up(&mut session);
    assert_eq!(
        session.set_reduced_motion(true),
        [unknown_name()],
        "the same warnings, since motion changes no colour"
    );
    assert_eq!(session.theme().motion(MotionToken::Normal), 0, "no motion");
    session.set_reduced_motion(false);
    assert!(
        session.theme().motion(MotionToken::Normal) > 0,
        "motion again once the page allows it"
    );
}

#[test]
fn replacing_a_theme_preserves_motion_and_the_pages_mode_choice() {
    let mut session = session();
    session.set_reduced_motion(true);
    let fixed = ThemeText {
        name: "page",
        text: r#"base = "color-blind"
modes = "dark"
"plugin/a/x" = "3""#,
    };
    let warnings = session.set_theme(&[fixed]).unwrap();
    assert_eq!(warnings[0].layer, Some(0));
    assert_eq!(session.set_mode(Mode::Light), warnings);
    assert_eq!(session.theme().mode(), Mode::Dark);
    assert_eq!(session.theme().motion(MotionToken::Normal), 0);
    assert_eq!(session.set_reduced_motion(true), warnings);
    for _ in 0..2 {
        assert_eq!(session.set_reduced_motion(false), warnings);
        assert!(session.theme().motion(MotionToken::Normal) > 0);
        assert_eq!(session.theme().layers().len(), 2);
    }
    session.set_theme(&[]).unwrap();
    assert_eq!(session.theme().mode(), Mode::Light);
}

#[test]
fn a_refused_stack_leaves_the_theme_as_it_was() {
    let mut session = session();
    green_up(&mut session);
    let theme = session.theme().clone();
    let unknown = ThemeText {
        name: "page",
        text: "base = \"stone\"",
    };
    assert_eq!(
        session.set_theme(&[unknown]),
        Err(WebError::Theme(ThemeError::Base {
            layer: 0,
            base: "stone".into()
        })),
        "a base the page doesn't have"
    );
    assert_eq!(session.theme(), &theme, "the green theme stays");
}

#[test]
fn an_empty_stack_is_the_engines_base() {
    let mut session = session();
    green_up(&mut session);
    assert_eq!(
        session.set_theme(&[]),
        Ok(Vec::new()),
        "no layers, no warnings"
    );
    assert!(session.theme().layers().is_empty(), "no layers on the base");
}

#[test]
fn errors_say_what_was_refused() {
    let first = add_bars(&mut session(), &bars(0, 1), 1.0);
    let cases = [
        (
            WebError::Feed(FeedError::NoLastRow),
            "the feed has no last row to update",
        ),
        (
            WebError::NoSuchFeed(first),
            "node 0 isn't a feed of this chart",
        ),
        (WebError::NoSuchNode(first), "the chart has no node 0"),
        (
            WebError::NoSuchSeries(achart_core::SeriesId(7)),
            "the chart has no series 7",
        ),
        (
            WebError::BadRange { from: 2.0, to: 1.0 },
            "a chart can't show 2 to 1: the times are milliseconds since the Unix epoch in the \
             years 1677 to 2262, and the end comes after the start",
        ),
        (
            WebError::UnknownKind("achart.rsi".into()),
            "the chart has no kind `achart.rsi` built in; a plugin's kind needs the full engine",
        ),
        (
            WebError::Node(NodeError {
                message: "a period of 0".into(),
            }),
            "couldn't build the node: a period of 0",
        ),
        (WebError::NoSuchPane(PaneId(5)), "the chart has no pane 5"),
        (
            WebError::Layout(LayoutError::InvalidHeight),
            &LayoutError::InvalidHeight.to_string(),
        ),
        (WebError::SettingsTooLarge, "the settings are too large"),
        (
            WebError::BadSize {
                width: -1.0,
                height: 2.0,
            },
            "a chart can't be -1 by 2 pixels: a size is a finite number, at least 0",
        ),
        (
            WebError::Theme(ThemeError::Base {
                layer: 1,
                base: "x".into(),
            }),
            "theme layer 1 builds on `x`, which is neither the built-in theme the stack lies on \
             nor a layer below it",
        ),
        (WebError::Graph("refused".into()), "refused"),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message, "{error:?}");
    }
}

#[test]
fn a_session_shows_its_chart_and_feeds_when_debugged() {
    let mut session = session();
    let feed = add_bars(&mut session, &bars(0, 1), 1.0);
    let debugged = format!("{session:?}");
    assert!(debugged.starts_with("Session { chart: "), "{debugged}");
    assert!(
        debugged.contains(&format!("feeds: [{feed:?}]")),
        "{debugged}"
    );
}

#[test]
fn settings_are_filled_with_the_defaults_and_checked_against_the_schema() {
    let mut session = session();
    let feed = add_bars(&mut session, &bars(0, 30), 1.0);
    let (sma, _) = session
        .add_indicator(SMA, feed, &Settings::new(), 2.0)
        .unwrap();
    let saved = session.graph.description(sma).unwrap();
    assert_eq!(
        decode_settings(&saved.settings),
        Ok(Sma::SETTINGS.defaults()),
        "the SMA plugin's defaults"
    );
    let mut refused = |settings: Settings| {
        let error = session
            .add_series(CANDLES, feed, Session::TOP_PANE, &settings)
            .unwrap_err();
        error.to_string()
    };
    let cases = [
        (
            "a body wider than a bar",
            Settings::new().with("body_fraction", 5.0),
            "the settings don't fit `chart.candles`: the setting `body_fraction` must be from 0 \
             to 1",
        ),
        (
            "a body of NaN",
            Settings::new().with("body_fraction", f64::NAN),
            "the settings don't fit `chart.candles`: the setting `body_fraction` must be from 0 \
             to 1",
        ),
        (
            "a setting the schema lacks",
            Settings::new().with("wick", 1.0),
            "the settings don't fit `chart.candles`: the setting `wick` isn't in the schema",
        ),
    ];
    for (case, settings, expected) in cases {
        assert_eq!(refused(settings), expected, "{case}");
    }
    assert_eq!(
        session.graph.series_in_order().count(),
        0,
        "no series was added"
    );
}

#[test]
fn a_kind_without_a_schema_is_one_the_package_lacks() {
    struct NoSchemas;
    impl SettingsSchemas for NoSchemas {
        fn settings_schema(&self, _kind: &str) -> Option<SettingsSchema> {
            None
        }
    }
    let mut session = Session::new(Box::new(Kinds), Box::new(Kinds), Box::new(NoSchemas)).unwrap();
    let feed = add_bars(&mut session, &bars(0, 3), 1.0);
    let sma = session.add_indicator(SMA, feed, &sma_of_close(2), 2.0);
    assert_eq!(sma, Err(WebError::UnknownKind(SMA.into())), "an indicator");
    let line = session.add_series(LINE, feed, Session::TOP_PANE, &Settings::new());
    assert_eq!(line, Err(WebError::UnknownKind(LINE.into())), "a series");
}

#[test]
fn a_series_of_a_column_its_input_lacks_is_refused_when_added() {
    let (mut session, _, sma) = candles_and_sma();
    let points = Rows {
        time: &[0.0],
        columns: &[&[1.0]],
    };
    let (point_feed, _) = session.add_feed(FeedSchema::Points, &points, 3.0).unwrap();
    let series = session.graph.series_in_order().count();
    let cases = [
        ("a line of close on points", point_feed),
        ("a line of close on an SMA", sma),
    ];
    for (case, input) in cases {
        let refused = session.add_series(LINE, input, Session::TOP_PANE, &Settings::new());
        assert_eq!(
            refused.map_err(|error| error.to_string()),
            Err(
                "a `chart.line` series can't read its input: the output bound to input 0 has \
                 no column named `close`"
                    .into()
            ),
            "{case}"
        );
    }
    let candles = session.add_series(CANDLES, sma, Session::TOP_PANE, &Settings::new());
    assert!(
        matches!(&candles, Err(WebError::Unfit { kind, .. }) if kind == CANDLES),
        "candles of an SMA: {candles:?}"
    );
    assert_eq!(
        session.graph.series_in_order().count(),
        series,
        "no series was added"
    );
    let value = Settings::new().with("column", "value");
    assert!(
        session
            .add_series(LINE, point_feed, Session::TOP_PANE, &value)
            .is_ok(),
        "a line of the points' value"
    );
}

#[test]
fn a_node_tells_its_output_columns() {
    let (mut session, feed, sma) = candles_and_sma();
    let gone = removed_feed(&mut session, 3.0);
    let names = |columns: &[&str]| columns.iter().map(|&name| name.to_owned()).collect();
    assert_eq!(
        session.output_columns(feed),
        Ok(names(&["time", "open", "high", "low", "close", "volume"])),
        "bars"
    );
    assert_eq!(
        session.output_columns(sma),
        Ok(names(&["time", "sma"])),
        "an SMA"
    );
    assert_eq!(
        session.output_columns(gone),
        Err(WebError::NoSuchNode(gone)),
        "a removed feed"
    );
}

/// The non-axis text commands in `commands`, which are the panes' legend lines.
fn legend_texts(commands: &[Command]) -> Vec<&str> {
    commands
        .iter()
        .filter_map(|command| {
            let Command::Text { content, color, .. } = command else {
                return None;
            };
            (*color != ColorToken::AxisText.into()).then_some(content.as_str())
        })
        .collect()
}

#[test]
fn set_legend_hides_and_restores_legend_while_keeping_crosshair_events() {
    let (mut session, _, _) = candles_and_sma();
    draw_no_last_values(&mut session);
    let ids: Vec<_> = session.graph.series_in_order().map(|(id, _)| id).collect();
    assert!(session.legend(), "legend defaults to true");
    assert!(
        !legend_texts(&session.draw().commands).is_empty(),
        "default draw includes legend text"
    );

    assert!(
        !session.set_legend(true),
        "setting legend to its current value reports no change"
    );
    assert!(session.set_legend(false), "hiding legend reports change");
    assert!(
        !session.set_legend(false),
        "hiding legend twice reports no change"
    );
    assert!(!session.legend(), "legend reflects false");
    let hidden = session.draw();
    assert_eq!(hidden.events, [], "no draw errors");
    assert_eq!(
        legend_texts(&hidden.commands),
        Vec::<&str>::new(),
        "draw omits legend text when hidden"
    );
    assert!(
        leaves(&hidden.commands)
            .iter()
            .any(|command| matches!(command, Command::Polyline { .. })),
        "series still draw when legend is hidden"
    );

    let bar_12_x = 24.0 + 320.0 * 12.0 / 29.0;
    let moved = session.input(&Input::Pointer(PointerEvent {
        action: PointerAction::Moved,
        point: Point::new(bar_12_x, 150.0),
        modifiers: Modifiers::default(),
    }));
    let average = (18.5 + 18.5 + 20.5 + 20.5 + 22.5) / 5.0;
    assert_eq!(
        moved.events,
        [Event::Crosshair(Some(CrosshairAt {
            time: 12.0 * MINUTE,
            values: vec![
                (*ids.first().unwrap(), Some(22.5)),
                (*ids.get(1).unwrap(), Some(average)),
            ],
        }))],
        "crosshair events still report live values when legend is hidden"
    );

    assert!(session.set_legend(true), "restoring legend reports change");
    assert!(session.legend(), "legend reflects true again");
    assert!(
        !legend_texts(&session.draw().commands).is_empty(),
        "restoring legend emits legend text again"
    );
}

#[test]
fn series_colour_and_line_style_settings_validate_tokens_and_oklch() {
    let mut session = session();
    let feed = add_bars(&mut session, &bars(0, 5), 1.0);
    let styled = Settings::new()
        .with("column", "close")
        .with("color", "oklch(0.62 0.15 160)")
        .with("line_style", "{dash.series-2}");
    assert!(
        session
            .add_series(LINE, feed, Session::TOP_PANE, &styled)
            .is_ok(),
        "oklch colour and dash token accepted"
    );
    let bad = Settings::new()
        .with("column", "close")
        .with("color", "{color.live}");
    assert!(
        matches!(
            session.add_series(LINE, feed, Session::TOP_PANE, &bad),
            Err(WebError::Settings { .. })
        ),
        "host-only colour token refused"
    );
    let plugin_token_line = Settings::new()
        .with("column", "close")
        .with("color", "{plugin/chart.line/foo}");
    assert!(
        matches!(
            session.add_series(LINE, feed, Session::TOP_PANE, &plugin_token_line),
            Err(WebError::Settings { .. })
        ),
        "native lite line series refuses plugin token upfront"
    );
    let plugin_token_candles = Settings::new().with("up", "{plugin/chart.candles/foo}");
    assert!(
        matches!(
            session.add_series(CANDLES, feed, Session::TOP_PANE, &plugin_token_candles),
            Err(WebError::Settings { .. })
        ),
        "native lite candles series refuses plugin token upfront"
    );
}
