//! Tests of the candles, OHLC bars, markers and volume profile as [`Series`]: their settings,
//! what they bind, and that they draw what their functions draw, with hit shapes naming rows.

use achart_abi::settings_schema::check_static;
use achart_core::Timestamp;
use achart_core::settings::Settings;
use achart_core::{Column, ColumnSpec, ColumnType, ColumnValues, Dataset, Schema, StrValues};
use achart_draw::theme::ColorToken;
use achart_draw::{Color, Command, Paint, Rect};
use achart_series::{Bound, LegendValue, RowShape, Series, SeriesError};
use achart_view::{
    AxisFit, FitColumn, Frame, LinearScale, Session, SessionScale, Sessions, Shape, Span, XScale,
    YScale,
};
use alloc::vec;
use alloc::vec::Vec;

use crate::test_support::{bars, price_scale, time_scale};
use crate::{
    CandleColors, CandleStyle, Candles, MarkerStyle, Markers, OhlcBars, OhlcStyle, ProfileStyle,
    VolumeProfile, candles, markers, ohlc_bars, volume_profile,
};

/// Times 0 to 10 across 100 pixels and prices 0 to 100 across 100 pixels, so the bar at time
/// `t` is at x `10 t` and a price `p` at y `100 - p`.
fn frame() -> Frame {
    Frame {
        x: time_scale(0, 10, 0.0, 100.0),
        y: YScale::Linear(price_scale()),
    }
}

/// Bars at times 1, 2 and 3: up, down, up.
fn three_bars() -> Dataset {
    bars(&[
        (1, [20.0, 40.0, 10.0, 30.0]),
        (2, [30.0, 35.0, 15.0, 25.0]),
        (3, [25.0, 50.0, 20.0, 45.0]),
    ])
}

fn fit(input: usize, columns: &[&str]) -> AxisFit {
    AxisFit {
        columns: columns
            .iter()
            .map(|&column| FitColumn {
                input,
                column: column.into(),
            })
            .collect(),
        include: Vec::new(),
    }
}

fn f64_schema(columns: &[&str], key: Option<ColumnType>) -> Schema {
    Schema {
        columns: columns
            .iter()
            .map(|&name| ColumnSpec::new(name, ColumnType::F64))
            .collect(),
        key,
        tags: Vec::new(),
    }
}

/// The hit shape of a bar `width` wide around `center`, from the price `high` to `low`.
fn bar_shape(row: usize, center: f32, width: f32, high: f32, low: f32) -> RowShape {
    RowShape {
        row,
        shape: Shape::Rect(Rect {
            x: center - width / 2.0,
            y: 100.0 - high,
            width,
            height: high - low,
        }),
    }
}

#[test]
fn every_schema_keeps_the_rules_a_plugins_schema_keeps() {
    let series: [(&dyn Series, &str); 4] = [
        (&Candles, "candles"),
        (&OhlcBars, "OHLC bars"),
        (&Markers, "markers"),
        (&VolumeProfile, "volume profile"),
    ];
    for (series, name) in series {
        assert_eq!(check_static(&series.settings()), Ok(()), "{name}");
    }
    assert_eq!(
        Markers.settings().defaults(),
        Settings::new()
            .with("labels", false)
            .with("size", 8.0)
            .with("gap", 4.0)
            .with("text_size", 12.0)
            .with("above", "{color.down}")
            .with("below", "{color.up}"),
        "the markers' defaults are MarkerStyle's, without labels"
    );
    assert_eq!(
        VolumeProfile.settings().defaults(),
        Settings::new()
            .with("row_fraction", 0.8)
            .with("width_fraction", 0.25)
            .with("side", "right")
            .with("color", "{color.neutral-fill}"),
        "the volume profile's defaults"
    );
    assert_eq!(
        Candles.settings().defaults(),
        Settings::new()
            .with("body_fraction", 0.7)
            .with("hollow", false)
            .with("up_body", "{color.candle-up-body}")
            .with("up_border", "{color.candle-up-border}")
            .with("up_wick", "{color.candle-up-wick}")
            .with("down_body", "{color.candle-down-body}")
            .with("down_border", "{color.candle-down-border}")
            .with("down_wick", "{color.candle-down-wick}"),
        "the candles' defaults"
    );
    assert_eq!(
        OhlcBars.settings().defaults(),
        Settings::new()
            .with("tick_fraction", 0.7)
            .with("up", "{color.up}")
            .with("down", "{color.down}"),
        "the OHLC bars' defaults"
    );
}

