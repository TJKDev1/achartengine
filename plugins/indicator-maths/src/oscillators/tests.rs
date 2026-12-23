use super::{Cci, Macd, MacdOutput, Mfi, Roc, Rsi, Stoch, StochOutput};
use crate::Bar;
use crate::test_support::{
    Numbers, bars, check_against, check_bits, check_lengths, check_reference, ema, last, mean,
    prices, reference, reference_bars, run, running_average,
};
use alloc::vec::Vec;

impl Numbers for StochOutput {
    fn numbers(&self) -> Vec<Option<f64>> {
        let Self { k, d } = *self;
        Vec::from([k, d])
    }
}

impl Numbers for MacdOutput {
    fn numbers(&self) -> Vec<Option<f64>> {
        let Self { macd, signal, hist } = *self;
        Vec::from([macd, signal, hist])
    }
}

/// The index as a share: the average gain in the sum of the average gain and loss.
fn rsi(history: &[Option<f64>], length: u32) -> Option<f64> {
    (*history.last()?)?;
    let known: Vec<f64> = history.iter().copied().flatten().collect();
    let changes: Vec<f64> = known.windows(2).map(|pair| pair[1] - pair[0]).collect();
    let average = |moves: Vec<f64>| -> Option<f64> {
        let (first, rest) = moves.split_at_checked(usize::try_from(length).unwrap())?;
        Some(running_average(mean(first), rest, 1.0 / f64::from(length)))
    };
    let gain = average(changes.iter().map(|change| change.max(0.0)).collect())?;
    let loss = average(changes.iter().map(|change| (-change).max(0.0)).collect())?;
    // With no loss it is 100, even when equal prices leave no gain either.
    Some(if loss == 0.0 {
        100.0
    } else {
        100.0 * gain / (gain + loss)
    })
}

/// What `at_bar` gives for the history up to each bar.
fn at_each_bar<T>(history: &[T], at_bar: impl Fn(&[T]) -> Option<f64>) -> Vec<Option<f64>> {
    (1..=history.len())
        .map(|bars| at_bar(&history[..bars]))
        .collect()
}

fn stoch(history: &[Bar], length: usize, k: usize, d: usize) -> StochOutput {
    let places = at_each_bar(history, |history| {
        let highs: Vec<_> = history.iter().map(|bar| bar.high).collect();
        let lows: Vec<_> = history.iter().map(|bar| bar.low).collect();
        let highest = last(&highs, length)?.into_iter().reduce(f64::max)?;
        let lowest = last(&lows, length)?.into_iter().reduce(f64::min)?;
        Some(100.0 * (history.last()?.close? - lowest) / (highest - lowest))
    });
    let ks = at_each_bar(&places, |places| Some(mean(&last(places, k)?)));
    StochOutput {
        k: ks[ks.len() - 1],
        d: last(&ks, d).map(|ks| mean(&ks)),
    }
}

fn macd(history: &[Option<f64>], [fast, slow, signal]: [u32; 3]) -> MacdOutput {
    let differences = at_each_bar(history, |history| {
        Some(ema(history, fast)? - ema(history, slow)?)
    });
    let macd = differences[differences.len() - 1];
    let signal = ema(&differences, signal);
    MacdOutput {
        macd,
        signal,
        hist: macd.zip(signal).map(|(macd, signal)| macd - signal),
    }
}

/// The index, or `None` where equal values leave it at 0 / 0.
fn cci(values: &[f64]) -> Option<f64> {
    let mean_value = mean(values);
    let distances: Vec<f64> = values
        .iter()
        .map(|value| (value - mean_value).abs())
        .collect();
    let index = (values[values.len() - 1] - mean_value) / (0.015 * mean(&distances));
    index.is_finite().then_some(index)
}

/// The share of the rising flow in all of the flow that moved, over the last `length` bars, which
/// need the bar before them.
fn mfi(history: &[Bar], length: usize) -> Option<f64> {
    let window = &history[history.len().checked_sub(length + 1)?..];
    let typical = |bar: &Bar| Some((bar.high? + bar.low? + bar.close?) / 3.0);
    let (mut rising, mut falling) = (0.0, 0.0);
    for pair in window.windows(2) {
        let (before, now) = (typical(&pair[0])?, typical(&pair[1])?);
        let flow = now * pair[1].volume?;
        if now > before {
            rising += flow;
        } else {
            falling += flow;
        }
    }
    Some(100.0 * rising / (rising + falling))
}

