//! Tests of fitting an axis to what the series on it declared (ADR 0065, #316).

use super::{AxisFit, AxisScale, FitColumn, SeriesFit};
use crate::format::{Locale, NumberFormat};
use crate::frame::YScale;
use crate::panes::{AxisMargins, AxisSide, YAxis};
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
        margins: AxisMargins::default(),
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

fn reference_extent(
    dataset: &Dataset,
    columns: &[&str],
    include: &[f64],
    viewport: &Viewport,
    scale: AxisScale,
) -> Option<(f64, f64)> {
    let ColumnValues::Timestamp(times) = &dataset.key()?.values else {
        return None;
    };
    let rows = viewport.visible_rows(times);
    if rows.is_empty() {
        return None;
    }
    let floor = match scale {
        AxisScale::Linear => f64::NEG_INFINITY,
        AxisScale::Log => 0.0,
    };
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    let mut include_value = |value: f64| {
        if value > floor && value < f64::INFINITY {
            if value < lo {
                lo = value;
            }
            if value > hi {
                hi = value;
            }
        }
    };
    for &name in columns {
        let Some(column) = dataset.column(name) else {
            continue;
        };
        if let ColumnValues::F64(values) = &column.values {
            for row in rows.clone() {
                if column.is_valid(row) {
                    include_value(values[row]);
                }
            }
        }
    }
    for &value in include {
        include_value(value);
    }
    (lo <= hi).then_some((lo, hi))
}

fn assert_extent_bits_eq(actual: Option<(f64, f64)>, expected: Option<(f64, f64)>, context: &str) {
    assert_eq!(actual, expected, "{context}");
    assert_eq!(
        actual.map(|(lo, hi)| (lo.to_bits(), hi.to_bits())),
        expected.map(|(lo, hi)| (lo.to_bits(), hi.to_bits())),
        "{context}: f64 bit-exact extent"
    );
}

fn build_fit_dataset(values: &[f64], missing: &[usize]) -> Dataset {
    let times: Vec<Timestamp> = (0..values.len())
        .map(|i| Timestamp(i64::try_from(i * 10).unwrap()))
        .collect();
    let col = if missing.is_empty() {
        Column::new("v", ColumnValues::F64(values.to_vec()))
    } else {
        let mut bits = vec![true; values.len()];
        for &idx in missing {
            if idx < bits.len() {
                bits[idx] = false;
            }
        }
        Column::with_validity(
            "v",
            ColumnValues::F64(values.to_vec()),
            Validity::from_bools(bits),
        )
    };
    Dataset::new(
        vec![Column::new("t", ColumnValues::Timestamp(times)), col],
        Some("t"),
    )
    .unwrap()
}

fn check_fit_cuts(ds: &Dataset, cuts: &[usize], label: &str) {
    let declared = fit(&["v"], &[]);
    let inputs = [Some(ds)];
    let sf = SeriesFit {
        fit: &declared,
        inputs: &inputs,
    };
    let last_idx = ds.row_count().saturating_sub(1);
    for &a in cuts {
        if a > last_idx {
            continue;
        }
        for &b in cuts {
            if b <= a || b > last_idx {
                continue;
            }
            let vp = view(
                i64::try_from(a * 10).unwrap(),
                i64::try_from(b * 10).unwrap(),
            );
            for scale in [AxisScale::Linear, AxisScale::Log] {
                assert_extent_bits_eq(
                    sf.extent(&vp, scale),
                    reference_extent(ds, &["v"], &[], &vp, scale),
                    &alloc::format!("{label}: rows {a}..={b} scale {scale:?}"),
                );
            }
        }
    }
}