#[test]
fn bars_bind_their_prices() {
    let legend = ["open", "high", "low", "close"]
        .into_iter()
        .zip(["O", "H", "L", "C"])
        .map(|(column, label)| LegendValue {
            input: 0,
            column: column.into(),
            label: label.into(),
            paint: ColorToken::Neutral.into(),
        })
        .collect();
    let expected = Bound {
        inputs: vec![f64_schema(
            &["open", "high", "low", "close"],
            Some(ColumnType::Timestamp),
        )],
        fit: fit(0, &["high", "low"]),
        legend,
    };
    assert_eq!(
        Candles.bind(&Settings::new()),
        Ok(expected.clone()),
        "candles"
    );
    assert_eq!(OhlcBars.bind(&Settings::new()), Ok(expected), "OHLC bars");
}

#[test]
fn markers_and_profiles_bind_two_inputs() {
    let text = ColumnSpec::new("text", ColumnType::Str);
    for (labels, extra) in [(false, None), (true, Some(text))] {
        let events = Schema {
            columns: [ColumnSpec::new("position", ColumnType::Str)]
                .into_iter()
                .chain(extra)
                .collect(),
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        };
        assert_eq!(
            Markers.bind(&Settings::new().with("labels", labels)),
            Ok(Bound {
                inputs: vec![
                    events,
                    f64_schema(&["high", "low"], Some(ColumnType::Timestamp))
                ],
                fit: fit(1, &["high", "low"]),
                legend: Vec::new(),
            }),
            "markers, labels {labels}: text is read only with labels"
        );
    }
    assert_eq!(
        VolumeProfile.bind(&Settings::new()),
        Ok(Bound {
            inputs: vec![
                f64_schema(&[], Some(ColumnType::Timestamp)),
                f64_schema(&["low", "high", "volume"], None),
            ],
            fit: fit(1, &["low", "high"]),
            legend: Vec::new(),
        }),
        "volume profile"
    );
}

#[test]
fn bars_draw_what_their_functions_draw_with_a_shape_per_bar() {
    let data = three_bars();
    let frame = frame();
    let candle_settings = Candles.settings().defaults().with("body_fraction", 0.5);
    let candle_style = CandleStyle {
        body_fraction: 0.5,
        ..CandleStyle::default()
    };
    let drawn = Candles.draw(&candle_settings, &[&data], &frame).unwrap();
    assert_eq!(
        Ok(drawn.commands),
        candles(&data, &frame.x, &frame.y, candle_style),
        "candles"
    );
    assert_eq!(
        drawn.shapes,
        [
            bar_shape(0, 10.0, 5.0, 40.0, 10.0),
            bar_shape(1, 20.0, 5.0, 35.0, 15.0),
            bar_shape(2, 30.0, 5.0, 50.0, 20.0),
        ],
        "a candle's shape runs from its high to its low, as wide as its body"
    );
    let ohlc_settings = OhlcBars.settings().defaults().with("tick_fraction", 0.6);
    let ohlc_style = OhlcStyle {
        tick_fraction: 0.6,
        ..OhlcStyle::default()
    };
    let drawn = OhlcBars.draw(&ohlc_settings, &[&data], &frame).unwrap();
    assert_eq!(
        Ok(drawn.commands),
        ohlc_bars(&data, &frame.x, &frame.y, ohlc_style),
        "OHLC bars"
    );
    assert_eq!(
        drawn.shapes.first(),
        Some(&bar_shape(0, 10.0, 6.0, 40.0, 10.0)),
        "an OHLC bar's shape is as wide as its ticks together"
    );
}

