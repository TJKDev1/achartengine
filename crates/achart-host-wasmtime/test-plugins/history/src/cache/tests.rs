use achart_sdk::core::{Dataset, Timestamp};

use super::{
    Loaded, bars, covers, decode_bars, decode_ranges, encode_bars, encode_ranges, join,
    overlapping, rows_key,
};

fn range(from: i64, to: i64) -> Loaded {
    Loaded {
        from: Timestamp(from),
        to: Timestamp(to),
    }
}

/// Bars at `times`, each with a close of its time plus a half, so a bar shows where it came
/// from.
fn bars_at(times: &[i32]) -> Dataset {
    let closes = times.iter().map(|&time| f64::from(time) + 0.5).collect();
    let times = times.iter().map(|&time| Timestamp(time.into())).collect();
    bars(times, closes).unwrap()
}

#[test]
fn ranges_cover_a_span_only_without_a_hole() {
    let stored = [range(40, 100), range(100, 110), range(0, 20)];
    for (from, to, expected, case) in [
        (40, 110, true, "two ranges that meet"),
        (50, 60, true, "inside one range"),
        (40, 100, true, "a whole range, whose end is exclusive"),
        (40, 111, false, "past the last range"),
        (10, 50, false, "across the hole from 20 to 40"),
        (20, 40, false, "the hole itself"),
        (0, 20, true, "the range stored last, out of order"),
        (110, 110, true, "an empty span"),
    ] {
        assert_eq!(
            covers(&stored, Timestamp(from), Timestamp(to)),
            expected,
            "{case}"
        );
    }
    assert!(!covers(&[], Timestamp(0), Timestamp(1)), "nothing stored");
}

#[test]
fn only_the_ranges_that_hold_part_of_a_span_are_read() {
    let stored = [range(0, 20), range(40, 100), range(100, 110)];
    assert_eq!(
        overlapping(&stored, Timestamp(20), Timestamp(100)),
        [range(40, 100)],
        "ranges that only touch the span's ends are left out"
    );
    assert_eq!(
        overlapping(&stored, Timestamp(19), Timestamp(101)),
        stored,
        "a time of each is in the span"
    );
}

#[test]
fn joined_ranges_hold_each_bar_once() {
    for (parts, expected, case) in [
        (
            vec![
                (range(40, 100), &[40, 50, 90][..]),
                (range(100, 110), &[100]),
            ],
            &[40, 50, 90, 100][..],
            "ranges that meet",
        ),
        (
            vec![
                (range(40, 110), &[40, 50, 100]),
                (range(40, 100), &[40, 50]),
            ],
            &[40, 50, 100],
            "a range inside another",
        ),
        (
            vec![
                (range(0, 60), &[0, 40, 50]),
                (range(40, 110), &[40, 50, 100]),
            ],
            &[0, 40, 50, 100],
            "ranges that overlap",
        ),
        (
            vec![
                (range(40, 70), &[]),
                (range(20, 50), &[20]),
                (range(70, 90), &[80]),
            ],
            &[20, 80],
            "a range the feed had no bars in",
        ),
    ] {
        let parts = parts
            .into_iter()
            .map(|(range, times)| (range, bars_at(times)))
            .collect();
        assert_eq!(join(parts), Ok(bars_at(expected)), "{case}");
    }
    assert!(join(Vec::new()).is_err(), "nothing to join");
}

#[test]
fn ranges_and_bars_survive_the_store() {
    let ranges = [range(-5, 3), range(i64::MIN, i64::MAX)];
    assert_eq!(decode_ranges(&encode_ranges(&ranges)), Ok(ranges.to_vec()));
    assert_eq!(decode_ranges(&[]), Ok(Vec::new()), "an empty list");
    let stored = bars_at(&[-1, 0, 7]);
    assert_eq!(
        decode_bars(&encode_bars(&stored).unwrap()),
        Ok(stored),
        "bars"
    );
    assert_eq!(
        encode_ranges(&[range(1, 2)]),
        [[1, 0, 0, 0, 0, 0, 0, 0], [2, 0, 0, 0, 0, 0, 0, 0]].concat(),
        "two little-endian words per range"
    );
    assert_eq!(rows_key(range(-5, 3)), "rows/-5/3");
}

#[test]
fn a_damaged_store_is_refused() {
    for (bytes, case) in [
        (vec![0; 15], "a byte short of a range"),
        (vec![0; 24], "half a range more"),
        (vec![0; 16], "a range that ends where it starts"),
    ] {
        assert!(decode_ranges(&bytes).is_err(), "{case}");
    }
    assert!(decode_bars(&[0; 8]).is_err(), "half a bar");
    let out_of_order = [bars_at(&[2]), bars_at(&[1])]
        .iter()
        .map(|bar| encode_bars(bar).unwrap())
        .collect::<Vec<_>>()
        .concat();
    assert!(decode_bars(&out_of_order).is_err(), "bars out of order");
}
