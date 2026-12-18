//! Tests of fitting an axis to what the series on it declared (ADR 0065, #316).

use super::{AxisFit, AxisScale, FitColumn, SeriesFit};
use crate::format::{Locale, NumberFormat};
use crate::frame::YScale;
use crate::panes::{AxisSide, YAxis};
use crate::scale::{LinearScale, Span};
use crate::viewport::{Viewport, YRange};
use achart_core::{AxisId, Column, ColumnValues, Dataset, Timestamp, Validity};
use alloc::borrow::ToOwned;
use alloc::vec;
use alloc::vec::Vec;

fn view(start: i64, end: i64) -> Viewport {
    Viewport::new(Timestamp(start), Timestamp(end)).unwrap()
}

/// Bars at `times` with `high` and `low` columns.
fn bars(times: &[i64], highs: &[f64], lows: &[f64]) -> Dataset {
    Dataset::new(
        vec![
            Column::new(
                "t",
                ColumnValues::Timestamp(times.iter().copied().map(Timestamp).collect()),
            ),
            Column::new("high", ColumnValues::F64(highs.to_vec())),
            Column::new("low", ColumnValues::F64(lows.to_vec())),
        ],
        Some("t"),
    )
    .unwrap()
}

/// Column `column` of input `input`.
fn column(input: usize, column: &str) -> FitColumn {
    FitColumn {
        input,
        column: column.to_owned(),
    }
}

/// Fits `columns` of input 0 and includes `include`.
fn fit(columns: &[&str], include: &[f64]) -> AxisFit {
    AxisFit {
        columns: columns.iter().map(|name| column(0, name)).collect(),
        include: include.to_vec(),
    }
}

/// What `fit` asks of a linear axis in `viewport`, with `inputs` as the series' datasets.
fn extent(fit: &AxisFit, inputs: &[Option<&Dataset>], viewport: &Viewport) -> Option<(f64, f64)> {
    SeriesFit { fit, inputs }.extent(viewport, AxisScale::Linear)
}

/// An axis that fits its series.
fn fitted() -> YAxis {
    YAxis {
        id: AxisId(1),
        side: AxisSide::Right,
        y: YRange::Auto,
        scale: AxisScale::Linear,
    }
}

fn log_axis() -> YAxis {
    YAxis {
        scale: AxisScale::Log,
        ..fitted()
    }
}

#[test]
fn a_series_fits_its_declared_columns_in_view() {
    let candles = bars(
        &[10, 20, 30, 40],
        &[500.0, 12.0, 14.0, 500.0],
        &[-500.0, 9.0, 11.0, -500.0],
    );
    let inputs = [Some(&candles)];
    let viewport = view(15, 30);
    // (fit, extent, case)
    let cases = [
        (
            fit(&["high", "low"], &[]),
            Some((9.0, 14.0)),
            "high and low",
        ),
        (fit(&["high"], &[]), Some((12.0, 14.0)), "the high alone"),
        (fit(&[], &[]), None, "nothing declared"),
        (
            fit(&["high", "close"], &[]),
            Some((12.0, 14.0)),
            "a column the input lacks is skipped",
        ),
        (
            fit(&["t"], &[]),
            None,
            "a column of times isn't a number to fit",
        ),
        (
            fit(&["high"], &[0.0]),
            Some((0.0, 14.0)),
            "an included value is fitted though it isn't in the rows",
        ),
        (
            fit(&["low"], &[f64::NAN, f64::INFINITY, 100.0]),
            Some((9.0, 100.0)),
            "included values that aren't finite are skipped",
        ),
        (
            fit(&[], &[0.0]),
            Some((0.0, 0.0)),
            "a series may fit included values alone",
        ),
    ];
    for (fit, expected, case) in cases {
        assert_eq!(extent(&fit, &inputs, &viewport), expected, "{case}");
    }
}