#[test]
fn hollow_candles_leave_only_the_up_bodies_unfilled() {
    let filled = Candles.settings().defaults();
    let fills = |settings: &Settings| -> Vec<Paint> {
        Candles
            .draw(settings, &[&three_bars()], &frame())
            .unwrap()
            .commands
            .into_iter()
            .filter_map(|command| {
                if let Command::FillRects { color, .. } = command {
                    Some(color)
                } else {
                    None
                }
            })
            .collect()
    };
    let (up, down) = (
        ColorToken::CandleUpBody.into(),
        ColorToken::CandleDownBody.into(),
    );
    let clear = Paint::Color(Color::parse("#00000000").unwrap());
    assert_eq!(fills(&filled), [up, down], "filled by default");
    assert_eq!(
        fills(&filled.clone().with("hollow", true)),
        [clear, down],
        "hollow"
    );
    let before_the_setting = filled
        .iter()
        .filter(|(name, _)| *name != "hollow")
        .fold(Settings::new(), |kept, (name, value)| {
            kept.with(name, value.clone())
        });
    assert_eq!(
        fills(&before_the_setting),
        [up, down],
        "settings saved before `hollow` still draw"
    );
}

#[test]
fn a_merged_candle_names_its_last_bar() {
    // 10 ns per pixel, so the bars at times 1, 2 and 3 share the first column.
    let frame = Frame {
        x: time_scale(0, 100, 0.0, 10.0),
        y: YScale::Linear(price_scale()),
    };
    let settings = Candles.settings().defaults();
    let drawn = Candles.draw(&settings, &[&three_bars()], &frame).unwrap();
    let rows: Vec<usize> = drawn.shapes.iter().map(|shape| shape.row).collect();
    assert_eq!(rows, [2], "one candle for the three bars, naming the last");
    let ohlc = OhlcBars
        .draw(&OhlcBars.settings().defaults(), &[&three_bars()], &frame)
        .unwrap();
    let rows: Vec<usize> = ohlc.shapes.iter().map(|shape| shape.row).collect();
    assert_eq!(rows, [2], "and one OHLC bar");
}

/// Events at times 1 and 3, one above its bar and one below, each with a label.
fn events() -> Dataset {
    let positions = StrValues::from_strs(["above", "below"]).unwrap();
    let texts = StrValues::from_strs(["buy", "sell"]).unwrap();
    Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(vec![Timestamp(1), Timestamp(3)]),
            ),
            Column::new("position", ColumnValues::Str(positions)),
            Column::new("text", ColumnValues::Str(texts)),
        ],
        Some("time"),
    )
    .unwrap()
}

#[test]
fn markers_draw_what_their_function_draws_with_a_shape_per_marker() {
    let (events, data, frame) = (events(), three_bars(), frame());
    let settings = Markers
        .settings()
        .defaults()
        .with("labels", true)
        .with("size", 6.0)
        .with("gap", 2.0)
        .with("text_size", 9.0);
    let style = MarkerStyle {
        size: 6.0,
        gap: 2.0,
        text_size: 9.0,
        ..MarkerStyle::default()
    };
    let drawn = Markers.draw(&settings, &[&events, &data], &frame).unwrap();
    assert_eq!(
        Ok(drawn.commands),
        markers(&events, &data, &frame.x, &frame.y, style),
        "the commands"
    );
    // The first marker's tip is 2 pixels above the high of 40, at y 58, and its flat side 6
    // further up; the second's tip is 2 below the low of 20, at y 82.
    let square = |row: usize, center: f32, top: f32| RowShape {
        row,
        shape: Shape::Rect(Rect {
            x: center - 3.0,
            y: top,
            width: 6.0,
            height: 6.0,
        }),
    };
    assert_eq!(
        drawn.shapes,
        [square(0, 10.0, 52.0), square(1, 30.0, 82.0)],
        "the square around each triangle, naming its event"
    );
    assert_eq!(
        Markers.draw(&settings, &[&events], &frame),
        Err(SeriesError::MissingInput(1)),
        "markers need their bars"
    );
}

