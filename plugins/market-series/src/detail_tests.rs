//! Differential tests proving block-accelerated drawing in [`Candles`] and [`OhlcBars`] produces
//! bit-identical commands and hit shapes to row-by-row scans (#293).

use achart_abi::Response;
use achart_core::{BLOCK_SIZE, Column, ColumnValues, Dataset, Timestamp, Validity};
use achart_series::{Drawn, Series};
use achart_view::{Frame, LinearScale, LogScale, Span, TimeScale, XScale, YScale};
use alloc::vec;
use alloc::vec::Vec;

use crate::bars::DrawableScale;
use crate::candles::candles_drawn;
use crate::ohlc::ohlc_drawn;
use crate::{CandleStyle, Candles, OhlcBars, OhlcStyle};

fn assert_bit_identical(actual: Drawn, expected: Drawn, context: &str) {
    assert_eq!(actual, expected, "{context}: Drawn equality");
    assert_eq!(
        Response::SeriesDrawn(actual).encode(),
        Response::SeriesDrawn(expected).encode(),
        "{context}: bit-identical encoded Drawn"
    );
}

fn reference_candles(dataset: &Dataset, frame: &Frame) -> Drawn {
    let mut shapes = Vec::new();
    let commands = candles_drawn(
        dataset,
        &frame.x,
        &DrawableScale::new(&frame.y),
        CandleStyle::default(),
        Some(&mut shapes),
    )
    .unwrap();
    Drawn { commands, shapes }
}

fn reference_ohlc(dataset: &Dataset, frame: &Frame) -> Drawn {
    let mut shapes = Vec::new();
    let commands = ohlc_drawn(
        dataset,
        &frame.x,
        &DrawableScale::new(&frame.y),
        OhlcStyle::default(),
        Some(&mut shapes),
    )
    .unwrap();
    Drawn { commands, shapes }
}

fn check_market_series(dataset: &Dataset, frame: &Frame, label: &str) {
    let got_candles = Candles
        .draw(&Candles::SETTINGS.defaults(), &[dataset], frame)
        .unwrap();
    assert_bit_identical(
        got_candles,
        reference_candles(dataset, frame),
        &alloc::format!("{label} candles"),
    );

    let got_ohlc = OhlcBars
        .draw(&OhlcBars::SETTINGS.defaults(), &[dataset], frame)
        .unwrap();
    assert_bit_identical(
        got_ohlc,
        reference_ohlc(dataset, frame),
        &alloc::format!("{label} ohlc"),
    );
}

fn make_bars(times: &[i64], prices: [&[f64]; 4], missing: [&[usize]; 4]) -> Dataset {
    let col = |name: &str, values: &[f64], miss: &[usize]| {
        if miss.is_empty() {
            Column::new(name, ColumnValues::F64(values.to_vec()))
        } else {
            let mut bits = vec![true; values.len()];
            for &row in miss {
                if row < bits.len() {
                    bits[row] = false;
                }
            }
            Column::with_validity(
                name,
                ColumnValues::F64(values.to_vec()),
                Validity::from_bools(bits),
            )
        }
    };
    Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(times.iter().copied().map(Timestamp).collect()),
            ),
            col("open", prices[0], missing[0]),
            col("high", prices[1], missing[1]),
            col("low", prices[2], missing[2]),
            col("close", prices[3], missing[3]),
        ],
        Some("time"),
    )
    .unwrap()
}

