use super::{LARGEST_ROW, MAX_ROWS, VolumeProfile, ceil, floor};
use crate::test_support::{Row, bars, describe, meta_of, script, with_meta, with_missing};
use achart_core::{
    Change, ColumnMeta, ColumnValues, ConnectError, Dataset, Graph, Licence, LicenceRule,
    Precision, Recompute, Recomputed, Rng, Timestamp, Unit,
};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// What a profile with rows `row_size` tall makes of bars with these `(low, high, volume)`,
/// or `None` if the graph reports an error.
fn profile_of(row_size: f64, ranges: &[(f64, f64, f64)]) -> Option<Dataset> {
    profile_of_bars(row_size, bars_of(ranges))
}

/// Bars with these `(low, high, volume)`.
fn bars_of(ranges: &[(f64, f64, f64)]) -> Dataset {
    // A `Row` is (time, open, high, low, close, volume). The profile reads only the high, low
    // and volume, so the open and close repeat the low and high.
    let rows: Vec<Row> = (0..)
        .zip(ranges)
        .map(|(time, &(low, high, volume))| (time, low, high, low, high, volume))
        .collect();
    bars(&rows)
}

/// What a profile with rows `row_size` tall makes of `input`, or `None` if the graph reports an
/// error.
fn profile_of_bars(row_size: f64, input: Dataset) -> Option<Dataset> {
    let mut graph = Graph::new();
    let source = graph.add_node(script([vec![Change::Reset(input)]]), describe("source"));
    let profile = VolumeProfile::new(row_size).unwrap();
    let profile = graph.add_node(Box::new(Recomputed::new(profile)), describe("profile"));
    graph.connect(source.output(0), profile.input(0)).unwrap();
    graph.step(Timestamp(0)).ok()?;
    graph.output(profile.output(0)).cloned()
}

/// The profile's rows as `(low, high, volume)`.
fn rows(profile: &Dataset) -> Vec<(f64, f64, f64)> {
    let [lows, highs, volumes] = ["low", "high", "volume"].map(|name| {
        match profile.column(name).map(|column| &column.values) {
            Some(ColumnValues::F64(values)) => values.clone(),
            other => panic!("no f64 column {name}: {other:?}"),
        }
    });
    lows.into_iter()
        .zip(highs)
        .zip(volumes)
        .map(|((low, high), volume)| (low, high, volume))
        .collect()
}

#[test]
fn the_row_size_must_be_positive_and_finite() {
    for row_size in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(VolumeProfile::new(row_size).is_none(), "{row_size}");
    }
    assert!(VolumeProfile::new(0.25).is_some(), "0.25");
}

#[test]
fn a_bar_spreads_its_volume_over_its_range() {
    // From 0.5 to 2.5: half a row, a whole row and half a row.
    let profile = profile_of(1.0, &[(0.5, 2.5, 4.0)]).unwrap();
    assert_eq!(
        rows(&profile),
        [(0.0, 1.0, 1.0), (1.0, 2.0, 2.0), (2.0, 3.0, 1.0)],
        "a quarter, a half and a quarter of the volume"
    );
    assert_eq!(
        profile.key().map(|key| key.name.as_str()),
        Some("low"),
        "keyed by where each row starts"
    );
}

#[test]
fn bars_add_up_in_the_rows_they_share() {
    let profile = profile_of(1.0, &[(0.0, 2.0, 2.0), (1.2, 1.8, 3.0), (1.5, 1.5, 1.0)]).unwrap();
    assert_eq!(
        rows(&profile),
        [(0.0, 1.0, 1.0), (1.0, 2.0, 5.0)],
        "row 1 has half the first bar and all of the bars inside it"
    );
}

#[test]
fn prices_on_a_row_line_belong_to_the_row_above_them() {
    let cases = [
        (
            (1.0, 2.0, 5.0),
            vec![(1.0, 2.0, 5.0)],
            "a bar that fills one row",
        ),
        (
            (2.0, 2.0, 5.0),
            vec![(2.0, 3.0, 5.0)],
            "a flat bar on a line",
        ),
        (
            (1.0, 3.0, 4.0),
            vec![(1.0, 2.0, 2.0), (2.0, 3.0, 2.0)],
            "a bar that fills two rows",
        ),
    ];
    for (bar, expected, case) in cases {
        assert_eq!(rows(&profile_of(1.0, &[bar]).unwrap()), expected, "{case}");
    }
}