/// A profile of two rows of prices, 10 to 20 with 50 traded and 20 to 30 with 100.
fn profile() -> Dataset {
    Dataset::new(
        vec![
            Column::new("low", ColumnValues::F64(vec![10.0, 20.0])),
            Column::new("high", ColumnValues::F64(vec![20.0, 30.0])),
            Column::new("volume", ColumnValues::F64(vec![50.0, 100.0])),
        ],
        Some("low"),
    )
    .unwrap()
}

#[test]
fn a_volume_profile_grows_from_the_side_it_is_set_to() {
    let (bars, profile) = (three_bars(), profile());
    // A plot from x 20 to 120.
    let frame = Frame {
        x: time_scale(0, 10, 20.0, 120.0),
        ..frame()
    };
    let cases = [
        ("right", Span::new(120.0, 80.0)),
        ("left", Span::new(20.0, 60.0)),
        ("diagonal", Span::new(120.0, 80.0)),
    ];
    for (side, pixels) in cases {
        let settings = VolumeProfile
            .settings()
            .defaults()
            .with("width_fraction", 0.4)
            .with("row_fraction", 0.5)
            .with("side", side);
        let drawn = VolumeProfile
            .draw(&settings, &[&bars, &profile], &frame)
            .unwrap();
        let volume = LinearScale::new(Span::new(0.0, 100.0), pixels).unwrap();
        let half_rows = ProfileStyle {
            row_fraction: 0.5,
            ..ProfileStyle::default()
        };
        assert_eq!(
            Ok(drawn.commands),
            volume_profile(&profile, &frame.y, &volume, half_rows),
            "{side}: the longest bar takes 40% of the plot"
        );
        assert_eq!(drawn.shapes, [], "{side}: no shapes");
    }
}

#[test]
fn a_volume_profile_without_its_columns_is_an_error() {
    let no_low = Dataset::new(
        vec![
            Column::new("high", ColumnValues::F64(vec![20.0])),
            Column::new("volume", ColumnValues::F64(vec![0.0])),
        ],
        None,
    )
    .unwrap();
    let settings = VolumeProfile.settings().defaults();
    assert_eq!(
        VolumeProfile.draw(&settings, &[&three_bars(), &no_low], &frame()),
        Err(SeriesError::MissingColumn("low".into())),
        "no low, and no volume to draw"
    );
    let no_high = Dataset::new(
        vec![
            Column::new("low", ColumnValues::F64(vec![20.0])),
            Column::new("volume", ColumnValues::F64(vec![0.0])),
        ],
        None,
    )
    .unwrap();
    assert_eq!(
        VolumeProfile.draw(&settings, &[&three_bars(), &no_high], &frame()),
        Err(SeriesError::MissingColumn("high".into())),
        "no high"
    );
}

#[test]
fn a_volume_profile_without_volume_draws_nothing() {
    let empty = Dataset::new(
        vec![
            Column::new("low", ColumnValues::F64(vec![10.0])),
            Column::new("high", ColumnValues::F64(vec![20.0])),
            Column::new("volume", ColumnValues::F64(vec![f64::NAN])),
        ],
        None,
    )
    .unwrap();
    let settings = VolumeProfile.settings().defaults();
    assert_eq!(
        VolumeProfile.draw(&settings, &[&three_bars(), &empty], &frame()),
        Ok(achart_series::Drawn::default())
    );
    let drawn = VolumeProfile
        .draw(&settings, &[&three_bars(), &profile()], &frame())
        .unwrap();
    assert!(
        matches!(drawn.commands.as_slice(), [Command::FillRects { .. }]),
        "a profile with volume draws its bars: {drawn:?}"
    );
}

