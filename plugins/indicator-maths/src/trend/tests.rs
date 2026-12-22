use super::{
    Adx, AdxOutput, HeikinAshi, HeikinAshiOutput, Ichimoku, IchimokuOutput, Side, Supertrend,
    SupertrendOutput,
};
use crate::test_support::{
    Numbers, at_each_bar, bars, check_against, check_bits, check_lengths, check_reference, last,
    mean, reference_bars, rma, run, running_average,
};
use crate::{Atr, Bar};
use alloc::vec::Vec;

impl Numbers for AdxOutput {
    fn numbers(&self) -> Vec<Option<f64>> {
        let Self { adx, plus, minus } = *self;
        Vec::from([adx, plus, minus])
    }
}

impl Numbers for SupertrendOutput {
    fn numbers(&self) -> Vec<Option<f64>> {
        let side = match self.side {
            Side::Flat => 0.0,
            Side::Long => 1.0,
            Side::Short => 2.0,
        };
        Vec::from([self.line, Some(side)])
    }
}

impl Numbers for IchimokuOutput {
    fn numbers(&self) -> Vec<Option<f64>> {
        let Self {
            conversion,
            base,
            span_a,
            span_b,
            lagging,
        } = *self;
        Vec::from([conversion, base, span_a, span_b, lagging])
    }
}

impl Numbers for HeikinAshiOutput {
    fn numbers(&self) -> Vec<Option<f64>> {
        let Self {
            open,
            high,
            low,
            close,
        } = *self;
        Vec::from([open, high, low, close])
    }
}

/// The `prices` of the bars of `history` that have them all, or `None` if the last bar doesn't.
fn known<const N: usize>(
    history: &[Bar],
    prices: fn(&Bar) -> Option<[f64; N]>,
) -> Option<Vec<[f64; N]>> {
    prices(history.last()?)?;
    Some(history.iter().filter_map(prices).collect())
}

fn adx(history: &[Bar], length: u32, smoothing: u32) -> AdxOutput {
    let Some(bars) = known(history, |bar| Some([bar.high?, bar.low?, bar.close?])) else {
        return AdxOutput::default();
    };
    // Each move is `Some`, for `rma`. The first bar has a range and no move.
    let mut ups = Vec::new();
    let mut downs = Vec::new();
    let mut ranges = Vec::from([Some(bars[0][0] - bars[0][1])]);
    for pair in bars.windows(2) {
        let ([high_before, low_before, close_before], [high, low, _]) = (pair[0], pair[1]);
        let (up, down) = (high - high_before, low_before - low);
        ups.push(Some(if up > down.max(0.0) { up } else { 0.0 }));
        downs.push(Some(if down > up.max(0.0) { down } else { 0.0 }));
        ranges.push(Some(high.max(close_before) - low.min(close_before)));
    }
    let share = |moves: &[Option<f64>]| {
        Some(100.0 * rma(moves, length)? / rma(&ranges[..=moves.len()], length)?)
    };
    let apart = at_each_bar(&ups, |ups| {
        let (plus, minus) = (share(ups)?, share(&downs[..ups.len()])?);
        Some(if plus + minus == 0.0 {
            0.0
        } else {
            100.0 * (plus - minus).abs() / (plus + minus)
        })
    });
    AdxOutput {
        adx: rma(&apart, smoothing),
        plus: share(&ups),
        minus: share(&downs),
    }
}

fn supertrend(history: &[Bar], factor: f64, atr_length: u32) -> SupertrendOutput {
    // `Atr` is checked against its own history in the volatility tests.
    let ranges = run(Atr::new(atr_length).unwrap(), history);
    let bars: Vec<(f64, f64, f64)> = history
        .iter()
        .zip(&ranges)
        .filter_map(|(bar, range)| {
            Some((f64::midpoint(bar.high?, bar.low?), bar.close?, (*range)?))
        })
        .collect();
    let last = history[history.len() - 1];
    if last.high.and(last.low).and(last.close).is_none() || bars.is_empty() {
        return SupertrendOutput::default();
    }
    let (mut upper, mut lower, mut long) = (f64::INFINITY, f64::NEG_INFINITY, false);
    let mut close_before = 0.0;
    for (middle, close, range) in bars {
        let (new_upper, new_lower) = (middle + factor * range, middle - factor * range);
        upper = if close_before > upper {
            new_upper
        } else {
            new_upper.min(upper)
        };
        lower = if close_before < lower {
            new_lower
        } else {
            new_lower.max(lower)
        };
        long = if long { close >= lower } else { close > upper };
        close_before = close;
    }
    SupertrendOutput {
        line: Some(if long { lower } else { upper }),
        side: if long { Side::Long } else { Side::Short },
    }
}