#[test]
fn a_series_counts_only_while_it_shows_something() {
    let candles = bars(&[10, 20], &[2.0, 3.0], &[1.0, 2.0]);
    let declared = fit(&["high"], &[0.0]);
    assert_eq!(
        extent(&declared, &[Some(&candles)], &view(100, 200)),
        None,
        "no main rows in view, so the included value doesn't count either"
    );
    assert_eq!(
        extent(&declared, &[None], &view(0, 30)),
        None,
        "an input with no dataset"
    );
    assert_eq!(
        extent(&declared, &[Some(&candles), None], &view(0, 30)),
        None,
        "a series isn't drawn until every input has a dataset"
    );
    let empty = bars(&[], &[], &[]);
    assert_eq!(
        extent(&declared, &[Some(&candles), Some(&empty)], &view(0, 30)),
        None,
        "nor until every input has rows"
    );
    assert_eq!(
        extent(&declared, &[], &view(0, 30)),
        None,
        "no inputs at all"
    );
}

#[test]
fn each_column_is_read_over_its_own_inputs_rows() {
    let main = bars(&[10, 20, 30], &[1.0, 2.0, 3.0], &[1.0, 2.0, 3.0]);
    // A second input on other times, such as an average on a higher timeframe.
    let other = bars(&[5, 25, 45], &[-50.0, 7.0, 90.0], &[-50.0, 7.0, 90.0]);
    let declared = AxisFit {
        columns: vec![column(0, "high"), column(1, "low"), column(2, "low")],
        include: Vec::new(),
    };
    assert_eq!(
        extent(&declared, &[Some(&main), Some(&other)], &view(15, 30)),
        Some((2.0, 7.0)),
        "the other input's rows in view are those near 25, and input 2 doesn't exist"
    );
}

#[test]
fn an_input_not_keyed_by_time_is_read_whole() {
    let main = bars(&[10, 20], &[5.0, 6.0], &[4.0, 5.0]);
    let profile = Dataset::new(
        vec![
            Column::new("price", ColumnValues::F64(vec![1.0, 2.0, 30.0])),
            Column::new("volume", ColumnValues::I64(vec![7, 8, 9])),
        ],
        Some("price"),
    )
    .unwrap();
    let declared = AxisFit {
        columns: vec![column(1, "price")],
        include: Vec::new(),
    };
    assert_eq!(
        extent(&declared, &[Some(&main), Some(&profile)], &view(15, 30)),
        Some((1.0, 30.0)),
        "every price of the profile"
    );
    let volume = AxisFit {
        columns: vec![column(1, "volume")],
        include: Vec::new(),
    };
    assert_eq!(
        extent(&volume, &[Some(&main), Some(&profile)], &view(15, 30)),
        Some((7.0, 9.0)),
        "integers are fitted as numbers"
    );
}

fn sliced_validity_dataset() -> Dataset {
    let validity = Validity::from_bools([true, false, true, false, true, true, true]);
    Dataset::new(
        vec![
            Column::new(
                "t",
                ColumnValues::Timestamp([1, 2, 3, 4, 5, 6, 7].map(Timestamp).to_vec()),
            ),
            Column::with_validity(
                "high",
                ColumnValues::F64(vec![
                    999.0,
                    1000.0,
                    2.0,
                    -500.0,
                    f64::INFINITY,
                    0.0,
                    f64::NEG_INFINITY,
                ]),
                validity.clone(),
            ),
            Column::new(
                "low",
                ColumnValues::F64(vec![
                    999.0,
                    1.0,
                    f64::NAN,
                    0.0,
                    f64::INFINITY,
                    1.5,
                    f64::NEG_INFINITY,
                ]),
            ),
            Column::with_validity(
                "vol",
                ColumnValues::I64(vec![999, 500, -10, 800, 4, 0, 0]),
                validity,
            ),
        ],
        Some("t"),
    )
    .unwrap()
}