#[test]
fn the_oscillators_give_the_reference_values() {
    let closes = reference("close");
    let bars = reference_bars();
    check_reference(Rsi::new(5).unwrap(), &closes, &["rsi_5"]);
    check_reference(Stoch::new(5, 2, 3).unwrap(), &bars, &["stoch_k", "stoch_d"]);
    check_reference(
        Macd::new(3, 7, 4).unwrap(),
        &closes,
        &["macd_macd", "macd_signal", "macd_hist"],
    );
    check_reference(Cci::new(5).unwrap(), &closes, &["cci_5"]);
    check_reference(Mfi::new(5).unwrap(), &bars, &["mfi_5"]);
    check_reference(Roc::new(3).unwrap(), &closes, &["roc_3"]);
}

#[test]
fn each_bar_gives_what_the_whole_history_does() {
    for length in [1_u32, 2, 3, 7] {
        let count = usize::try_from(length).unwrap();
        check_against(
            || Rsi::new(length).unwrap(),
            prices,
            |history| rsi(history, length),
        );
        check_against(
            || Mfi::new(length).unwrap(),
            bars,
            |history| mfi(history, count),
        );
        check_against(
            || Roc::new(length).unwrap(),
            prices,
            |history| {
                let values = last(history, count + 1)?;
                Some(100.0 * (values[count] / values[0] - 1.0))
            },
        );
    }
    for length in [2, 3, 7] {
        check_against(
            || Cci::new(length).unwrap(),
            prices,
            |history| cci(&last(history, usize::try_from(length).unwrap())?),
        );
    }
    for (length, k, d) in [(1, 1, 1), (3, 1, 2), (4, 3, 2)] {
        check_against(
            || Stoch::new(length, k, d).unwrap(),
            bars,
            |history| {
                let [length, k, d] = [length, k, d].map(|count| usize::try_from(count).unwrap());
                stoch(history, length, k, d)
            },
        );
    }
    for lengths in [[1, 2, 3], [3, 8, 4]] {
        let [fast, slow, signal] = lengths;
        check_against(
            || Macd::new(fast, slow, signal).unwrap(),
            prices,
            |history| macd(history, lengths),
        );
    }
}

#[test]
fn the_oscillators_keep_their_bits() {
    let prices = prices(454, 500);
    let bars = bars(454, 500);
    check_bits(Rsi::new(14).unwrap(), &prices, 0x278a_b666_4ba9_8682);
    check_bits(Stoch::new(14, 1, 3).unwrap(), &bars, 0xb4ae_d18f_dc46_e7bf);
    check_bits(
        Macd::new(12, 26, 9).unwrap(),
        &prices,
        0x2f76_c7b5_ace7_8443,
    );
    check_bits(Cci::new(14).unwrap(), &prices, 0xbe2f_d4fc_e0ee_bb4d);
    check_bits(Mfi::new(5).unwrap(), &bars, 0xd8ab_7138_32d2_596d);
    check_bits(Roc::new(5).unwrap(), &prices, 0xdfe9_b967_933a_f803);
}

#[test]
fn lengths_run_from_one_to_the_cap() {
    check_lengths(1, Rsi::new);
    check_lengths(1, |length| Stoch::new(length, 1, 3));
    check_lengths(1, |k| Stoch::new(14, k, 3));
    check_lengths(1, |d| Stoch::new(14, 1, d));
    check_lengths(1, |fast| Macd::new(fast, 26, 9));
    check_lengths(1, |slow| Macd::new(12, slow, 9));
    check_lengths(1, |signal| Macd::new(12, 26, signal));
    check_lengths(1, Cci::new);
    check_lengths(1, Mfi::new);
    check_lengths(1, Roc::new);
}

#[test]
fn an_rsi_is_at_an_end_when_prices_only_move_one_way() {
    let rsi = |closes: [f64; 3]| run(Rsi::new(2).unwrap(), &closes.map(Some))[2];
    assert_eq!(rsi([1.0, 2.0, 3.0]), Some(100.0), "only up");
    assert_eq!(rsi([3.0, 2.0, 1.0]), Some(0.0), "only down");
    assert_eq!(rsi([2.0, 2.0, 2.0]), Some(100.0), "flat");
}