fn five_regime_dataset() -> (Dataset, Vec<usize>) {
    use achart_core::BLOCK_SIZE;

    // 5 full blocks + partial tail: positive+subnormal, all-NaN, straddling-0, all-<=0, mixed.
    let len = BLOCK_SIZE * 5 + 9;
    let mut values = vec![10.0; len];
    values[0] = 5.0;
    values[3] = f64::from_bits(1);
    values[BLOCK_SIZE - 1] = 250.0;
    for slot in &mut values[BLOCK_SIZE..BLOCK_SIZE * 2] {
        *slot = f64::NAN;
    }
    for (k, slot) in values[BLOCK_SIZE * 2..BLOCK_SIZE * 3]
        .iter_mut()
        .enumerate()
    {
        *slot = match k {
            0 => 0.0,
            1 => -0.0,
            2 => -50.0,
            3 => 0.25,
            _ => 12.0,
        };
    }
    for (k, slot) in values[BLOCK_SIZE * 3..BLOCK_SIZE * 4]
        .iter_mut()
        .enumerate()
    {
        *slot = if k % 2 == 0 {
            0.0
        } else {
            -f64::from(u32::try_from(k).unwrap())
        };
    }
    values[BLOCK_SIZE * 4 + 2] = -9999.0; // marked missing
    values[BLOCK_SIZE * 4 + 5] = f64::INFINITY;
    values[BLOCK_SIZE * 4 + 6] = f64::NEG_INFINITY;
    values[BLOCK_SIZE * 4 + 10] = 0.5;
    values[BLOCK_SIZE * 4 + 11] = 500.0;
    let cuts = vec![
        0,
        1,
        BLOCK_SIZE - 1,
        BLOCK_SIZE,
        BLOCK_SIZE + 1,
        BLOCK_SIZE * 2 - 1,
        BLOCK_SIZE * 2,
        BLOCK_SIZE * 3,
        BLOCK_SIZE * 4,
        BLOCK_SIZE * 5,
        len - 1,
    ];
    (build_fit_dataset(&values, &[BLOCK_SIZE * 4 + 2]), cuts)
}

#[test]
fn block_accelerated_extent_matches_row_scan_across_regimes_and_edits() {
    use achart_core::BLOCK_SIZE;

    let (mut dataset, cuts) = five_regime_dataset();
    check_fit_cuts(&dataset, &cuts, "initial");

    let patch_start = BLOCK_SIZE + 4;
    let patch_end = BLOCK_SIZE + 8;
    let patch = Dataset::new(
        vec![
            Column::new(
                "t",
                ColumnValues::Timestamp(
                    (patch_start..patch_end)
                        .map(|i| Timestamp(i64::try_from(i * 10).unwrap()))
                        .collect(),
                ),
            ),
            Column::new("v", ColumnValues::F64(vec![0.0, 0.125, 800.0, -75.0])),
        ],
        Some("t"),
    )
    .unwrap();
    dataset.replace(patch_start..patch_end, &patch).unwrap();
    check_fit_cuts(&dataset, &cuts, "after in-place revise");

    let append_start = dataset.row_count();
    let extra = BLOCK_SIZE + 3;
    let appended = Dataset::new(
        vec![
            Column::new(
                "t",
                ColumnValues::Timestamp(
                    (append_start..append_start + extra)
                        .map(|i| Timestamp(i64::try_from(i * 10).unwrap()))
                        .collect(),
                ),
            ),
            Column::new("v", ColumnValues::F64(vec![1200.0; extra])),
        ],
        Some("t"),
    )
    .unwrap();
    dataset.append(&appended).unwrap();
    check_fit_cuts(&dataset, &cuts, "after append");

    let empty = dataset.copy_rows(0..0).unwrap();
    dataset
        .replace(BLOCK_SIZE..BLOCK_SIZE + 20, &empty)
        .unwrap();
    let vp_all = view(0, i64::try_from(dataset.row_count() * 20).unwrap());
    let declared = fit(&["v"], &[]);
    let inputs = [Some(&dataset)];
    let sf = SeriesFit {
        fit: &declared,
        inputs: &inputs,
    };
    for scale in [AxisScale::Linear, AxisScale::Log] {
        assert_extent_bits_eq(
            sf.extent(&vp_all, scale),
            reference_extent(&dataset, &["v"], &[], &vp_all, scale),
            &alloc::format!("after shrinking revise {scale:?}"),
        );
    }
}

#[test]
fn block_accelerated_extent_matches_row_scan_at_boundary_lengths() {
    use achart_core::BLOCK_SIZE;

    let declared = fit(&["v"], &[]);
    for n in [
        0,
        1,
        BLOCK_SIZE - 1,
        BLOCK_SIZE,
        BLOCK_SIZE + 1,
        BLOCK_SIZE * 2 - 1,
        BLOCK_SIZE * 2,
        BLOCK_SIZE * 2 + 1,
    ] {
        let vals: Vec<f64> = (0..n)
            .map(|i| f64::from(u32::try_from(i % 17).unwrap()) - 4.0)
            .collect();
        let ds = build_fit_dataset(&vals, &[]);
        let inputs = [Some(&ds)];
        let sf = SeriesFit {
            fit: &declared,
            inputs: &inputs,
        };
        let vp = view(0, i64::try_from(n.max(1) * 10).unwrap());
        for scale in [AxisScale::Linear, AxisScale::Log] {
            assert_extent_bits_eq(
                sf.extent(&vp, scale),
                reference_extent(&ds, &["v"], &[], &vp, scale),
                &alloc::format!("length {n} scale {scale:?}"),
            );
        }
    }
}

