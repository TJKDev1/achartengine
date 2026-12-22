//! Tests of the line, area, baseline and histogram as [`Series`]: their settings, what they
//! bind, and that they draw what their functions draw, with hit shapes naming rows.

use achart_abi::settings_schema::check_static;
use achart_core::settings::Settings;
use achart_core::{ColumnSpec, ColumnType, Dataset, Schema, SchemaMismatch, Timestamp};
use achart_draw::theme::{ColorToken, DashToken};
use achart_draw::{Color, Dash, Paint, Point, Rect, Stroke};
use achart_view::{
    AxisFit, FitColumn, Frame, Session, SessionScale, Sessions, Shape, Span, XScale, YScale,
};
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

use crate::test_support::{bars, closes, price_scale, time_scale};
use crate::{
    Area, AreaStyle, Baseline, BaselineStyle, Bound, Drawn, Histogram, HistogramColors,
    HistogramStyle, LegendValue, Line, RowShape, Series, SeriesError, Unfit, area, baseline,
    histogram, line,
};

/// Times 0 to 10 across 100 pixels and prices 0 to 100 across 100 pixels, so the row at time `t`
/// is at x `10 t` and a price `p` at y `100 - p`.
fn frame() -> Frame {
    Frame {
        x: time_scale(0, 10, 0.0, 100.0),
        y: YScale::Linear(price_scale()),
    }
}

