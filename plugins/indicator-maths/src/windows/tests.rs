use super::{BarsSince, Change, Highest, Linreg, Lowest, Sum};
use crate::test_support::{
    check_against, check_bits, check_lengths, check_reference, last, prices, reference, run,
};
use alloc::vec::Vec;

/// Conditions that are true on about half the bars.
fn conditions(seed: u64, count: usize) -> Vec<bool> {
    prices(seed, count)
        .into_iter()
        .map(|price| price.is_some_and(|price| price > 100.0))
        .collect()
}

/// The line through `ys` from the textbook sums over `x = 0, 1, 2, ...`, at `x`.
fn line_at(ys: &[f64], x: f64) -> f64 {
    let points = || (0_u32..).map(f64::from).zip(ys.iter().copied());
    let n = points().map(|_| 1.0).sum::<f64>();
    let sum_x = points().map(|(x, _)| x).sum::<f64>();
    let sum_y = points().map(|(_, y)| y).sum::<f64>();
    let products = points().map(|(x, y)| x * y).sum::<f64>();
    let squares = points().map(|(x, _)| x * x).sum::<f64>();
    let slope = (n * products - sum_x * sum_y) / (n * squares - sum_x * sum_x);
    (sum_y - slope * sum_x) / n + slope * x
}

#[test]
fn the_windows_give_the_reference_values() {
    let closes = reference("close");
    check_reference(Highest::new(5).unwrap(), &closes, &["highest_5"]);
    check_reference(Lowest::new(5).unwrap(), &closes, &["lowest_5"]);
    check_reference(Sum::new(5).unwrap(), &closes, &["sum_5"]);
    check_reference(Change::new(3).unwrap(), &closes, &["change_3"]);
    check_reference(Linreg::new(6, 0).unwrap(), &closes, &["linreg_6_0"]);
    check_reference(Linreg::new(6, 2).unwrap(), &closes, &["linreg_6_2"]);
    // Only rises of more than 1, so the count gets past a bar or two.
    let rose: Vec<bool> = reference("open")
        .into_iter()
        .zip(closes)
        .map(|bar| matches!(bar, (Some(open), Some(close)) if close > open + 1.0))
        .collect();
    check_reference(BarsSince::new(), &rose, &["bars_since_rose"]);
}

#[test]
fn each_bar_gives_what_the_whole_history_does() {
    for length in [1_u32, 2, 3, 7] {
        let count = usize::try_from(length).unwrap();
        check_against(
            || Highest::new(length).unwrap(),
            prices,
            |history| last(history, count)?.into_iter().reduce(f64::max),
        );
        check_against(
            || Lowest::new(length).unwrap(),
            prices,
            |history| last(history, count)?.into_iter().reduce(f64::min),
        );
        check_against(
            || Sum::new(length).unwrap(),
            prices,
            |history| Some(last(history, count)?.iter().sum()),
        );
        check_against(
            || Change::new(length).unwrap(),
            prices,
            |history| {
                let values = last(history, count + 1)?;
                Some(values[count] - values[0])
            },
        );
    }
    for (length, offset) in [(2_u32, 0_u32), (5, 0), (5, 3), (4, 9)] {
        let count = usize::try_from(length).unwrap();
        let x = f64::from(length) - 1.0 - f64::from(offset);
        check_against(
            || Linreg::new(length, offset).unwrap(),
            prices,
            |history| Some(line_at(&last(history, count)?, x)),
        );
    }
    check_against(BarsSince::new, conditions, |history| {
        let bars_back = history.iter().rev().position(|&condition| condition)?;
        Some(f64::from(u32::try_from(bars_back).unwrap()))
    });
}

#[test]
fn the_windows_keep_their_bits() {
    let prices = prices(454, 500);
    check_bits(Highest::new(14).unwrap(), &prices, 0x577c_f658_139f_a6f5);
    check_bits(Lowest::new(14).unwrap(), &prices, 0x5ee0_e465_6e72_0121);
    check_bits(Sum::new(14).unwrap(), &prices, 0xe1b5_a881_62fa_8290);
    check_bits(Change::new(14).unwrap(), &prices, 0x29b2_58bb_20a5_746b);
    check_bits(Linreg::new(14, 3).unwrap(), &prices, 0xae2c_1880_0021_7f7c);
    check_bits(
        BarsSince::new(),
        &conditions(454, 500),
        0xd69a_ab60_fe1b_1b4a,
    );
}

#[test]
fn lengths_run_from_one_to_the_cap() {
    check_lengths(1, Highest::new);
    check_lengths(1, Lowest::new);
    check_lengths(1, Sum::new);
    check_lengths(1, Change::new);
    check_lengths(1, |length| Linreg::new(length, 0));
    check_lengths(0, |offset| Linreg::new(5, offset));
}

#[test]
fn a_line_needs_two_points() {
    let heights = run(Linreg::new(1, 0).unwrap(), &[Some(1.0), Some(2.0)]);
    assert_eq!(heights, [None, None], "a window of one value");
}

#[test]
fn the_largest_and_smallest_zero_is_the_oldest() {
    let zeros = [Some(0.0), Some(-0.0)];
    let signs = |values: Vec<Option<f64>>| -> Vec<Option<bool>> {
        values
            .into_iter()
            .map(|value| value.map(f64::is_sign_negative))
            .collect()
    };
    let highest = run(Highest::new(2).unwrap(), &zeros);
    let lowest = run(Lowest::new(2).unwrap(), &zeros);
    assert_eq!(signs(highest), [None, Some(false)], "highest of 0 and -0");
    assert_eq!(signs(lowest), [None, Some(false)], "lowest of 0 and -0");
}

#[test]
fn a_result_too_large_for_a_number_is_missing() {
    let sums = run(Sum::new(2).unwrap(), &[Some(f64::MAX), Some(f64::MAX)]);
    assert_eq!(sums, [None, None], "the sum of the largest number twice");
    let changes = run(Change::new(1).unwrap(), &[Some(-f64::MAX), Some(f64::MAX)]);
    assert_eq!(
        changes,
        [None, None],
        "from the lowest number to the highest"
    );
}
