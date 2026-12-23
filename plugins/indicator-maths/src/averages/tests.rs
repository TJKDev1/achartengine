use super::{Ema, Hma, Rma, Sma, Vwap, VwapInput, Vwma, VwmaInput, Wma};
use crate::test_support::{
    check_against, check_bits, check_lengths, check_reference, last, prices, reference, run,
};
use crate::{Indicator, MAX_LENGTH};
use alloc::vec::Vec;

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / f64::from(u32::try_from(values.len()).unwrap())
}

/// A running average written out as a weighted sum of `first` and the values after it: the newest
/// has weight `alpha`, each older one `1 - alpha` times the next, and `first` the weight left.
fn running_average(first: f64, rest: &[f64], alpha: f64) -> f64 {
    let mut weight_left = 1.0;
    let mut average = 0.0;
    for value in rest.iter().rev() {
        average += alpha * weight_left * value;
        weight_left *= 1.0 - alpha;
    }
    average + weight_left * first
}

fn ema(history: &[Option<f64>], length: u32) -> Option<f64> {
    // A bar with a missing input has no average.
    (*history.last()?)?;
    let known: Vec<f64> = history.iter().copied().flatten().collect();
    let (first, rest) = known.split_first()?;
    Some(running_average(
        *first,
        rest,
        2.0 / (f64::from(length) + 1.0),
    ))
}

fn rma(history: &[Option<f64>], length: u32) -> Option<f64> {
    (*history.last()?)?;
    let known: Vec<f64> = history.iter().copied().flatten().collect();
    let (first, rest) = known.split_at_checked(usize::try_from(length).unwrap())?;
    Some(running_average(mean(first), rest, 1.0 / f64::from(length)))
}

/// The weighted mean as a mean of sums: the newest value is in all of them, the oldest in one.
fn wma(history: &[Option<f64>], length: usize) -> Option<f64> {
    let values = last(history, length)?;
    let sums = (0..length).map(|start| values[start..].iter().sum::<f64>());
    let sum_of_weights = (1..=length).map(|weight| f64::from(u32::try_from(weight).unwrap()));
    Some(sums.sum::<f64>() / sum_of_weights.sum::<f64>())
}

fn hma(history: &[Option<f64>], length: usize, root: usize) -> Option<f64> {
    let differences: Vec<Option<f64>> = (1..=history.len())
        .map(|bars| {
            let history = &history[..bars];
            Some(2.0 * wma(history, length / 2)? - wma(history, length)?)
        })
        .collect();
    wma(&differences, root)
}

/// Prices with volumes, each missing on its own bars.
fn traded(seed: u64, count: usize) -> Vec<VwmaInput> {
    prices(seed, count)
        .into_iter()
        .zip(prices(seed + 1000, count))
        .map(|(src, volume)| VwmaInput { src, volume })
        .collect()
}

/// [`traded`] bars, of which every seventh starts a period.
fn traded_in_periods(seed: u64, count: usize) -> Vec<VwapInput> {
    (0..)
        .zip(traded(seed, count))
        .map(|(bar, VwmaInput { src, volume })| VwapInput {
            src,
            volume,
            starts_period: bar % 7 == 0,
        })
        .collect()
}

/// `sum(src * volume) / sum(volume)`.
fn weighted_mean(bars: &[(f64, f64)]) -> f64 {
    let weighted: f64 = bars.iter().map(|(src, volume)| src * volume).sum();
    weighted / bars.iter().map(|(_, volume)| volume).sum::<f64>()
}

fn vwap(history: &[VwapInput]) -> Option<f64> {
    let traded = |bar: &VwapInput| bar.src.zip(bar.volume);
    traded(history.last()?)?;
    let start = history.iter().rposition(|bar| bar.starts_period)?;
    let bars: Vec<(f64, f64)> = history[start..].iter().filter_map(traded).collect();
    Some(weighted_mean(&bars))
}