#[test]
fn rows_no_bar_reaches_have_no_volume() {
    let profile = profile_of(1.0, &[(3.5, 3.5, 1.0), (0.5, 0.5, 2.0)]).unwrap();
    assert_eq!(
        rows(&profile),
        [
            (0.0, 1.0, 2.0),
            (1.0, 2.0, 0.0),
            (2.0, 3.0, 0.0),
            (3.0, 4.0, 1.0)
        ],
        "rows 1 and 2 are empty"
    );
}

#[test]
fn a_bar_with_no_volume_still_widens_the_profile() {
    let profile = profile_of(1.0, &[(0.5, 0.5, 2.0), (1.5, 1.5, 0.0)]).unwrap();
    assert_eq!(
        rows(&profile),
        [(0.0, 1.0, 2.0), (1.0, 2.0, 0.0)],
        "the rows reach the bar that traded nothing"
    );
}

#[test]
fn negative_prices_have_rows_too() {
    let profile = profile_of(1.0, &[(-1.5, -0.5, 2.0)]).unwrap();
    assert_eq!(
        rows(&profile),
        [(-2.0, -1.0, 1.0), (-1.0, 0.0, 1.0)],
        "rows below 0 start at multiples of the row size as well"
    );
}

#[test]
fn rows_of_a_fractional_size() {
    let profile = profile_of(0.25, &[(1.0, 1.5, 2.0)]).unwrap();
    assert_eq!(
        rows(&profile),
        [(1.0, 1.25, 1.0), (1.25, 1.5, 1.0)],
        "quarter rows"
    );
}

#[test]
fn bars_it_cant_place_are_left_out() {
    let bad = [
        (f64::NAN, 1.0, 1.0),
        (1.0, f64::INFINITY, 1.0),
        (1.0, 2.0, f64::NAN),
        (2.0, 1.0, 1.0),
        (1.0, 2.0, -1.0),
        (1e300, 1e300, 1.0),
    ];
    for bar in bad {
        let profile = profile_of(1.0, &[bar, (5.5, 5.5, 3.0)]).unwrap();
        assert_eq!(rows(&profile), [(5.0, 6.0, 3.0)], "{bar:?}");
    }
    let empty = profile_of(1.0, &bad).unwrap();
    assert_eq!(rows(&empty), [], "no bar to place");
    assert_eq!(rows(&profile_of(1.0, &[]).unwrap()), [], "no bars at all");
}

#[test]
fn it_needs_highs_lows_and_volumes_and_declares_what_it_makes() {
    let profile = VolumeProfile::new(1.0).unwrap();
    let made = profile_of(1.0, &[(1.0, 2.0, 3.0)]).unwrap();
    assert_eq!(profile.outputs(), [made.schema()], "the output schema");

    let mut columns = bars(&[(0, 1.0, 2.0, 0.5, 1.5, 3.0)]).columns().to_vec();
    columns.retain(|column| column.name != "volume");
    let without_volume = Dataset::new(columns, Some("time")).unwrap();
    let mut graph = Graph::new();
    let source = graph.add_node(
        script([vec![Change::Reset(without_volume)]]),
        describe("source"),
    );
    let node = graph.add_node(Box::new(Recomputed::new(profile)), describe("node"));
    assert!(
        matches!(
            graph.connect(source.output(0), node.input(0)),
            Err(ConnectError::Mismatch { .. })
        ),
        "bars without volumes"
    );
}

#[test]
fn rows_grow_when_the_prices_need_too_many() {
    let max_rows = f64::from(u32::try_from(MAX_ROWS).unwrap());
    let cases = [
        (
            (0.0, max_rows),
            1.0,
            (0.0, max_rows),
            "exactly the most rows",
        ),
        (
            (0.0, max_rows + 0.5),
            2.0,
            (0.0, max_rows + 2.0),
            "one row more",
        ),
        (
            (0.0, 5.0 * max_rows),
            5.0,
            (0.0, 5.0 * max_rows),
            "five times as many",
        ),
        (
            (0.0, 5.0 * max_rows + 0.5),
            10.0,
            (0.0, 5.0 * max_rows + 10.0),
            "past five",
        ),
        (
            (-1.5 * max_rows - 0.5, -0.5),
            2.0,
            (-1.5 * max_rows - 2.0, 0.0),
            "below 0",
        ),
    ];
    for ((low, high), size, (from, to), case) in cases {
        let profile = rows(&profile_of(1.0, &[(low, high, 7.0)]).unwrap());
        let (first, last) = (profile.first().unwrap(), profile.last().unwrap());
        assert_eq!((first.0, last.1), (from, to), "{case}: where the rows run");
        assert!(
            profile
                .iter()
                .all(|row| (row.1 - row.0 - size).abs() < 1e-9),
            "{case}: rows {size} tall"
        );
        let volume: f64 = profile.iter().map(|row| row.2).sum();
        assert!((volume - 7.0).abs() < 1e-9, "{case}: {volume} of 7");
    }
}

