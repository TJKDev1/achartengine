use super::{Atr, BandsOutput, Bbands, Donchian, Keltner, KeltnerInput, Stdev, true_range};
use crate::test_support::{
    Numbers, bars, check_against, check_bits, check_lengths, check_reference, ema, last, mean,
    prices, reference, reference_bars, rma, run,
};
use crate::{Bar, Sma};
use alloc::vec::Vec;

impl Numbers for BandsOutput {
    fn numbers(&self) -> Vec<Option<f64>> {
        let Self { upper, mid, lower } = *self;
        Vec::from([upper, mid, lower])
    }
}

/// Wilder's average of the ranges, each stretched to the close before.
fn atr(history: &[Bar], length: u32) -> Option<f64> {
    let ranges: Vec<Option<f64>> = (0..history.len())
        .map(|bar| {
            let (high, low) = (history[bar].high?, history[bar].low?);
            let before = bar.checked_sub(1).and_then(|bar| history[bar].close);
            let before = before.unwrap_or(high);
            Some(high.max(before) - low.min(before))
        })
        .collect();
    rma(&ranges, length)
}

/// The deviation as the root of the mean square less the squared mean.
fn stdev(values: &[f64]) -> f64 {
    let squares: Vec<f64> = values.iter().map(|value| value * value).collect();
    let variance = mean(&squares) - mean(values) * mean(values);
    libm::sqrt(variance.max(0.0))
}

fn around(mid: Option<f64>, distance: Option<f64>) -> BandsOutput {
    BandsOutput {
        upper: mid.zip(distance).map(|(mid, distance)| mid + distance),
        mid,
        lower: mid.zip(distance).map(|(mid, distance)| mid - distance),
    }
}

/// Bars beside values to average, each missing on its own bars.
fn keltner_inputs(seed: u64, count: usize) -> Vec<KeltnerInput> {
    prices(seed + 1000, count)
        .into_iter()
        .zip(bars(seed, count))
        .map(|(src, bar)| KeltnerInput { src, bar })
        .collect()
}

fn keltner(history: &[KeltnerInput], length: u32, mult: f64, atr_length: u32) -> BandsOutput {
    let values: Vec<_> = history.iter().map(|input| input.src).collect();
    let bars: Vec<_> = history.iter().map(|input| input.bar).collect();
    let range = atr(&bars, atr_length);
    around(ema(&values, length), range.map(|range| mult * range))
}

fn donchian(history: &[Bar], length: usize) -> BandsOutput {
    let highs: Vec<_> = history.iter().map(|bar| bar.high).collect();
    let lows: Vec<_> = history.iter().map(|bar| bar.low).collect();
    let upper = last(&highs, length).and_then(|highs| highs.into_iter().reduce(f64::max));
    let lower = last(&lows, length).and_then(|lows| lows.into_iter().reduce(f64::min));
    BandsOutput {
        upper,
        mid: upper
            .zip(lower)
            .map(|(upper, lower)| f64::midpoint(upper, lower)),
        lower,
    }
}

#[test]
fn the_ranges_and_bands_give_the_reference_values() {
    let closes = reference("close");
    let bars = reference_bars();
    check_reference(Atr::new(5).unwrap(), &bars, &["atr_5"]);
    check_reference(Stdev::new(5).unwrap(), &closes, &["stdev_5"]);
    check_reference(
        Bbands::new(5, 2.0).unwrap(),
        &closes,
        &["bbands_upper", "bbands_mid", "bbands_lower"],
    );
    let inputs: Vec<KeltnerInput> = bars
        .iter()
        .map(|&bar| KeltnerInput {
            src: bar.close,
            bar,
        })
        .collect();
    check_reference(
        Keltner::new(6, 2.0, 4).unwrap(),
        &inputs,
        &["keltner_upper", "keltner_mid", "keltner_lower"],
    );
    check_reference(
        Donchian::new(5).unwrap(),
        &bars,
        &["donchian_upper", "donchian_mid", "donchian_lower"],
    );
}