#[test]
fn the_averages_give_the_reference_values() {
    let closes = reference("close");
    check_reference(Sma::new(5).unwrap(), &closes, &["sma_5"]);
    check_reference(Ema::new(5).unwrap(), &closes, &["ema_5"]);
    check_reference(Rma::new(5).unwrap(), &closes, &["rma_5"]);
    check_reference(Wma::new(5).unwrap(), &closes, &["wma_5"]);
    check_reference(Hma::new(9).unwrap(), &closes, &["hma_9"]);
    let bars = || closes.iter().copied().zip(reference("volume"));
    let bars_for_vwma: Vec<VwmaInput> = bars()
        .map(|(src, volume)| VwmaInput { src, volume })
        .collect();
    check_reference(Vwma::new(5).unwrap(), &bars_for_vwma, &["vwma_5"]);
    let bars_for_vwap: Vec<VwapInput> = bars()
        .zip(reference("starts_period"))
        .map(|((src, volume), starts)| VwapInput {
            src,
            volume,
            starts_period: starts == Some(1.0),
        })
        .collect();
    check_reference(Vwap::new(), &bars_for_vwap, &["vwap"]);
}

#[test]
fn each_bar_gives_what_the_whole_history_does() {
    for length in [1_u32, 2, 3, 7] {
        let count = usize::try_from(length).unwrap();
        check_against(
            || Sma::new(length).unwrap(),
            prices,
            |history| Some(mean(&last(history, count)?)),
        );
        check_against(
            || Ema::new(length).unwrap(),
            prices,
            |history| ema(history, length),
        );
        check_against(
            || Rma::new(length).unwrap(),
            prices,
            |history| rma(history, length),
        );
        check_against(
            || Wma::new(length).unwrap(),
            prices,
            |history| wma(history, count),
        );
        check_against(
            || Vwma::new(length).unwrap(),
            traded,
            |history| {
                let window = &history[history.len().checked_sub(count)?..];
                let bars: Option<Vec<_>> = window.iter().map(|b| b.src.zip(b.volume)).collect();
                Some(weighted_mean(&bars?))
            },
        );
    }
    for (length, root) in [(2, 1), (3, 1), (4, 2), (10, 3)] {
        check_against(
            || Hma::new(length).unwrap(),
            prices,
            |history| hma(history, usize::try_from(length).unwrap(), root),
        );
    }
    check_against(Vwap::new, traded_in_periods, vwap);
}

#[test]
fn the_averages_keep_their_bits() {
    let prices = prices(454, 500);
    check_bits(Sma::new(14).unwrap(), &prices, 0x3be3_53c3_14b7_c917);
    check_bits(Ema::new(14).unwrap(), &prices, 0xd9eb_a669_a25e_01cc);
    check_bits(Rma::new(14).unwrap(), &prices, 0x5f0e_e3ca_23af_d0c1);
    check_bits(Wma::new(14).unwrap(), &prices, 0x4113_275f_3398_58ef);
    check_bits(Hma::new(14).unwrap(), &prices, 0x26a9_d2f5_ded5_e783);
    check_bits(
        Vwma::new(14).unwrap(),
        &traded(454, 500),
        0x8bec_eb32_4f57_0661,
    );
    check_bits(
        Vwap::new(),
        &traded_in_periods(454, 500),
        0x0f61_3171_ef87_89e8,
    );
}

#[test]
fn lengths_run_from_the_minimum_to_the_cap() {
    check_lengths(1, Sma::new);
    check_lengths(1, Ema::new);
    check_lengths(1, Rma::new);
    check_lengths(1, Wma::new);
    check_lengths(1, Vwma::new);
    check_lengths(2, Hma::new);
}

#[test]
fn the_longest_window_fills_on_its_last_bar() {
    let mut sma = Sma::new(MAX_LENGTH).unwrap();
    let averages: Vec<_> = (1..=MAX_LENGTH)
        .map(|bar| sma.push(Some(f64::from(bar))))
        .collect();
    assert_eq!(averages[9_998], None, "one bar short");
    assert_eq!(averages[9_999], Some(5000.5), "the mean of 1 to 10,000");
}