#[test]
fn missing_values_are_skipped() {
    let dataset = sliced_validity_dataset();
    // Start at row 1 (`t >= 2`) so validity offset indexing `start + offset` is exercised.
    let sub = view(2, 7);
    let inputs = [Some(&dataset)];
    let check = |cols: &[&str], scale, expected, msg: &str| {
        let declared = fit(cols, &[]);
        let got = SeriesFit {
            fit: &declared,
            inputs: &inputs,
        }
        .extent(&sub, scale);
        assert_eq!(got, expected, "{msg}");
    };
    check(
        &["high", "low"],
        AxisScale::Linear,
        Some((0.0, 2.0)),
        "linear skips missing, NaN and infinity",
    );
    check(
        &["high"],
        AxisScale::Log,
        Some((2.0, 2.0)),
        "log with validity skips missing, infinity and zero",
    );
    check(
        &["high", "low"],
        AxisScale::Log,
        Some((1.0, 2.0)),
        "log skips missing, zero, NaN and infinity",
    );
    check(
        &["vol"],
        AxisScale::Linear,
        Some((-10.0, 4.0)),
        "linear i64 with validity skips missing rows",
    );
    check(
        &["vol"],
        AxisScale::Log,
        Some((4.0, 4.0)),
        "log i64 with validity skips missing and non-positive rows",
    );
}

#[test]
fn an_axis_fits_every_series_on_it() {
    let price = bars(
        &[10, 20, 30, 40],
        &[500.0, 12.0, 14.0, 500.0],
        &[-500.0, 9.0, 11.0, -500.0],
    );
    let average = bars(
        &[15, 25, 45],
        &[-8.0, f64::NAN, 900.0],
        &[-8.0, f64::NAN, 900.0],
    );
    let candles_fit = fit(&["high", "low"], &[]);
    let line_fit = fit(&["low"], &[]);
    let price_inputs = [Some(&price)];
    let average_inputs = [Some(&average)];
    let candles = SeriesFit {
        fit: &candles_fit,
        inputs: &price_inputs,
    };
    let line = SeriesFit {
        fit: &line_fit,
        inputs: &average_inputs,
    };
    let viewport = view(15, 30);
    // (series, span, case)
    let cases = [
        (
            vec![candles, line],
            Some(Span::new(-8.0, 14.0)),
            "both, each by its own times",
        ),
        (
            vec![line, candles],
            Some(Span::new(-8.0, 14.0)),
            "in either order",
        ),
        (
            vec![candles],
            Some(Span::new(9.0, 14.0)),
            "the candles alone",
        ),
        (
            vec![line],
            Some(Span::new(-8.0 - 0.08, -8.0 + 0.08)),
            "one value is widened",
        ),
        (vec![], None, "no series"),
    ];
    for (series, expected, case) in cases {
        assert_eq!(fitted().y_span(&viewport, &series), expected, "{case}");
    }
    assert_eq!(
        fitted().y_span(&view(100, 200), &[candles, line]),
        None,
        "nothing visible"
    );
}

#[test]
fn a_fixed_axis_ignores_its_series() {
    let price = bars(&[10, 20], &[5.0, 6.0], &[4.0, 5.0]);
    let declared = fit(&["high", "low"], &[]);
    let inputs = [Some(&price)];
    let candles = SeriesFit {
        fit: &declared,
        inputs: &inputs,
    };
    let fixed = YAxis {
        y: YRange::Fixed(Span::new(0.0, 100.0)),
        ..fitted()
    };
    assert_eq!(
        fixed.y_span(&view(0, 30), &[candles]),
        Some(Span::new(0.0, 100.0)),
        "linear"
    );
    assert_eq!(
        YAxis {
            scale: AxisScale::Log,
            ..fixed
        }
        .y_span(&view(0, 30), &[candles]),
        Some(Span::new(0.0, 100.0)),
        "log: a fixed range is the user's, so the app checks it when it builds the scale"
    );
}

