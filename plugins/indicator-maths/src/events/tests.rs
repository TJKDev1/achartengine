use super::{Cross, CrossInput, Crossover, Crossunder, Falling, PivotHigh, PivotLow, Rising};
use crate::test_support::{
    check_against, check_bits, check_lengths, check_reference, last, prices, reference, run,
};
use crate::{Ema, Indicator};
use alloc::vec::Vec;

/// Two series that cross often, each missing on its own bars.
fn pairs(seed: u64, count: usize) -> Vec<CrossInput> {
    prices(seed, count)
        .into_iter()
        .zip(prices(seed + 1000, count))
        .map(|(a, b)| CrossInput { a, b })
        .collect()
}

/// Whole prices from 90 to 110, so equal ones are common.
fn whole_prices(seed: u64, count: usize) -> Vec<Option<f64>> {
    prices(seed, count)
        .into_iter()
        .map(|price| price.map(f64::round))
        .collect()
}

/// `a - b` on the bar before the last and on the last.
fn gaps(history: &[CrossInput]) -> Option<[f64; 2]> {
    let gaps: Vec<_> = history.iter().map(|bar| Some(bar.a? - bar.b?)).collect();
    last(&gaps, 2)?.try_into().ok()
}

/// The last value and the `length` before it.
fn newest_and_rest(history: &[Option<f64>], length: usize) -> Option<(f64, Vec<f64>)> {
    let mut values = last(history, length + 1)?;
    Some((values.pop()?, values))
}

/// The value `right` bars back, and the others from `left` bars before it on.
fn pivot_and_rest(history: &[Option<f64>], left: usize, right: usize) -> Option<(f64, Vec<f64>)> {
    let mut values = last(history, left + right + 1)?;
    Some((values.remove(left), values))
}

fn largest(values: Vec<f64>) -> f64 {
    values.into_iter().fold(f64::NEG_INFINITY, f64::max)
}

fn smallest(values: Vec<f64>) -> f64 {
    values.into_iter().fold(f64::INFINITY, f64::min)
}

#[test]
fn the_events_give_the_reference_values() {
    let closes = reference("close");
    let averages = run(Ema::new(5).unwrap(), &closes);
    let pairs: Vec<CrossInput> = closes
        .iter()
        .zip(averages)
        .map(|(&a, b)| CrossInput { a, b })
        .collect();
    check_reference(Crossover::new(), &pairs, &["crossover"]);
    check_reference(Crossunder::new(), &pairs, &["crossunder"]);
    check_reference(Rising::new(3).unwrap(), &closes, &["rising_3"]);
    check_reference(Falling::new(3).unwrap(), &closes, &["falling_3"]);
    check_reference(
        PivotHigh::new(3, 2).unwrap(),
        &reference("high"),
        &["pivot_high_3_2"],
    );
    check_reference(
        PivotLow::new(3, 2).unwrap(),
        &reference("low"),
        &["pivot_low_3_2"],
    );
}

#[test]
fn each_bar_gives_what_the_whole_history_does() {
    let over = |history: &[CrossInput]| gaps(history).is_some_and(|[a, b]| a <= 0.0 && b > 0.0);
    let under = |history: &[CrossInput]| gaps(history).is_some_and(|[a, b]| a >= 0.0 && b < 0.0);
    check_against(Crossover::new, pairs, over);
    check_against(Crossunder::new, pairs, under);
    check_against(Cross::new, pairs, |history| over(history) || under(history));
    for length in [1_u32, 2, 3] {
        let count = usize::try_from(length).unwrap();
        check_against(
            || Rising::new(length).unwrap(),
            whole_prices,
            |history| {
                newest_and_rest(history, count).is_some_and(|(newest, rest)| newest > largest(rest))
            },
        );
        check_against(
            || Falling::new(length).unwrap(),
            whole_prices,
            |history| {
                newest_and_rest(history, count)
                    .is_some_and(|(newest, rest)| newest < smallest(rest))
            },
        );
    }
    for (left, right) in [(1_u32, 1_u32), (3, 1), (1, 3), (2, 2)] {
        let [before, after] = [left, right].map(|count| usize::try_from(count).unwrap());
        check_against(
            || PivotHigh::new(left, right).unwrap(),
            whole_prices,
            |history| {
                pivot_and_rest(history, before, after)
                    .is_some_and(|(pivot, rest)| pivot > largest(rest))
            },
        );
        check_against(
            || PivotLow::new(left, right).unwrap(),
            whole_prices,
            |history| {
                pivot_and_rest(history, before, after)
                    .is_some_and(|(pivot, rest)| pivot < smallest(rest))
            },
        );
    }
}

#[test]
fn the_events_keep_their_bits() {
    let pairs = pairs(454, 500);
    let prices = whole_prices(454, 500);
    check_bits(Crossover::new(), &pairs, 0xffd1_9c12_1897_5865);
    check_bits(Crossunder::new(), &pairs, 0x2a55_1f6f_1b5b_df85);
    check_bits(Cross::new(), &pairs, 0x6a78_531f_34f0_0405);
    check_bits(Rising::new(3).unwrap(), &prices, 0x0296_79ea_dacd_80c5);
    check_bits(Falling::new(3).unwrap(), &prices, 0x0e2c_1fee_97f7_78b8);
    check_bits(
        PivotHigh::new(3, 2).unwrap(),
        &prices,
        0x2cbb_bc33_a386_22b8,
    );
    check_bits(PivotLow::new(3, 2).unwrap(), &prices, 0x1b9b_9cdb_3ef5_a965);
}

#[test]
fn lengths_run_from_one_to_the_cap() {
    check_lengths(1, Rising::new);
    check_lengths(1, Falling::new);
    check_lengths(1, |left| PivotHigh::new(left, 5));
    check_lengths(1, |right| PivotHigh::new(5, right));
    check_lengths(1, |left| PivotLow::new(left, 5));
    check_lengths(1, |right| PivotLow::new(5, right));
}

/// What `kernel` gives as `a` goes through `values` with `b` at 0.
fn crosses_of_zero<K>(kernel: K, values: &[f64]) -> Vec<bool>
where
    K: Indicator<Input = CrossInput, Output = bool>,
{
    let inputs: Vec<CrossInput> = values
        .iter()
        .map(|&a| CrossInput {
            a: Some(a),
            b: Some(0.0),
        })
        .collect();
    run(kernel, &inputs)
}

#[test]
fn a_cross_can_start_from_equal_values() {
    let values = [0.0, 1.0, 0.0, -1.0, 0.0, 1.0, f64::NAN, -1.0];
    assert_eq!(
        crosses_of_zero(Crossover::new(), &values),
        [false, true, false, false, false, true, false, false],
        "over"
    );
    assert_eq!(
        crosses_of_zero(Crossunder::new(), &values),
        [false, false, false, true, false, false, false, false],
        "under, and not over a gap"
    );
    assert_eq!(
        crosses_of_zero(Cross::new(), &values),
        [false, true, false, true, false, true, false, false],
        "either"
    );
}