/// The middle of the range of the last `length` bars.
fn middle(history: &[Bar], length: usize) -> Option<f64> {
    let highs: Vec<_> = history.iter().map(|bar| bar.high).collect();
    let lows: Vec<_> = history.iter().map(|bar| bar.low).collect();
    let highest = last(&highs, length)?.into_iter().reduce(f64::max)?;
    let lowest = last(&lows, length)?.into_iter().reduce(f64::min)?;
    Some(f64::midpoint(highest, lowest))
}

/// A candle's open is the running average of the closes before it, each weighing half of the one
/// after.
fn heikin_ashi(history: &[Bar]) -> HeikinAshiOutput {
    let prices = |bar: &Bar| Some([bar.open?, bar.high?, bar.low?, bar.close?]);
    let Some(bars) = known(history, prices) else {
        return HeikinAshiOutput::default();
    };
    let closes: Vec<f64> = bars.iter().map(|bar| mean(bar)).collect();
    let first_open = f64::midpoint(bars[0][0], bars[0][3]);
    let (close, before) = closes.split_last().unwrap();
    let open = running_average(first_open, before, 0.5);
    let [_, high, low, _] = bars[bars.len() - 1];
    HeikinAshiOutput {
        open: Some(open),
        high: Some(high.max(open).max(*close)),
        low: Some(low.min(open).min(*close)),
        close: Some(*close),
    }
}

#[test]
fn the_trends_give_the_reference_values() {
    let bars = reference_bars();
    check_reference(
        Adx::new(4, 3).unwrap(),
        &bars,
        &["adx_adx", "adx_plus", "adx_minus"],
    );
    check_reference(
        Supertrend::new(1.0, 4).unwrap(),
        &bars,
        &["supertrend_line", "supertrend_side"],
    );
    check_reference(
        Ichimoku::new(3, 5, 9).unwrap(),
        &bars,
        &[
            "ichimoku_conversion",
            "ichimoku_base",
            "ichimoku_span_a",
            "ichimoku_span_b",
            "ichimoku_lagging",
        ],
    );
    check_reference(
        HeikinAshi::new(),
        &bars,
        &["ha_open", "ha_high", "ha_low", "ha_close"],
    );
}

#[test]
fn each_bar_gives_what_the_whole_history_does() {
    for (length, smoothing) in [(1, 1), (3, 2), (5, 7)] {
        check_against(
            || Adx::new(length, smoothing).unwrap(),
            bars,
            |history| adx(history, length, smoothing),
        );
    }
    for (factor, atr_length) in [(0.5, 1), (1.0, 3), (3.0, 10)] {
        check_against(
            || Supertrend::new(factor, atr_length).unwrap(),
            bars,
            |history| supertrend(history, factor, atr_length),
        );
    }
    check_against(
        || Ichimoku::new(2, 3, 7).unwrap(),
        bars,
        |history| {
            let (conversion, base) = (middle(history, 2), middle(history, 3));
            IchimokuOutput {
                conversion,
                base,
                span_a: conversion.zip(base).map(|(a, b)| f64::midpoint(a, b)),
                span_b: middle(history, 7),
                lagging: history[history.len() - 1].close,
            }
        },
    );
    check_against(HeikinAshi::new, bars, heikin_ashi);
}

#[test]
fn the_trends_keep_their_bits() {
    let bars = bars(454, 500);
    check_bits(Adx::new(14, 14).unwrap(), &bars, 0xdd89_eae5_021f_db3e);
    check_bits(
        Supertrend::new(1.5, 10).unwrap(),
        &bars,
        0x1ae2_a178_8c6d_1d80,
    );
    check_bits(
        Ichimoku::new(3, 6, 12).unwrap(),
        &bars,
        0x120a_76d9_917b_cce3,
    );
    check_bits(HeikinAshi::new(), &bars, 0x9a09_f3b0_4f58_2f11);
}