#[test]
fn a_nan_spoils_only_the_windows_that_hold_it() {
    let averages = run(
        Sma::new(2).unwrap(),
        &[Some(1.0), Some(f64::NAN), Some(3.0), Some(5.0)],
    );
    assert_eq!(averages, [None, None, None, Some(4.0)], "SMA over 2");
}

#[test]
fn an_ema_carries_on_after_a_nan() {
    // A length of 3 gives an `alpha` of 0.5.
    let averages = run(
        Ema::new(3).unwrap(),
        &[Some(2.0), Some(f64::INFINITY), Some(f64::NAN), Some(8.0)],
    );
    assert_eq!(
        averages,
        [Some(2.0), None, None, Some(5.0)],
        "halfway from 2 to 8"
    );
}

#[test]
fn a_sum_too_large_for_a_number_is_missing() {
    let averages = run(
        Sma::new(2).unwrap(),
        &[Some(f64::MAX), Some(f64::MAX), Some(1.0), Some(3.0)],
    );
    assert_eq!(
        averages,
        [None, None, Some(f64::MAX / 2.0), Some(2.0)],
        "the largest number twice, then once"
    );
}

#[test]
fn a_volume_too_large_to_add_up_leaves_no_weighted_average() {
    let bar = VwmaInput {
        src: Some(0.1),
        volume: Some(1e308),
    };
    let averages = run(Vwma::new(2).unwrap(), &[bar; 2]);
    assert_eq!(averages, [None, None], "a volume of 2e308");
}

#[test]
fn an_ema_carries_on_from_an_average_it_gave() {
    // Fill the gaps, so the bar before the split has an average.
    let prices: Vec<Option<f64>> = prices(1, 40).into_iter().map(|p| p.or(Some(1.0))).collect();
    let (before, after) = prices.split_at(25);
    let mut whole = Ema::new(9).unwrap();
    let mut last = None;
    for &price in before {
        last = whole.push(price);
    }
    let mut resumed = Ema::new(9).unwrap();
    resumed.push(last);
    assert_eq!(run(resumed, after), run(whole, after), "the later averages");
}

#[test]
fn a_running_average_takes_the_largest_numbers() {
    // A length of 2 gives an `alpha` of 0.5.
    let largest = Some(f64::MAX);
    let averages = run(Rma::new(2).unwrap(), &[Some(2.0), largest, largest]);
    assert_eq!(
        averages,
        [None, Some(f64::MAX / 2.0), Some(f64::MAX * 0.75)],
        "halfway to the largest number each time"
    );
}

#[test]
fn a_running_average_that_would_overflow_keeps_its_value() {
    let largest = Some(f64::MAX);
    let averages = run(Rma::new(2).unwrap(), &[largest, largest, Some(1.0)]);
    assert_eq!(
        averages,
        [None, None, Some(f64::MAX / 2.0)],
        "a first sum past the largest number leaves that bar out"
    );
}

/// A bar for a VWAP at price `src`.
fn vwap_bar(src: f64, volume: f64, starts_period: bool) -> VwapInput {
    VwapInput {
        src: Some(src),
        volume: Some(volume),
        starts_period,
    }
}

#[test]
fn a_vwap_starts_again_with_each_period() {
    let untraded = VwapInput {
        src: None,
        volume: None,
        starts_period: true,
    };
    let means = run(
        Vwap::new(),
        &[
            vwap_bar(10.0, 1.0, false),
            vwap_bar(20.0, 3.0, false),
            vwap_bar(30.0, 0.0, true),
            vwap_bar(40.0, 2.0, false),
            untraded,
            vwap_bar(50.0, 1.0, false),
        ],
    );
    assert_eq!(
        means,
        [Some(10.0), Some(17.5), None, Some(40.0), None, Some(50.0)],
        "a period can start on a bar without volume or without a price"
    );
}

#[test]
fn a_vwap_leaves_out_a_bar_too_large_for_its_totals() {
    let means = run(
        Vwap::new(),
        &[
            vwap_bar(10.0, 1.0, true),
            vwap_bar(f64::MAX, 2.0, false),
            vwap_bar(20.0, 1.0, false),
        ],
    );
    assert_eq!(means, [Some(10.0), None, Some(15.0)], "the second bar");
}