#[test]
fn each_bar_gives_what_the_whole_history_does() {
    for length in [1_u32, 2, 3, 7] {
        let count = usize::try_from(length).unwrap();
        check_against(
            || Atr::new(length).unwrap(),
            bars,
            |history| atr(history, length),
        );
        check_against(
            || Donchian::new(length).unwrap(),
            bars,
            |history| donchian(history, count),
        );
        check_against(
            || Keltner::new(length, 1.5, 3).unwrap(),
            keltner_inputs,
            |history| keltner(history, length, 1.5, 3),
        );
    }
    // A single value deviates by exactly 0, where the formula here leaves a rounding error.
    for length in [2_u32, 3, 7] {
        let count = usize::try_from(length).unwrap();
        check_against(
            || Stdev::new(length).unwrap(),
            prices,
            |history| Some(stdev(&last(history, count)?)),
        );
        check_against(
            || Bbands::new(length, 2.5).unwrap(),
            prices,
            |history| {
                let values = last(history, count);
                let distance = values.as_deref().map(|values| 2.5 * stdev(values));
                around(values.as_deref().map(mean), distance)
            },
        );
    }
}

#[test]
fn the_ranges_and_bands_keep_their_bits() {
    let prices = prices(454, 500);
    let bars = bars(454, 500);
    check_bits(Atr::new(14).unwrap(), &bars, 0xe13b_8730_27c5_316f);
    check_bits(Stdev::new(14).unwrap(), &prices, 0x9cbf_2b45_b531_c0a0);
    check_bits(
        Bbands::new(14, 2.0).unwrap(),
        &prices,
        0x13a1_3a8c_43b3_8cf7,
    );
    check_bits(
        Keltner::new(20, 2.0, 10).unwrap(),
        &keltner_inputs(454, 500),
        0xc7ab_90e4_407c_5035,
    );
    check_bits(Donchian::new(14).unwrap(), &bars, 0x30ad_ec84_47cc_1f3e);
}

#[test]
fn lengths_run_from_one_to_the_cap() {
    check_lengths(1, Atr::new);
    check_lengths(1, Stdev::new);
    check_lengths(1, |length| Bbands::new(length, 2.0));
    check_lengths(1, |length| Keltner::new(length, 2.0, 10));
    check_lengths(1, |atr_length| Keltner::new(20, 2.0, atr_length));
    check_lengths(1, Donchian::new);
}

#[test]
fn a_true_range_reaches_to_the_close_before() {
    let cases = [
        ("no close before", None, Some(2.0)),
        ("a NaN close before", Some(f64::NAN), Some(2.0)),
        ("a close inside the bar", Some(11.0), Some(2.0)),
        ("a close above it", Some(15.0), Some(5.0)),
        ("a close below it", Some(7.0), Some(5.0)),
    ];
    for (case, close, range) in cases {
        assert_eq!(true_range(Some(12.0), Some(10.0), close), range, "{case}");
    }
    assert_eq!(true_range(None, Some(10.0), Some(11.0)), None, "no high");
    assert_eq!(true_range(Some(12.0), None, Some(11.0)), None, "no low");
}

#[test]
fn equal_prices_have_no_deviation() {
    // The rounded mean of twenty times this price isn't the price.
    let price = Some(0.01);
    let deviations = run(Stdev::new(20).unwrap(), &[price; 20]);
    assert_eq!(deviations[19], Some(0.0), "twenty times 0.01");
}

#[test]
fn the_middle_bollinger_band_has_the_bits_of_an_sma() {
    let prices = prices(3, 200);
    let mids: Vec<_> = run(Bbands::new(9, 2.0).unwrap(), &prices)
        .into_iter()
        .map(|bands| bands.mid)
        .collect();
    assert_eq!(
        mids,
        run(Sma::new(9).unwrap(), &prices),
        "mid against an SMA"
    );
}

#[test]
fn a_mult_that_overflows_leaves_the_middle() {
    let bands = run(Bbands::new(2, f64::MAX).unwrap(), &[Some(0.0), Some(8.0)]);
    let middle_only = BandsOutput {
        mid: Some(4.0),
        ..BandsOutput::default()
    };
    assert_eq!(
        bands[1], middle_only,
        "a deviation of 4 times the largest number overflows"
    );
}