/// What a series with `highs` and `lows` in view and `include` asks of a linear axis and of a
/// log one.
fn linear_and_log(highs: &[f64], lows: &[f64], include: &[f64]) -> [Option<(f64, f64)>; 2] {
    let dataset = bars(&[10, 20], highs, lows);
    let declared = fit(&["high", "low"], include);
    let inputs = [Some(&dataset)];
    let series = SeriesFit {
        fit: &declared,
        inputs: &inputs,
    };
    [AxisScale::Linear, AxisScale::Log].map(|scale| series.extent(&view(0, 100), scale))
}

#[test]
fn a_log_axis_fits_only_values_above_zero() {
    assert_eq!(
        linear_and_log(&[5.0, 8.0], &[0.0, 2.0], &[]),
        [Some((0.0, 8.0)), Some((2.0, 8.0))],
        "a column with a zero"
    );
    assert_eq!(
        linear_and_log(&[3.0, 8.0], &[-4.0, -0.0], &[]),
        [Some((-4.0, 8.0)), Some((3.0, 8.0))],
        "a negative column beside a positive one"
    );
    assert_eq!(
        linear_and_log(&[3.0, 8.0], &[1.5, 2.0], &[0.0]),
        [Some((0.0, 8.0)), Some((1.5, 8.0))],
        "a histogram's base of 0 isn't included"
    );
    assert_eq!(
        linear_and_log(&[3.0, 8.0], &[1.5, 2.0], &[0.5]),
        [Some((0.5, 8.0)), Some((0.5, 8.0))],
        "an included value above zero is"
    );
    assert_eq!(
        linear_and_log(&[0.0, -1.0], &[-2.0, -3.0], &[0.0]),
        [Some((-3.0, 0.0)), None],
        "nothing above zero"
    );
    assert_eq!(
        linear_and_log(&[f64::MIN_POSITIVE, -1.0], &[-2.0, -3.0], &[]),
        [
            Some((-3.0, f64::MIN_POSITIVE)),
            Some((f64::MIN_POSITIVE, f64::MIN_POSITIVE))
        ],
        "the smallest value above zero"
    );
}

#[test]
fn a_log_axis_with_nothing_above_zero_is_an_empty_axis() {
    let viewport = view(0, 100);
    let volume = bars(&[10, 20], &[0.0, 0.0], &[0.0, 0.0]);
    let histogram_fit = fit(&["high"], &[0.0]);
    let inputs = [Some(&volume)];
    let histogram = SeriesFit {
        fit: &histogram_fit,
        inputs: &inputs,
    };
    assert_eq!(
        log_axis().y_span(&viewport, &[histogram]),
        log_axis().y_span(&viewport, &[]),
        "a histogram of zeros fits as no series at all"
    );
    assert_eq!(
        log_axis().y_span(&viewport, &[histogram]),
        None,
        "which has no span"
    );
    assert_eq!(
        fitted().y_span(&viewport, &[histogram]),
        Some(Span::new(-1.0, 1.0)),
        "a linear axis widens the zeros"
    );

    let price = bars(&[10, 20], &[0.5, 0.5], &[0.5, 0.5]);
    let price_fit = fit(&["high"], &[]);
    let price_inputs = [Some(&price)];
    let line = SeriesFit {
        fit: &price_fit,
        inputs: &price_inputs,
    };
    assert_eq!(
        log_axis().y_span(&viewport, &[histogram, line]),
        Some(Span::new(0.495, 0.505)),
        "the zeros beside a positive line leave the line's span, widened and above zero"
    );
}