#[test]
fn extend_column_bounds_uses_block_summaries_without_scanning_interior_rows() {
    use achart_core::BLOCK_SIZE;

    // Distinct underlying rows [50.0; BLOCK_SIZE] prove whether extend_column_bounds read the
    // summary or fell back to scanning the rows.
    let sentinel = build_fit_dataset(&vec![50.0; BLOCK_SIZE], &[]);
    let sentinel_col = sentinel.column("v").unwrap();

    // Case 1: block min > floor (1.0..10.0 on Log floor=0.0) uses O(1) summary, not sentinel 50.0.
    let mut positive = vec![5.0; BLOCK_SIZE];
    positive[0] = 1.0;
    positive[1] = 10.0;
    let pos_ds = build_fit_dataset(&positive, &[]);
    let mut bounds = (f64::INFINITY, f64::NEG_INFINITY);
    super::extend_column_bounds(
        sentinel_col,
        pos_ds.f64_blocks("v"),
        0..BLOCK_SIZE,
        0.0,
        &mut bounds,
    );
    assert_eq!(bounds, (1.0, 10.0), "positive block uses summary in O(1)");

    // Case 2: block max == floor (-5.0..0.0 on Log floor=0.0) skips block without reading rows.
    let mut non_pos = vec![-5.0; BLOCK_SIZE];
    non_pos[0] = 0.0;
    let non_pos_ds = build_fit_dataset(&non_pos, &[]);
    let mut skipped = (f64::INFINITY, f64::NEG_INFINITY);
    super::extend_column_bounds(
        sentinel_col,
        non_pos_ds.f64_blocks("v"),
        0..BLOCK_SIZE,
        0.0,
        &mut skipped,
    );
    assert_eq!(
        skipped,
        (f64::INFINITY, f64::NEG_INFINITY),
        "max == floor block is skipped"
    );

    // Case 3: block min == floor < max (0.0..10.0 on Log floor=0.0) scans rows and skips 0.0.
    let mut straddle = vec![10.0; BLOCK_SIZE];
    straddle[0] = 0.0;
    straddle[1] = 2.0;
    let straddle_ds = build_fit_dataset(&straddle, &[]);
    let mut scanned = (f64::INFINITY, f64::NEG_INFINITY);
    super::extend_column_bounds(
        straddle_ds.column("v").unwrap(),
        straddle_ds.f64_blocks("v"),
        0..BLOCK_SIZE,
        0.0,
        &mut scanned,
    );
    assert_eq!(
        scanned,
        (2.0, 10.0),
        "min == floor < max scans rows to exclude 0.0"
    );
}

#[test]
fn extent_preserves_signed_zero_bits_across_blocks_slices_and_validity() {
    use achart_core::BLOCK_SIZE;

    let declared = fit(&["v"], &[]);
    // Leading -0.0 followed by +0.0 across two blocks keeps -0.0 in both lo and hi, and leading
    // +0.0 followed by -0.0 keeps +0.0, whether scanned via blocks, dense slices or validity.
    for (first, second, label) in [
        (-0.0_f64, 0.0_f64, "neg-then-pos"),
        (0.0, -0.0, "pos-then-neg"),
    ] {
        let mut vals = vec![second; BLOCK_SIZE * 2 + 4];
        vals[0] = first;
        vals[BLOCK_SIZE * 2] = first;
        // Block 0 holds `first` while block 1 holds only `second`, so interior-block updates in
        // `extend_column_bounds` must use strict `<`/`>` to keep block 0's zero sign bit.
        for (missing, mode) in [(&[][..], "dense"), (&[BLOCK_SIZE * 2 + 1][..], "validity")] {
            let ds = build_fit_dataset(&vals, missing);
            let inputs = [Some(&ds)];
            let sf = SeriesFit {
                fit: &declared,
                inputs: &inputs,
            };
            // Full view (head + 2 full blocks + tail) and sub-block views exercise all three paths.
            for (lo_t, hi_t, span_name) in [
                (0, i64::try_from((vals.len() - 1) * 10).unwrap(), "full"),
                (0, 30, "sub-block"),
                (
                    i64::try_from(BLOCK_SIZE * 2 * 10).unwrap(),
                    i64::try_from((BLOCK_SIZE * 2 + 3) * 10).unwrap(),
                    "validity-tail",
                ),
            ] {
                let vp = view(lo_t, hi_t);
                assert_extent_bits_eq(
                    sf.extent(&vp, AxisScale::Linear),
                    reference_extent(&ds, &["v"], &[], &vp, AxisScale::Linear),
                    &alloc::format!("{label} {mode} {span_name}"),
                );
            }
        }
    }
}