fn frames_for(max_time: i64) -> Vec<(&'static str, Frame)> {
    let end = max_time.max(10);
    let lin =
        YScale::Linear(LinearScale::new(Span::new(-50.0, 200.0), Span::new(200.0, 0.0)).unwrap());
    let log = YScale::Log(LogScale::new(Span::new(0.1, 200.0), Span::new(200.0, 0.0)).unwrap());
    let mut out = Vec::new();
    for (name, pixels) in [
        ("wide-sub-block", 25.0),
        ("exact-block", f64::from(u32::try_from(end).unwrap()) / 64.0),
        ("narrow-multi-block", 3.0),
        ("unaligned", 7.3),
    ] {
        let px = pixels.max(1.0);
        let x =
            XScale::Time(TimeScale::new(Timestamp(0), Timestamp(end), Span::new(0.0, px)).unwrap());
        out.push((
            name,
            Frame {
                x: x.clone(),
                y: lin,
            },
        ));
        out.push((name, Frame { x, y: log }));
    }
    out
}

#[test]
fn candles_and_ohlc_are_bit_identical_across_boundary_lengths_and_scales() {
    for len in [
        0,
        1,
        BLOCK_SIZE - 1,
        BLOCK_SIZE,
        BLOCK_SIZE + 1,
        BLOCK_SIZE * 2 - 1,
        BLOCK_SIZE * 2,
        BLOCK_SIZE * 2 + 1,
        BLOCK_SIZE * 4 + 13,
    ] {
        let times: Vec<i64> = (0..len).map(|i| i64::try_from(i).unwrap()).collect();
        let open: Vec<f64> = (0..len)
            .map(|i| f64::from(u32::try_from((i * 7) % 23 + 5).unwrap()))
            .collect();
        let close: Vec<f64> = (0..len)
            .map(|i| f64::from(u32::try_from((i * 11) % 23 + 5).unwrap()))
            .collect();
        let high: Vec<f64> = (0..len)
            .map(|i| open[i].max(close[i]) + f64::from(u32::try_from(i % 5).unwrap()))
            .collect();
        let low: Vec<f64> = (0..len)
            .map(|i| (open[i].min(close[i]) - f64::from(u32::try_from(i % 4).unwrap())).max(0.5))
            .collect();
        let ds = make_bars(&times, [&open, &high, &low, &close], [&[], &[], &[], &[]]);
        for (name, frame) in frames_for(i64::try_from(len).unwrap()) {
            check_market_series(&ds, &frame, &alloc::format!("len={len} {name}"));
        }
    }
}

#[test]
fn candles_and_ohlc_are_bit_identical_with_special_floats_gaps_and_inverted_bars() {
    let len = BLOCK_SIZE * 4 + 9;
    let times: Vec<i64> = (0..len).map(|i| i64::try_from(i * 3).unwrap()).collect();
    let mut open: Vec<f64> = (0..len)
        .map(|i| f64::from(u32::try_from((i * 7) % 23 + 10).unwrap()))
        .collect();
    let mut close: Vec<f64> = (0..len)
        .map(|i| f64::from(u32::try_from((i * 11) % 23 + 10).unwrap()))
        .collect();
    let mut high: Vec<f64> = (0..len).map(|i| open[i].max(close[i]) + 3.0).collect();
    let mut low: Vec<f64> = (0..len).map(|i| open[i].min(close[i]) - 3.0).collect();

    // Block 0: -0.0, 0.0, subnormals, and inverted bar (low > high)
    open[1] = -0.0;
    high[1] = 0.0;
    low[1] = -0.0;
    close[1] = 0.0;
    open[2] = f64::from_bits(1);
    high[2] = f64::from_bits(2);
    low[2] = f64::from_bits(1);
    close[2] = f64::from_bits(2);
    high[10] = 5.0;
    low[10] = 25.0; // low > high

    // Block 1: NaN / Inf in each of O, H, L, C
    open[BLOCK_SIZE + 2] = f64::NAN;
    high[BLOCK_SIZE + 5] = f64::INFINITY;
    low[BLOCK_SIZE + 8] = f64::NEG_INFINITY;
    close[BLOCK_SIZE + 11] = f64::NAN;

    // Block 2: completely clean finite bars (exercises block fast path!)
    // Block 3: out-of-safe-range values + missing validity in each of O, H, L, C
    high[BLOCK_SIZE * 3 + 1] = 1e15;
    low[BLOCK_SIZE * 3 + 2] = -1e15;
    close[BLOCK_SIZE * 3 + 3] = 1e20;
    open[BLOCK_SIZE * 3 + 4] = -1e20;

    let ds = make_bars(
        &times,
        [&open, &high, &low, &close],
        [
            &[BLOCK_SIZE * 3 + 10],
            &[BLOCK_SIZE * 3 + 12],
            &[BLOCK_SIZE * 3 + 14],
            &[BLOCK_SIZE * 3 + 16],
        ],
    );
    let max_t = *times.last().unwrap();
    for (name, frame) in frames_for(max_t) {
        check_market_series(&ds, &frame, &alloc::format!("special {name}"));
    }
}

