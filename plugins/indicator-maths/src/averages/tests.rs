use super::{Ema, Sma};
use crate::test_support::{check_against, check_bits, check_reference, prices, reference, run};
use crate::{Indicator, LengthError, MAX_LENGTH};
use alloc::vec::Vec;

/// The last `length` values of `history`, or `None` if there are fewer or one is missing.
fn window(history: &[Option<f64>], length: usize) -> Option<Vec<f64>> {
    let start = history.len().checked_sub(length)?;
    history[start..].iter().copied().collect()
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / f64::from(u32::try_from(values.len()).unwrap())
}

/// The EMA written out as a weighted sum of every value so far: the newest has weight `alpha`,
/// each older one `1 - alpha` times the next, and the first takes the weight that is left.
fn ema_from_scratch(history: &[Option<f64>], length: u32) -> Option<f64> {
    // A bar with a missing input has no average.
    (*history.last()?)?;
    let alpha = 2.0 / (f64::from(length) + 1.0);
    let known: Vec<f64> = history.iter().copied().flatten().collect();
    let (first, rest) = known.split_first()?;
    let mut weight_left = 1.0;
    let mut average = 0.0;
    for value in rest.iter().rev() {
        average += alpha * weight_left * value;
        weight_left *= 1.0 - alpha;
    }
    Some(average + weight_left * first)
}

#[test]
fn the_averages_give_the_reference_values() {
    let closes = reference("close");
    check_reference(Sma::new(5).unwrap(), &closes, &["sma_5"]);
    check_reference(Ema::new(5).unwrap(), &closes, &["ema_5"]);
}

#[test]
fn each_bar_gives_what_the_whole_history_does() {
    for length in [1_u32, 2, 3, 7] {
        let count = usize::try_from(length).unwrap();
        check_against(
            || Sma::new(length).unwrap(),
            prices,
            |history| Some(mean(&window(history, count)?)),
        );
        check_against(
            || Ema::new(length).unwrap(),
            prices,
            |history| ema_from_scratch(history, length),
        );
    }
}

#[test]
fn the_averages_keep_their_bits() {
    let prices = prices(454, 500);
    check_bits(Sma::new(14).unwrap(), &prices, 0x3be3_53c3_14b7_c917);
    check_bits(Ema::new(14).unwrap(), &prices, 0xd9eb_a669_a25e_01cc);
}

#[test]
fn lengths_run_from_one_to_the_cap() {
    for length in [1, MAX_LENGTH] {
        assert!(Sma::new(length).is_ok(), "an SMA over {length}");
        assert!(Ema::new(length).is_ok(), "an EMA over {length}");
    }
    for got in [0, MAX_LENGTH + 1] {
        let refused = LengthError {
            min: 1,
            max: MAX_LENGTH,
            got,
        };
        assert_eq!(Sma::new(got).unwrap_err(), refused, "an SMA over {got}");
        assert_eq!(Ema::new(got).unwrap_err(), refused, "an EMA over {got}");
    }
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