#[test]
fn candles_on_a_session_time_frame_leave_out_closed_time() {
    // Open 0 to 5 and 10 to 15: the bar at time 11 is one open nanosecond after the one at 4.
    let sessions = Sessions::new(vec![
        Session {
            open: Timestamp(0),
            close: Timestamp(5),
        },
        Session {
            open: Timestamp(10),
            close: Timestamp(15),
        },
    ])
    .unwrap();
    let x = SessionScale::new(sessions, Timestamp(0), Timestamp(15), Span::new(0.0, 100.0));
    let frame = Frame {
        x: XScale::Session(x.unwrap()),
        y: YScale::Linear(price_scale()),
    };
    let data = bars(&[
        (4, [20.0, 40.0, 10.0, 30.0]),
        (11, [30.0, 35.0, 15.0, 25.0]),
    ]);
    let drawn = Candles
        .draw(&Candles.settings().defaults(), &[&data], &frame)
        .unwrap();
    let centers: Vec<f32> = drawn
        .shapes
        .iter()
        .filter_map(|shape| match shape.shape {
            Shape::Rect(rect) => Some(rect.x + rect.width / 2.0),
            Shape::Disc { .. } | Shape::Segment(_) => None,
        })
        .collect();
    assert_eq!(
        centers,
        [40.0, 60.0],
        "10 pixels per open nanosecond: session times 4 and 6"
    );
}

/// Above-bar events at `times`, with no text column.
fn above_events(times: &[i64]) -> Dataset {
    let positions = StrValues::from_strs(times.iter().map(|_| "above")).unwrap();
    let times = times.iter().copied().map(Timestamp).collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("position", ColumnValues::Str(positions)),
        ],
        Some("time"),
    )
    .unwrap()
}

#[test]
fn markers_on_a_session_time_frame_measure_the_last_bar_in_session_time() {
    // Open 0..10, 30..40, and 100..110: bars at 10 and 40 are 10 open ns apart, so the last bar
    // runs across the closed gap 40..100 up to 110.
    let sessions = Sessions::new(
        [(0, 10), (30, 40), (100, 110)]
            .map(|(open, close)| Session {
                open: Timestamp(open),
                close: Timestamp(close),
            })
            .to_vec(),
    )
    .unwrap();
    let x = SessionScale::new(
        sessions,
        Timestamp(0),
        Timestamp(110),
        Span::new(0.0, 300.0),
    );
    let session_frame = Frame {
        x: XScale::Session(x.unwrap()),
        y: YScale::Linear(price_scale()),
    };
    let data = bars(&[
        (10, [20.0, 40.0, 10.0, 30.0]),
        (40, [30.0, 50.0, 20.0, 45.0]),
    ]);
    let evs = above_events(&[40, 105, 110]);
    let settings = Markers.settings().defaults();
    let drawn = Markers
        .draw(&settings, &[&evs, &data], &session_frame)
        .unwrap();
    assert_eq!(
        Ok(drawn.commands),
        markers(
            &evs,
            &data,
            &session_frame.x,
            &session_frame.y,
            MarkerStyle::default()
        ),
        "matches markers() on the frame"
    );
    let rows = |shapes: &[RowShape]| -> Vec<usize> { shapes.iter().map(|s| s.row).collect() };
    assert_eq!(
        rows(&drawn.shapes),
        [0, 1],
        "event 105 falls inside the last bar's 10 open ns; event 110 is at its end"
    );
    let wall_frame = Frame {
        x: time_scale(0, 110, 0.0, 300.0),
        y: YScale::Linear(price_scale()),
    };
    let wall = Markers
        .draw(&settings, &[&evs, &data], &wall_frame)
        .unwrap();
    assert_eq!(
        rows(&wall.shapes),
        [0],
        "on a wall-time frame bar 40 ends at 70, so event 105 is excluded"
    );
}