fn synthetic_bars(from: i64, count: usize, bias: f64) -> Dataset {
    let times: Vec<i64> = (0..count)
        .map(|i| from + i64::try_from(i * 10).unwrap())
        .collect();
    let open: Vec<f64> = (0..count)
        .map(|i| bias + f64::from(u32::try_from((i * 3) % 15 + 5).unwrap()))
        .collect();
    let close: Vec<f64> = (0..count)
        .map(|i| bias + f64::from(u32::try_from((i * 7) % 15 + 5).unwrap()))
        .collect();
    let high: Vec<f64> = (0..count).map(|i| open[i].max(close[i]) + 2.0).collect();
    let low: Vec<f64> = (0..count).map(|i| open[i].min(close[i]) - 2.0).collect();
    make_bars(&times, [&open, &high, &low, &close], [&[], &[], &[], &[]])
}

fn check_bars_on_both_scales(ds: &Dataset, step: &str) {
    let ColumnValues::Timestamp(times) = &ds.key().unwrap().values else {
        panic!("time key");
    };
    let lo = times.first().map_or(0, |t| t.0);
    let hi = times.last().map_or(10, |t| t.0);
    let x =
        XScale::Time(TimeScale::new(Timestamp(lo), Timestamp(hi), Span::new(0.0, 5.0)).unwrap());
    let lin =
        YScale::Linear(LinearScale::new(Span::new(0.0, 150.0), Span::new(100.0, 0.0)).unwrap());
    let log = YScale::Log(LogScale::new(Span::new(1.0, 150.0), Span::new(100.0, 0.0)).unwrap());
    check_market_series(
        ds,
        &Frame {
            x: x.clone(),
            y: lin,
        },
        &alloc::format!("{step} lin"),
    );
    check_market_series(ds, &Frame { x, y: log }, &alloc::format!("{step} log"));
}

#[test]
fn candles_and_ohlc_stay_bit_identical_across_append_update_revise_and_reset() {
    let n = BLOCK_SIZE * 2 + 5;
    let mut ds = synthetic_bars(1_000, n, 10.0);
    check_bars_on_both_scales(&ds, "initial");

    let next_t = 1_000 + i64::try_from(n * 10).unwrap();
    ds.append(&synthetic_bars(next_t, BLOCK_SIZE + 2, 20.0))
        .unwrap();
    check_bars_on_both_scales(&ds, "append");

    let last_t = 1_000 + i64::try_from((ds.row_count() - 1) * 10).unwrap();
    ds.update_last(&synthetic_bars(last_t, 1, 80.0)).unwrap();
    check_bars_on_both_scales(&ds, "update_last");

    let (patch_start, patch_end) = (BLOCK_SIZE - 2, BLOCK_SIZE + 3);
    let patch_t: Vec<i64> = (patch_start..patch_end)
        .map(|r| 1_000 + i64::try_from(r * 10).unwrap())
        .collect();
    let nan_patch = make_bars(
        &patch_t,
        [
            &[20.0, f64::NAN, 20.0, 20.0, 20.0],
            &[25.0, 25.0, f64::NAN, 25.0, 25.0],
            &[15.0, 15.0, 15.0, f64::NAN, 15.0],
            &[22.0, 22.0, 22.0, 22.0, f64::NAN],
        ],
        [&[], &[], &[], &[]],
    );
    ds.replace(patch_start..patch_end, &nan_patch).unwrap();
    check_bars_on_both_scales(&ds, "in-place revise with NaN");

    let clean_patch = synthetic_bars(1_000 + i64::try_from(patch_start * 10).unwrap(), 5, 30.0);
    ds.replace(patch_start..patch_end, &clean_patch).unwrap();
    check_bars_on_both_scales(&ds, "in-place revise cleared");

    ds.replace(0..0, &synthetic_bars(0, 40, 15.0)).unwrap();
    check_bars_on_both_scales(&ds, "growing revise");

    let empty = ds.copy_rows(0..0).unwrap();
    ds.replace(20..95, &empty).unwrap();
    check_bars_on_both_scales(&ds, "shrinking revise");

    ds = synthetic_bars(0, BLOCK_SIZE - 3, 5.0);
    check_bars_on_both_scales(&ds, "reset below block");
}