#[test]
fn an_axis_scale_follows_its_kind() {
    let viewport = view(0, 100);
    let price = bars(&[10, 20], &[2000.0, 40.0], &[-5.0, 2.0]);
    let declared = fit(&["high", "low"], &[]);
    let inputs = [Some(&price)];
    let candles = SeriesFit {
        fit: &declared,
        inputs: &inputs,
    };
    let pixels = Span::new(300.0, 0.0);
    let Some(YScale::Log(log)) = log_axis().y_scale(&viewport, &[candles], pixels) else {
        panic!("a log axis has a log scale");
    };
    assert_eq!(
        log.domain(),
        Span::new(2.0, 2000.0),
        "the values above zero"
    );
    assert_eq!(log.pixels(), pixels, "onto the pixels");
    assert_eq!(
        fitted().y_scale(&viewport, &[candles], pixels),
        Some(YScale::Linear(
            LinearScale::new(Span::new(-5.0, 2000.0), pixels).unwrap()
        )),
        "a linear axis has a linear scale over every value"
    );
}

#[test]
fn an_axis_that_cant_be_scaled_has_no_scale() {
    let viewport = view(0, 100);
    let price = bars(&[10, 20], &[2000.0, 40.0], &[-5.0, 2.0]);
    let declared = fit(&["high", "low"], &[]);
    let inputs = [Some(&price)];
    let candles = SeriesFit {
        fit: &declared,
        inputs: &inputs,
    };
    let pixels = Span::new(300.0, 0.0);
    let zeros = bars(&[10, 20], &[0.0, -1.0], &[0.0, -2.0]);
    let zero_inputs = [Some(&zeros)];
    let flat = SeriesFit {
        fit: &declared,
        inputs: &zero_inputs,
    };
    assert_eq!(
        log_axis().y_scale(&viewport, &[flat], pixels),
        None,
        "a log axis with nothing above zero has no scale"
    );

    let from_zero = YAxis {
        y: YRange::Fixed(Span::new(0.0, 100.0)),
        ..log_axis()
    };
    assert_eq!(
        from_zero.y_scale(&viewport, &[candles], pixels),
        None,
        "a fixed log range that starts at zero can't be scaled"
    );
    assert_eq!(
        YAxis {
            scale: AxisScale::Linear,
            ..from_zero
        }
        .y_scale(&viewport, &[candles], pixels),
        Some(YScale::Linear(
            LinearScale::new(Span::new(0.0, 100.0), pixels).unwrap()
        )),
        "a linear one can"
    );
    let overflowing = YAxis {
        y: YRange::Fixed(Span::new(-f64::MAX, f64::MAX)),
        ..fitted()
    };
    assert_eq!(
        overflowing.y_scale(&viewport, &[candles], pixels),
        None,
        "a span whose distance overflows can't be scaled either"
    );
}

/// The values of the ticks a log axis fitted to `low` and `high` gives with room for `target`.
fn log_ticks(low: f64, high: f64, target: usize) -> Vec<f64> {
    let price = bars(&[10, 20], &[high, high], &[low, low]);
    let declared = fit(&["high", "low"], &[]);
    let inputs = [Some(&price)];
    let line = SeriesFit {
        fit: &declared,
        inputs: &inputs,
    };
    let scale = log_axis()
        .y_scale(&view(0, 100), &[line], Span::new(300.0, 0.0))
        .unwrap();
    let ticks = scale.ticks(target, &Locale::default(), &NumberFormat::default());
    ticks.iter().map(|tick| tick.value).collect()
}

#[test]
fn a_log_axis_ticks_at_round_values() {
    assert_eq!(
        log_ticks(3.0, 700.0, 8),
        [5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0],
        "1, 2 and 5 in each decade"
    );
    assert_eq!(
        log_ticks(0.0015, 0.8, 8),
        [0.002, 0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5],
        "below 1"
    );
    assert_eq!(
        log_ticks(1e-6, 1e12, 7),
        [1e-6, 1e-3, 1.0, 1e3, 1e6, 1e9, 1e12],
        "a huge range takes every third power of ten"
    );
    assert_eq!(
        log_ticks(120.0, 180.0, 4),
        [120.0, 140.0, 160.0, 180.0],
        "under a factor of ten, steps as a linear axis's"
    );
    assert_eq!(
        log_ticks(1.0, 1e300, 5).len(),
        5,
        "301 powers of ten, every 61st"
    );
}