#[test]
fn rounding_to_whole_numbers() {
    let cases = [
        (2.5, Some(2), Some(3)),
        (-2.5, Some(-3), Some(-2)),
        (2.0, Some(2), Some(2)),
        (-2.0, Some(-2), Some(-2)),
        (0.0, Some(0), Some(0)),
        (
            LARGEST_ROW,
            Some(9_007_199_254_740_992),
            Some(9_007_199_254_740_992),
        ),
        (LARGEST_ROW * 2.0, None, None),
        (-LARGEST_ROW * 2.0, None, None),
        (f64::NAN, None, None),
    ];
    for (x, down, up) in cases {
        assert_eq!((floor(x), ceil(x)), (down, up), "{x}");
    }
}

#[test]
fn the_profile_keeps_every_bar_s_volume() {
    let mut rng = Rng::new(0x0F11E);
    for case in 0..50 {
        let bars: Vec<(f64, f64, f64)> = (0..20)
            .map(|_| {
                let low = rng.next_f64() * 200.0 - 100.0;
                let high = low + rng.next_f64() * 30.0;
                (low, high, rng.next_f64() * 1000.0)
            })
            .collect();
        let row_size = rng.next_f64() * 5.0 + 0.1;
        let profile = rows(&profile_of(row_size, &bars).unwrap());
        let total: f64 = bars.iter().map(|bar| bar.2).sum();
        let profiled: f64 = profile.iter().map(|row| row.2).sum();
        assert!(
            (total - profiled).abs() <= total * 1e-12,
            "case {case}: {profiled} of {total}"
        );
        assert!(
            profile.iter().all(|row| row.2 >= 0.0),
            "case {case}: a negative volume"
        );
        let lowest = bars.iter().map(|bar| bar.0).fold(f64::INFINITY, f64::min);
        let highest = bars
            .iter()
            .map(|bar| bar.1)
            .fold(f64::NEG_INFINITY, f64::max);
        let (first, last) = (profile.first().unwrap(), profile.last().unwrap());
        assert!(
            first.0 <= lowest && lowest < first.1 && last.0 <= highest && highest <= last.1,
            "case {case}: rows from {} to {} for prices from {lowest} to {highest}",
            first.0,
            last.1
        );
    }
}

#[test]
fn a_bar_with_a_missing_value_is_left_out() {
    let mut input = bars_of(&[(0.5, 2.5, 4.0); 4]);
    // Each placeholder would widen the profile or add volume if it were read.
    for (column, row, placeholder) in [
        ("volume", 1, 1000.0),
        ("low", 2, -1000.0),
        ("high", 3, 1000.0),
    ] {
        input = with_missing(&input, column, &[row], placeholder);
    }
    let profile = profile_of_bars(1.0, input).unwrap();
    assert_eq!(
        rows(&profile),
        [(0.0, 1.0, 1.0), (1.0, 2.0, 2.0), (2.0, 3.0, 1.0)],
        "only the first bar, which has every value"
    );
}

#[test]
fn the_rows_keep_the_metadata_but_steps() {
    let meta = |precision, unit: &str| ColumnMeta {
        precision,
        unit: Unit::Label(String::from(unit)),
        licence: Licence {
            export: LicenceRule::Allowed,
            redistribute: LicenceRule::Forbidden,
        },
    };
    let metas = [
        ("low", meta(Precision::Step(0.25), "USD")),
        ("high", meta(Precision::Decimals(2), "EUR")),
        ("volume", meta(Precision::Step(0.01), "BTC")),
    ];
    let input = with_meta(&bars_of(&[(1.0, 2.0, 4.0)]), &metas);
    let profile = profile_of_bars(0.5, input).unwrap();
    for (name, meta) in &metas {
        assert_eq!(meta_of(&profile, name), meta.derived(), "{name}");
    }
}

#[test]
fn an_empty_profile_keeps_the_metadata_too() {
    let volume = ColumnMeta {
        licence: Licence {
            export: LicenceRule::Allowed,
            redistribute: LicenceRule::Forbidden,
        },
        ..ColumnMeta::default()
    };
    let input = with_meta(&bars_of(&[]), &[("volume", volume.clone())]);
    let profile = profile_of_bars(0.5, input).unwrap();
    assert_eq!(meta_of(&profile, "volume"), volume, "no rows");
}