#[test]
fn candles_and_ohlc_reject_blocks_with_only_open_or_only_close_nan() {
    let len = BLOCK_SIZE * 2;
    let times: Vec<i64> = (0..len).map(|i| i64::try_from(i).unwrap()).collect();
    let mut open = vec![10.0; len];
    let mut high = vec![20.0; len];
    let mut low = vec![5.0; len];
    let mut close = vec![15.0; len];
    // Block 0: only open has NaN on a row with extreme high/low.
    open[10] = f64::NAN;
    high[10] = 150.0;
    low[10] = 1.0;
    // Block 1: only close has NaN on a row with extreme high/low.
    close[BLOCK_SIZE + 10] = f64::NAN;
    high[BLOCK_SIZE + 10] = 150.0;
    low[BLOCK_SIZE + 10] = 1.0;
    let ds = make_bars(&times, [&open, &high, &low, &close], [&[], &[], &[], &[]]);
    for (name, frame) in frames_for(i64::try_from(len).unwrap()) {
        check_market_series(&ds, &frame, &alloc::format!("oc-only-nan {name}"));
    }
}

#[test]
fn candles_and_ohlc_preserve_signed_zero_bits_between_fast_and_row_scans() {
    let len = BLOCK_SIZE * 3;
    let times: Vec<i64> = (0..len).map(|i| i64::try_from(i).unwrap()).collect();
    // pixels.start = -0.0 maps -0.0 to -0.0_f32 and +0.0 to +0.0_f32, making sign-bit divergence
    // visible in the encoded Drawn bytes.
    let y =
        YScale::Linear(LinearScale::new(Span::new(0.0, 100.0), Span::new(-0.0, 100.0)).unwrap());
    for (first, second, label) in [
        (-0.0_f64, 0.0_f64, "neg-then-pos"),
        (0.0, -0.0, "pos-then-neg"),
    ] {
        let mut open = vec![second; len];
        let mut high = vec![second; len];
        let mut low = vec![second; len];
        let mut close = vec![second; len];
        open[0] = first;
        high[0] = first;
        low[0] = first;
        close[0] = first;
        high[BLOCK_SIZE] = first;
        low[BLOCK_SIZE] = first;
        let ds = make_bars(&times, [&open, &high, &low, &close], [&[], &[], &[], &[]]);
        for (px, span_name) in [(1.0, "single-multi-block"), (10.0, "sub-block")] {
            let x = XScale::Time(
                TimeScale::new(
                    Timestamp(0),
                    Timestamp(i64::try_from(len).unwrap()),
                    Span::new(0.0, px),
                )
                .unwrap(),
            );
            check_market_series(&ds, &Frame { x, y }, &alloc::format!("{label} {span_name}"));
        }
    }
}