#[test]
fn lengths_run_from_one_to_the_cap() {
    check_lengths(1, |length| Adx::new(length, 14));
    check_lengths(1, |smoothing| Adx::new(14, smoothing));
    check_lengths(1, |atr_length| Supertrend::new(3.0, atr_length));
    check_lengths(1, |conversion| Ichimoku::new(conversion, 26, 52));
    check_lengths(1, |base| Ichimoku::new(9, base, 52));
    check_lengths(1, |span_b| Ichimoku::new(9, 26, span_b));
}

fn bar(high: f64, low: f64, close: f64) -> Bar {
    Bar {
        high: Some(high),
        low: Some(low),
        close: Some(close),
        ..Bar::default()
    }
}

#[test]
fn a_jump_over_a_gap_is_movement_within_the_range() {
    let bars = [bar(10.0, 9.0, 9.5), Bar::default(), bar(20.0, 19.0, 19.5)];
    let outputs = run(Adx::new(1, 1).unwrap(), &bars);
    let after = AdxOutput {
        adx: Some(100.0),
        // Up 10 from the high before, over a range of 10.5 from the close before.
        plus: Some(100.0 * 10.0 / 10.5),
        minus: Some(0.0),
    };
    let missing = AdxOutput::default();
    assert_eq!(outputs, [missing, missing, after], "up 10 over the gap");
}

#[test]
fn a_jump_after_a_quiet_first_bar_is_more_than_the_range() {
    let bars = [10.0, 20.0, 20.0].map(|price| bar(price, price, price));
    let outputs = run(Adx::new(2, 1).unwrap(), &bars);
    // The moves 10 and 0 average 5. The ranges 0, 10 and 0 average 5, then 2.5.
    assert_eq!(outputs[2].plus, Some(200.0), "{outputs:?}");
}

#[test]
fn equal_moves_up_and_down_count_as_neither() {
    let bars = [bar(10.0, 8.0, 9.0), bar(11.0, 7.0, 9.0)];
    let outputs = run(Adx::new(1, 1).unwrap(), &bars);
    let nothing = AdxOutput {
        adx: Some(0.0),
        plus: Some(0.0),
        minus: Some(0.0),
    };
    assert_eq!(outputs[1], nothing, "1 up and 1 down");
}

#[test]
fn a_supertrend_changes_side_only_past_its_line() {
    // Each bar's range is 2, so the bands are 2 from its middle.
    let bars = [
        bar(11.0, 9.0, 10.0),
        bar(11.0, 9.0, 12.0),
        bar(13.0, 11.0, 12.5),
        bar(12.0, 10.0, 10.0),
        bar(11.0, 9.0, 9.0),
    ];
    let outputs = run(Supertrend::new(1.0, 1).unwrap(), &bars);
    let sides: Vec<Side> = outputs.iter().map(|output| output.side).collect();
    assert_eq!(
        sides,
        [
            Side::Short,
            Side::Short,
            Side::Long,
            Side::Long,
            Side::Short
        ],
        "a close on the line stays on its side: {outputs:?}"
    );
}

#[test]
fn a_supertrend_reads_no_open_and_no_volume() {
    // `bar` has no open and no volume.
    let outputs = run(
        Supertrend::new(1.0, 1).unwrap(),
        &[bar(11.0, 9.0, 10.0), Bar::default()],
    );
    let short = SupertrendOutput {
        line: Some(12.0),
        side: Side::Short,
    };
    assert_eq!(
        outputs,
        [short, SupertrendOutput::default()],
        "a bar without them, then a missing one"
    );
}

/// A bar without volume.
fn candle([open, high, low, close]: [f64; 4]) -> Bar {
    Bar {
        open: Some(open),
        ..bar(high, low, close)
    }
}

#[test]
fn a_candle_opens_in_the_middle_of_the_one_before() {
    let bars = [
        candle([10.0, 12.0, 9.0, 11.0]),
        // The sum of these prices is past the largest number.
        candle([f64::MAX; 4]),
        candle([12.0, 14.0, 10.5, 11.5]),
    ];
    let drawn = |open, high, low, close| HeikinAshiOutput {
        open: Some(open),
        high: Some(high),
        low: Some(low),
        close: Some(close),
    };
    assert_eq!(
        run(HeikinAshi::new(), &bars),
        [
            // The first opens in the middle of the bar's own open and close.
            drawn(10.5, 12.0, 9.0, 10.5),
            HeikinAshiOutput::default(),
            drawn(10.5, 14.0, 10.5, 12.0),
        ],
        "a bar too large to draw between two candles"
    );
}