/// `dataset` with only its key and the columns `schema` names, as the host feeds a series
/// plugin only what its Bind declared (ADR 0065).
fn bound_only(dataset: &Dataset, schema: &Schema) -> Dataset {
    let key = dataset.key().map(|key| key.name.clone());
    let columns = dataset
        .columns()
        .iter()
        .filter(|column| {
            key.as_ref() == Some(&column.name)
                || schema.columns.iter().any(|spec| spec.name == column.name)
        })
        .cloned()
        .collect();
    Dataset::new(columns, key.as_deref()).unwrap()
}

/// `dataset` with an extra `f64` column `noise` that no series reads.
fn with_noise(dataset: &Dataset) -> Dataset {
    let mut columns = dataset.columns().to_vec();
    let rows = dataset.row_count();
    columns.push(Column::new("noise", ColumnValues::F64(vec![7.0; rows])));
    Dataset::new(columns, dataset.key().map(|key| key.name.as_str())).unwrap()
}

/// The bars, with `volume` and a column no series reads.
fn wide_bars() -> Dataset {
    let bars = three_bars();
    let mut columns = bars.columns().to_vec();
    columns.push(Column::new(
        "volume",
        ColumnValues::F64(vec![5.0, 9.0, 4.0]),
    ));
    with_noise(&Dataset::new(columns, Some("time")).unwrap())
}

#[test]
fn every_series_draws_the_same_from_only_the_columns_it_binds() {
    let (bars, events, profile) = (wide_bars(), with_noise(&events()), with_noise(&profile()));
    let histogram = |column: &str, colors: &str| {
        achart_series::Histogram
            .settings()
            .defaults()
            .with("column", column)
            .with("colors", colors)
    };
    let on_bars: [(&dyn Series, Settings, &str); 9] = [
        (
            &achart_series::Line,
            achart_series::Line.settings().defaults(),
            "line",
        ),
        (
            &achart_series::Area,
            achart_series::Area.settings().defaults().with("base", 20.0),
            "area",
        ),
        (
            &achart_series::Baseline,
            achart_series::Baseline
                .settings()
                .defaults()
                .with("base", 20.0),
            "baseline",
        ),
        (&achart_series::Histogram, histogram("volume", "one"), "one"),
        (
            &achart_series::Histogram,
            histogram("volume", "by-sign"),
            "sign",
        ),
        (
            &achart_series::Histogram,
            histogram("volume", "by-bar"),
            "bar",
        ),
        (
            &achart_series::Histogram,
            histogram("close", "by-bar"),
            "close",
        ),
        (&Candles, Candles.settings().defaults(), "candles"),
        (&OhlcBars, OhlcBars.settings().defaults(), "OHLC bars"),
    ];
    for (series, settings, name) in on_bars {
        assert_reads_only_bound_columns(series, &settings, &[&bars], name);
    }
    for labels in [false, true] {
        let settings = Markers.settings().defaults().with("labels", labels);
        let inputs = [&events, &bars];
        assert_reads_only_bound_columns(&Markers, &settings, &inputs, "markers");
    }
    let settings = VolumeProfile.settings().defaults();
    let inputs = [&bars, &profile];
    assert_reads_only_bound_columns(&VolumeProfile, &settings, &inputs, "volume profile");
}

#[test]
fn markers_without_labels_draw_no_text() {
    let settings = Markers.settings().defaults();
    let drawn = Markers
        .draw(&settings, &[&events(), &three_bars()], &frame())
        .unwrap();
    assert!(
        !drawn
            .commands
            .iter()
            .any(|command| matches!(command, Command::Text { .. })),
        "the events have text, but labels are off: {drawn:?}"
    );
}