/// A bar whose prices are all `price`.
fn flat_bar(price: f64, volume: f64) -> Bar {
    let price = Some(price);
    Bar {
        open: price,
        high: price,
        low: price,
        close: price,
        volume: Some(volume),
    }
}

#[test]
fn an_mfi_is_at_an_end_when_prices_only_move_one_way() {
    let mfi = |bars: [Bar; 3]| run(Mfi::new(2).unwrap(), &bars)[2];
    let up = [1.0, 2.0, 3.0].map(|price| flat_bar(price, 5.0));
    let down = [3.0, 2.0, 1.0].map(|price| flat_bar(price, 5.0));
    let flat = [2.0; 3].map(|price| flat_bar(price, 5.0));
    let untraded = [1.0, 2.0, 1.0].map(|price| flat_bar(price, 0.0));
    assert_eq!(mfi(up), Some(100.0), "only up");
    assert_eq!(mfi(down), Some(0.0), "only down");
    assert_eq!(mfi(flat), Some(50.0), "flat");
    assert_eq!(mfi(untraded), Some(50.0), "no volume");
    // The same price again counts as neither: only the rise from 1 to 2 flows.
    let paused = [1.0, 2.0, 2.0].map(|price| flat_bar(price, 5.0));
    assert_eq!(mfi(paused), Some(100.0), "up, then flat");
}

#[test]
fn a_flat_market_has_no_place_in_its_range() {
    let bars = [1.0, 1.0, 2.0].map(|price| flat_bar(price, 1.0));
    let outputs = run(Stoch::new(2, 1, 1).unwrap(), &bars);
    let missing = StochOutput::default();
    let top = StochOutput {
        k: Some(100.0),
        d: Some(100.0),
    };
    assert_eq!(outputs, [missing, missing, top], "flat, then up");
}

#[test]
fn a_close_at_the_high_is_exactly_at_the_top() {
    let bars: Vec<Bar> = bars(7, 200)
        .into_iter()
        .map(|bar| Bar {
            close: bar.high,
            ..bar
        })
        .collect();
    for (bar, output) in bars.iter().zip(run(Stoch::new(1, 1, 1).unwrap(), &bars)) {
        let top = bar.high.and(bar.low).map(|_| 100.0);
        assert_eq!(output.k, top, "{bar:?}");
    }
}

#[test]
fn a_range_or_a_sum_too_large_for_a_number_gives_no_index() {
    let wide = Bar {
        high: Some(1e308),
        low: Some(-1e308),
        close: Some(0.0),
        ..Bar::default()
    };
    let places = run(Stoch::new(1, 1, 1).unwrap(), &[wide]);
    assert_eq!(places, [StochOutput::default()], "a range of 2e308");

    let indices = run(Cci::new(2).unwrap(), &[Some(-1e308), Some(1e308)]);
    assert_eq!(indices, [None, None], "distances that add up to 2e308");

    // Three bars that move one way with a flow of 1e308 or so each, and one that moves the other.
    let volume = 4e307;
    let rising = [1.0, 2.0, 3.0, 4.0, 3.0].map(|price| flat_bar(price, volume));
    assert_eq!(
        run(Mfi::new(4).unwrap(), &rising)[4],
        None,
        "a rising flow past the largest number"
    );
    let falling = [5.0, 4.0, 3.0, 2.0, 3.0].map(|price| flat_bar(price, volume));
    assert_eq!(
        run(Mfi::new(4).unwrap(), &falling)[4],
        None,
        "a falling flow past the largest number"
    );
}

#[test]
fn a_flat_window_has_no_cci() {
    // The rounded mean of twenty times this price isn't the price.
    let price = Some(0.01);
    let outputs = run(Cci::new(20).unwrap(), &[price; 25]);
    assert_eq!(outputs, [None; 25], "equal prices");
}

#[test]
fn a_change_from_0_has_no_rate() {
    let rates = run(Roc::new(1).unwrap(), &[Some(0.0), Some(1.0), Some(3.0)]);
    assert_eq!(rates, [None, None, Some(200.0)], "from 0 and from 1");
}
