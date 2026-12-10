use achart_sdk::core::{Dataset, Timestamp};

use super::{bars, decode_bars, encode_bars};

/// Bars at `times`, each with a close of its time plus a half, so a bar shows where it came
/// from.
fn bars_at(times: &[i32]) -> Dataset {
    let closes = times.iter().map(|&time| f64::from(time) + 0.5).collect();
    let times = times.iter().map(|&time| Timestamp(time.into())).collect();
    bars(times, closes).unwrap()
}

#[test]
fn bars_survive_the_store() {
    let stored = bars_at(&[-1, 0, 7]);
    assert_eq!(decode_bars(&encode_bars(&stored).unwrap()), Ok(stored));
    assert_eq!(
        encode_bars(&bars_at(&[1])).unwrap(),
        [[1, 0, 0, 0, 0, 0, 0, 0], 1.5_f64.to_le_bytes()].concat(),
        "the time, then the close's bits, little-endian"
    );
    assert_eq!(decode_bars(&[]), Ok(bars_at(&[])), "no bars");
}

#[test]
fn damaged_bars_are_refused() {
    assert!(decode_bars(&[0; 8]).is_err(), "half a bar");
    assert!(decode_bars(&[0; 15]).is_err(), "a byte short of a bar");
    let out_of_order = [bars_at(&[2]), bars_at(&[1])]
        .iter()
        .map(|bar| encode_bars(bar).unwrap())
        .collect::<Vec<_>>()
        .concat();
    assert!(decode_bars(&out_of_order).is_err(), "bars out of order");
}