/// Asserts that `series` draws the same from only the columns it binds as from all of `inputs`.
fn assert_reads_only_bound_columns(
    series: &dyn Series,
    settings: &Settings,
    inputs: &[&Dataset],
    name: &str,
) {
    let bound = series.bind(settings).unwrap();
    assert_eq!(
        bound.inputs.len(),
        inputs.len(),
        "{name}: one schema per input"
    );
    let fed: Vec<Dataset> = inputs
        .iter()
        .zip(&bound.inputs)
        .map(|(&dataset, schema)| {
            assert_eq!(
                dataset.schema().satisfies(schema),
                Ok(()),
                "{name}: the full input fits its schema"
            );
            bound_only(dataset, schema)
        })
        .collect();
    let fed: Vec<&Dataset> = fed.iter().collect();
    let frame = frame();
    let full = series.draw(settings, inputs, &frame).unwrap();
    assert!(!full.commands.is_empty(), "{name} draws something");
    assert_eq!(
        series.draw(settings, &fed, &frame),
        Ok(full),
        "{name}: the bound columns are all it reads"
    );
}

#[test]
fn candles_and_ohlc_bars_apply_colour_overrides() {
    let (bars, frame) = (three_bars(), frame());
    let hex = Paint::Color(Color::rgb(0xaa, 0xbb, 0xcc));
    let oklch = Paint::Color(Color::parse("oklch(0.6 0.15 240)").unwrap());

    let candle_settings = Candles
        .settings()
        .defaults()
        .with("up_body", "#aabbcc")
        .with("up_border", "oklch(0.6 0.15 240)")
        .with("up_wick", "{color.series-1}")
        .with("down_body", "{color.series-2}")
        .with("down_border", "{color.series-3}")
        .with("down_wick", "{color.series-4}");
    let candle_style = CandleStyle {
        up: CandleColors {
            body: hex,
            border: oklch,
            wick: ColorToken::Series1.into(),
        },
        down: CandleColors {
            body: ColorToken::Series2.into(),
            border: ColorToken::Series3.into(),
            wick: ColorToken::Series4.into(),
        },
        ..CandleStyle::default()
    };
    assert_eq!(
        Candles
            .draw(&candle_settings, &[&bars], &frame)
            .map(|drawn| drawn.commands),
        candles(&bars, &frame.x, &frame.y, candle_style),
        "candles colours"
    );

    let ohlc_settings = OhlcBars
        .settings()
        .defaults()
        .with("up", "#aabbcc")
        .with("down", "{color.series-5}");
    assert_eq!(
        OhlcBars
            .draw(&ohlc_settings, &[&bars], &frame)
            .map(|drawn| drawn.commands),
        ohlc_bars(
            &bars,
            &frame.x,
            &frame.y,
            OhlcStyle {
                up: hex,
                down: ColorToken::Series5.into(),
                ..OhlcStyle::default()
            }
        ),
        "OHLC colours"
    );
}

#[test]
fn markers_and_profile_apply_colour_overrides() {
    let (bars, events, profile, frame) = (three_bars(), events(), profile(), frame());
    let hex = Paint::Color(Color::rgb(0xaa, 0xbb, 0xcc));
    let oklch = Paint::Color(Color::parse("oklch(0.6 0.15 240)").unwrap());

    let marker_settings = Markers
        .settings()
        .defaults()
        .with("labels", true)
        .with("above", "oklch(0.6 0.15 240)")
        .with("below", "{color.series-6}");
    assert_eq!(
        Markers
            .draw(&marker_settings, &[&events, &bars], &frame)
            .map(|drawn| drawn.commands),
        markers(
            &events,
            &bars,
            &frame.x,
            &frame.y,
            MarkerStyle {
                above: oklch,
                below: ColorToken::Series6.into(),
                ..MarkerStyle::default()
            }
        ),
        "marker colours"
    );

    let profile_settings = VolumeProfile.settings().defaults().with("color", "#aabbcc");
    let volume = LinearScale::new(Span::new(0.0, 100.0), Span::new(100.0, 75.0)).unwrap();
    assert_eq!(
        VolumeProfile
            .draw(&profile_settings, &[&bars, &profile], &frame)
            .map(|drawn| drawn.commands),
        volume_profile(
            &profile,
            &frame.y,
            &volume,
            ProfileStyle {
                color: hex,
                ..ProfileStyle::default()
            }
        ),
        "profile colour"
    );
}