fn schema(columns: &[&str]) -> Schema {
    Schema {
        columns: columns
            .iter()
            .map(|&name| ColumnSpec::new(name, ColumnType::F64))
            .collect(),
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

fn fit(columns: &[&str], include: &[f64]) -> AxisFit {
    AxisFit {
        columns: columns
            .iter()
            .map(|&column| FitColumn {
                input: 0,
                column: column.into(),
            })
            .collect(),
        include: include.to_vec(),
    }
}

fn legend(column: &str, paint: Paint) -> Vec<LegendValue> {
    vec![LegendValue {
        input: 0,
        column: column.into(),
        label: column.into(),
        paint,
    }]
}

#[test]
fn the_main_value_is_the_close_or_else_the_first() {
    let bound_showing = |columns: &[&str]| Bound {
        legend: columns
            .iter()
            .flat_map(|column| legend(column, ColorToken::Neutral.into()))
            .collect(),
        ..Bound::default()
    };
    for (columns, expected, case) in [
        (&["open", "high", "low", "close"][..], Some("close"), "bars"),
        (&["macd", "signal"], Some("macd"), "no close"),
        (&[], None, "an empty legend"),
    ] {
        let bound = bound_showing(columns);
        let main = bound.main_value().map(|value| value.column.as_str());
        assert_eq!(main, expected, "{case}");
    }
}

fn segment(row: usize, from: (f32, f32), to: (f32, f32)) -> RowShape {
    RowShape {
        row,
        shape: Shape::Segment([Point::new(from.0, from.1), Point::new(to.0, to.1)]),
    }
}

#[test]
fn every_schema_keeps_the_rules_a_plugins_schema_keeps() {
    let series: [(&dyn Series, &str); 4] = [
        (&Line, "line"),
        (&Area, "area"),
        (&Baseline, "baseline"),
        (&Histogram, "histogram"),
    ];
    for (series, name) in series {
        assert_eq!(check_static(&series.settings()), Ok(()), "{name}");
    }
    assert_eq!(
        Histogram.settings().defaults(),
        Settings::new()
            .with("column", "volume")
            .with("base", 0.0)
            .with("bar_fraction", 0.7)
            .with("colors", "one")
            .with("color", "{color.neutral}")
            .with("above", "{color.up}")
            .with("below", "{color.down}")
            .with("up", "{color.volume-up}")
            .with("down", "{color.volume-down}"),
        "the histogram's defaults"
    );
    assert_eq!(
        Area.settings().defaults(),
        Settings::new()
            .with("column", "close")
            .with("base", 0.0)
            .with("color", "{color.line}")
            .with("line_style", "{dash.series-1}")
            .with("fill", "{color.area-fill}"),
        "the area's defaults"
    );
    assert_eq!(
        Line.settings().defaults(),
        Settings::new()
            .with("column", "close")
            .with("color", "{color.line}")
            .with("line_style", "{dash.series-1}"),
        "the line's defaults"
    );
    assert_eq!(
        Baseline.settings().defaults(),
        Settings::new()
            .with("column", "close")
            .with("base", 0.0)
            .with("color", "{color.neutral}")
            .with("line_style", "solid")
            .with("above", "{color.up-fill}")
            .with("below", "{color.down-fill}"),
        "the baseline's defaults"
    );
}

#[test]
fn line_series_bind_their_column() {
    let bound = |columns: &[&str], include: &[f64], paint: Paint| Bound {
        inputs: vec![schema(columns)],
        fit: fit(&["sma"], include),
        legend: legend("sma", paint),
    };
    let line_paint = ColorToken::Line.into();
    assert_eq!(
        Line.bind(&Line.settings().defaults().with("column", "sma")),
        Ok(bound(&["sma"], &[], line_paint)),
        "line"
    );
    assert_eq!(
        Area.bind(
            &Area
                .settings()
                .defaults()
                .with("column", "sma")
                .with("base", 50.0)
        ),
        Ok(bound(&["sma"], &[50.0], line_paint)),
        "area"
    );
    assert_eq!(
        Baseline.bind(
            &Baseline
                .settings()
                .defaults()
                .with("column", "sma")
                .with("base", 50.0)
        ),
        Ok(bound(&["sma"], &[50.0], ColorToken::Neutral.into())),
        "baseline"
    );
}

#[test]
fn a_histogram_binds_what_its_colours_need() {
    let settings = |column: &str, colors: &str| {
        Histogram
            .settings()
            .defaults()
            .with("column", column)
            .with("base", 5.0)
            .with("colors", colors)
    };
    let cases = [
        ("close", "one", &["close"][..], ColorToken::Neutral),
        ("close", "by-sign", &["close"][..], ColorToken::Up),
        (
            "volume",
            "by-bar",
            &["volume", "open", "close"][..],
            ColorToken::VolumeUp,
        ),
        (
            "close",
            "by-bar",
            &["close", "open"][..],
            ColorToken::VolumeUp,
        ),
    ];
    for (column, colors, columns, paint) in cases {
        assert_eq!(
            Histogram.bind(&settings(column, colors)),
            Ok(Bound {
                inputs: vec![schema(columns)],
                fit: fit(&[column], &[5.0]),
                legend: legend(column, paint.into()),
            }),
            "{column} {colors}: each column once"
        );
    }
}

#[test]
fn series_draw_what_their_functions_draw() {
    let data = closes(&[10.0, 30.0, 20.0, 40.0]);
    let frame = frame();
    let (x, y) = (&frame.x, &frame.y);
    let commands = |drawn: Result<Drawn, SeriesError>| drawn.map(|drawn| drawn.commands);
    assert_eq!(
        commands(Line.draw(&Line.settings().defaults(), &[&data], &frame)),
        line(&data, "close", x, y, Line::STROKE),
        "line"
    );
    let area_style = AreaStyle {
        base: 25.0,
        ..AreaStyle::default()
    };
    assert_eq!(
        commands(Area.draw(
            &Area.settings().defaults().with("base", 25.0),
            &[&data],
            &frame
        )),
        area(&data, "close", x, y, area_style),
        "area"
    );
    let baseline_style = BaselineStyle {
        base: 25.0,
        ..BaselineStyle::default()
    };
    assert_eq!(
        commands(Baseline.draw(
            &Baseline.settings().defaults().with("base", 25.0),
            &[&data],
            &frame
        )),
        baseline(&data, "close", x, y, baseline_style),
        "baseline"
    );
    let by_bar = Histogram
        .settings()
        .defaults()
        .with("column", "close")
        .with("base", 25.0)
        .with("bar_fraction", 0.5)
        .with("colors", "by-bar");
    let histogram_style = HistogramStyle {
        colors: HistogramColors::ByBar {
            up: ColorToken::VolumeUp.into(),
            down: ColorToken::VolumeDown.into(),
        },
        bar_fraction: 0.5,
        base: 25.0,
    };
    assert_eq!(
        commands(Histogram.draw(&by_bar, &[&data], &frame)),
        histogram(&data, "close", x, y, histogram_style),
        "histogram"
    );
}

#[test]
fn line_applies_colour_and_line_style_overrides() {
    let data = closes(&[10.0, 30.0, 20.0, 40.0]);
    let frame = frame();
    let hex = Paint::Color(Color::rgb(0x11, 0x22, 0x33));
    let settings = Line
        .settings()
        .defaults()
        .with("color", "#112233")
        .with("line_style", "dashed");
    assert_eq!(
        Line.bind(&settings).unwrap().legend,
        legend("close", hex),
        "line legend uses colour setting"
    );
    assert_eq!(
        Line.draw(&settings, &[&data], &frame)
            .map(|drawn| drawn.commands),
        line(
            &data,
            "close",
            &frame.x,
            &frame.y,
            Stroke {
                color: hex,
                dash: Dash::DASHED,
                ..Line::STROKE
            }
        ),
        "line style override"
    );
}

#[test]
fn area_applies_colour_and_line_style_overrides() {
    let data = closes(&[10.0, 30.0, 20.0, 40.0]);
    let frame = frame();
    let oklch = Paint::Color(Color::parse("oklch(0.6 0.15 240)").unwrap());
    let settings = Area
        .settings()
        .defaults()
        .with("color", "{color.series-2}")
        .with("line_style", "{dash.series-2}")
        .with("fill", "oklch(0.6 0.15 240)");
    assert_eq!(
        Area.bind(&settings).unwrap().legend,
        legend("close", ColorToken::Series2.into()),
        "area legend uses colour setting"
    );
    assert_eq!(
        Area.draw(&settings, &[&data], &frame)
            .map(|drawn| drawn.commands),
        area(
            &data,
            "close",
            &frame.x,
            &frame.y,
            AreaStyle {
                line: Stroke {
                    color: ColorToken::Series2.into(),
                    dash: DashToken::Series2.into(),
                    ..AreaStyle::default().line
                },
                fill: oklch,
                base: 0.0,
            }
        ),
        "area style override"
    );
}

#[test]
fn baseline_applies_colour_and_line_style_overrides() {
    let data = closes(&[10.0, 30.0, 20.0, 40.0]);
    let frame = frame();
    let hex = Paint::Color(Color::rgb(0x11, 0x22, 0x33));
    let settings = Baseline
        .settings()
        .defaults()
        .with("base", 25.0)
        .with("color", "#112233")
        .with("line_style", "dotted")
        .with("above", "{color.series-3}")
        .with("below", "{color.series-4}");
    assert_eq!(
        Baseline.bind(&settings).unwrap().legend,
        legend("close", hex),
        "baseline legend uses colour setting"
    );
    assert_eq!(
        Baseline
            .draw(&settings, &[&data], &frame)
            .map(|drawn| drawn.commands),
        baseline(
            &data,
            "close",
            &frame.x,
            &frame.y,
            BaselineStyle {
                base: 25.0,
                above: ColorToken::Series3.into(),
                below: ColorToken::Series4.into(),
                line: Stroke {
                    color: hex,
                    dash: Dash::DOTTED,
                    ..BaselineStyle::default().line
                },
            }
        ),
        "baseline style override"
    );
}

#[test]
fn histogram_applies_colour_overrides_in_every_mode() {
    let data = closes(&[10.0, 30.0, 20.0, 40.0]);
    let frame = frame();
    let hex = Paint::Color(Color::rgb(0x11, 0x22, 0x33));
    let base = Histogram
        .settings()
        .defaults()
        .with("column", "close")
        .with("base", 25.0);
    let cases = [
        (
            base.clone().with("colors", "one").with("color", "#112233"),
            HistogramColors::One(hex),
            hex,
            "one",
        ),
        (
            base.clone()
                .with("colors", "by-sign")
                .with("above", "#112233")
                .with("below", "{color.series-5}"),
            HistogramColors::BySign {
                above: hex,
                below: ColorToken::Series5.into(),
            },
            hex,
            "by-sign",
        ),
        (
            base.with("colors", "by-bar")
                .with("up", "{color.series-6}")
                .with("down", "#112233"),
            HistogramColors::ByBar {
                up: ColorToken::Series6.into(),
                down: hex,
            },
            ColorToken::Series6.into(),
            "by-bar",
        ),
    ];
    for (settings, colors, legend_paint, case) in cases {
        let style = HistogramStyle {
            colors,
            bar_fraction: 0.7,
            base: 25.0,
        };
        assert_eq!(
            Histogram.bind(&settings).unwrap().legend,
            legend("close", legend_paint),
            "histogram legend: {case}"
        );
        let drawn = Histogram.draw(&settings, &[&data], &frame);
        assert_eq!(
            drawn.map(|d| d.commands),
            histogram(&data, "close", &frame.x, &frame.y, style),
            "histogram draw: {case}"
        );
    }
}

#[test]
fn a_histogram_colours_by_its_setting() {
    let data = closes(&[10.0, 30.0]);
    let settings = |colors: &str| {
        Histogram
            .settings()
            .defaults()
            .with("column", "close")
            .with("base", 20.0)
            .with("colors", colors)
    };
    let cases = [
        ("one", HistogramColors::One(ColorToken::Neutral.into())),
        (
            "by-sign",
            HistogramColors::BySign {
                above: ColorToken::Up.into(),
                below: ColorToken::Down.into(),
            },
        ),
        (
            "something else",
            HistogramColors::One(ColorToken::Neutral.into()),
        ),
    ];
    let frame = frame();
    for (colors, expected) in cases {
        let style = HistogramStyle {
            colors: expected,
            bar_fraction: 0.7,
            base: 20.0,
        };
        assert_eq!(
            Histogram
                .draw(&settings(colors), &[&data], &frame)
                .map(|drawn| drawn.commands),
            histogram(&data, "close", &frame.x, &frame.y, style),
            "{colors}"
        );
    }
}

#[test]
fn each_segment_of_a_line_names_the_row_it_runs_to() {
    let data = closes(&[10.0, 30.0, f64::NAN, 20.0, 40.0]);
    let expected = vec![
        segment(1, (10.0, 90.0), (20.0, 70.0)),
        segment(4, (40.0, 80.0), (50.0, 60.0)),
    ];
    let series: [(&dyn Series, &str); 3] =
        [(&Line, "line"), (&Area, "area"), (&Baseline, "baseline")];
    for (series, name) in series {
        let drawn = series
            .draw(&series.settings().defaults(), &[&data], &frame())
            .unwrap();
        assert_eq!(drawn.shapes, expected, "{name}: the gap at row 2 breaks it");
    }
}

#[test]
fn each_histogram_bar_names_its_row() {
    let data = closes(&[10.0, 30.0]);
    let settings = Histogram.settings().defaults().with("column", "close");
    let drawn = Histogram.draw(&settings, &[&data], &frame()).unwrap();
    // Bars 10 pixels apart fill 7 of them, from the base of 0 at y 100.
    let bar = |row: usize, x: f32, top: f32| RowShape {
        row,
        shape: Shape::Rect(Rect {
            x: x - 3.5,
            y: top,
            width: 7.0,
            height: 100.0 - top,
        }),
    };
    assert_eq!(drawn.shapes, [bar(0, 10.0, 90.0), bar(1, 20.0, 70.0)]);
}

#[test]
fn a_missing_input_or_setting_is_an_error() {
    let data = closes(&[1.0]);
    let series: [(&dyn Series, &str); 4] = [
        (&Line, "line"),
        (&Area, "area"),
        (&Baseline, "baseline"),
        (&Histogram, "histogram"),
    ];
    for (series, name) in series {
        assert_eq!(
            series.draw(&series.settings().defaults(), &[], &frame()),
            Err(SeriesError::MissingInput(0)),
            "{name} with no input"
        );
        let missing = series.draw(&Settings::new(), &[&data], &frame());
        assert!(
            matches!(missing, Err(SeriesError::Setting(_))),
            "{name} with no settings: {missing:?}"
        );
        assert!(
            matches!(series.bind(&Settings::new()), Err(SeriesError::Setting(_))),
            "{name} binds nothing without settings"
        );
    }
}

/// Bars at the times 0 to 9, open 0 to 5 and 10 to 15, so the closed time between sessions is
/// left out.
fn session_frame(sessions: Sessions) -> Frame {
    let x = SessionScale::new(sessions, Timestamp(0), Timestamp(15), Span::new(0.0, 100.0));
    Frame {
        x: XScale::Session(x.unwrap()),
        y: YScale::Linear(price_scale()),
    }
}

#[test]
fn a_line_on_a_session_time_frame_leaves_out_closed_time() {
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
    // Rows at times 1, 2 and 3, then 11: 10 open nanoseconds across 100 pixels.
    let data = bars(&[
        (1, [10.0; 4]),
        (2, [20.0; 4]),
        (3, [30.0; 4]),
        (11, [40.0; 4]),
    ]);
    let settings = Line.settings().defaults();
    let drawn = Line
        .draw(&settings, &[&data], &session_frame(sessions))
        .unwrap();
    assert_eq!(
        drawn.shapes,
        [
            segment(1, (10.0, 90.0), (20.0, 80.0)),
            segment(2, (20.0, 80.0), (30.0, 70.0)),
            segment(3, (30.0, 70.0), (60.0, 60.0)),
        ],
        "time 11 is a nanosecond into the second session, at session time 6"
    );
}

#[test]
fn a_session_time_frame_without_sessions_draws_as_a_time_frame() {
    let data = closes(&[10.0, 30.0, 20.0]);
    let settings = Line.settings().defaults();
    let on_time = Frame {
        x: time_scale(0, 15, 0.0, 100.0),
        y: YScale::Linear(price_scale()),
    };
    assert_eq!(
        Line.draw(
            &settings,
            &[&data],
            &session_frame(Sessions::new(Vec::new()).unwrap())
        ),
        Line.draw(&settings, &[&data], &on_time),
    );
}

#[test]
fn a_missing_main_input_dataset_names_its_column() {
    let data = Dataset::new(Vec::new(), None).unwrap();
    assert_eq!(
        Line.draw(&Line.settings().defaults(), &[&data], &frame()),
        Err(SeriesError::NoTimeKey)
    );
}

#[test]
fn a_bound_checks_the_outputs_bound_to_it() {
    let Ok(bound) = Line.bind(&Line.settings().defaults().with("column", "sma")) else {
        panic!("the line binds a column");
    };
    let mut bars = schema(&["open", "close", "sma"]);
    assert_eq!(
        bound.check(&[bars.clone()]),
        Ok(()),
        "extra columns are fine"
    );
    assert_eq!(
        bound.check(&[]),
        Err(Unfit::Inputs {
            reads: 1,
            outputs: 0
        }),
        "no outputs"
    );
    assert_eq!(
        bound.check(&[bars.clone(), bars.clone()]),
        Err(Unfit::Inputs {
            reads: 1,
            outputs: 2
        }),
        "two outputs"
    );
    let missing = Unfit::Input {
        input: 0,
        mismatch: SchemaMismatch::MissingColumn {
            column: "sma".into(),
        },
    };
    assert_eq!(
        bound.check(&[schema(&["close"])]),
        Err(missing.clone()),
        "no sma"
    );
    assert_eq!(
        missing.to_string(),
        "the output bound to input 0 has no column named `sma`"
    );
    bars.key = None;
    assert!(
        matches!(
            bound.check(&[bars]),
            Err(Unfit::Input {
                input: 0,
                mismatch: SchemaMismatch::MissingKey { .. }
            })
        ),
        "no time key"
    );
}

#[test]
fn unfit_counts_its_inputs_and_outputs_in_words() {
    assert_eq!(
        Unfit::Inputs {
            reads: 2,
            outputs: 1
        }
        .to_string(),
        "the series reads 2 inputs, but 1 output is bound to it"
    );
    assert_eq!(
        Unfit::Inputs {
            reads: 1,
            outputs: 2
        }
        .to_string(),
        "the series reads 1 input, but 2 outputs are bound to it"
    );
}

#[test]
fn a_series_with_two_inputs_checks_the_second_too() {
    let bound = Bound {
        inputs: vec![schema(&["close"]), schema(&["volume"])],
        ..Bound::default()
    };
    assert_eq!(
        bound.check(&[schema(&["close"]), schema(&["close"])]),
        Err(Unfit::Input {
            input: 1,
            mismatch: SchemaMismatch::MissingColumn {
                column: "volume".into()
            }
        })
    );
}
