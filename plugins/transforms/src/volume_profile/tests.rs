use super::{
    LARGEST_ROW, MAX_ROWS, RowRange, VolumeProfile, ceil, floor, resize_volumes, row_as_f64,
    rows_per_row,
};
use crate::test_support::{Row, bars, describe, meta_of, script, with_meta, with_missing};
use achart_core::{
    Change, Column, ColumnMeta, ColumnType, ColumnValues, ConnectError, Context, Dataset, Graph,
    Input, Licence, LicenceRule, Node, NodeId, Precision, Rng, Schema, Timestamp, Unit,
};
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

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
    let profile = graph.add_node(Box::new(profile), describe("profile"));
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

/// The profile's rows as `(low, high, volume)` bit patterns, so `-0.0` and `0.0` or 1-ULP
/// rounding differences fail equality.
fn row_bits(profile: &Dataset) -> Vec<(u64, u64, u64)> {
    rows(profile)
        .into_iter()
        .map(|(low, high, volume)| (low.to_bits(), high.to_bits(), volume.to_bits()))
        .collect()
}

/// A profile dataset built directly from `(low, high, volume)` rows, keyed by `low`.
fn profile_rows(entries: &[(f64, f64, f64)]) -> Dataset {
    let lows = entries.iter().map(|&(low, _, _)| low).collect();
    let highs = entries.iter().map(|&(_, high, _)| high).collect();
    let volumes = entries.iter().map(|&(_, _, volume)| volume).collect();
    Dataset::new(
        vec![
            Column::new("low", ColumnValues::F64(lows)),
            Column::new("high", ColumnValues::F64(highs)),
            Column::new("volume", ColumnValues::F64(volumes)),
        ],
        Some("low"),
    )
    .unwrap()
}

/// Records the changes it receives on a price-keyed (`f64`) input.
#[derive(Debug, Default)]
struct PriceProbe {
    seen: Rc<RefCell<Vec<Vec<Change>>>>,
}

impl Node for PriceProbe {
    fn inputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: Vec::new(),
            key: Some(ColumnType::F64),
            tags: Vec::new(),
        }]
    }

    fn outputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, achart_core::NodeError> {
        let [input] = inputs else {
            panic!("PriceProbe has one input, got {}", inputs.len());
        };
        self.seen.borrow_mut().push(input.changes.to_vec());
        Ok(Vec::new())
    }
}

/// A script feeding a `VolumeProfile`, whose output goes to a `PriceProbe`.
struct ProfileGraph {
    graph: Graph,
    source: NodeId,
    profile: NodeId,
    seen: Rc<RefCell<Vec<Vec<Change>>>>,
}

impl ProfileGraph {
    fn new(row_size: f64, batches: impl IntoIterator<Item = Vec<Change>>) -> Self {
        let mut graph = Graph::new();
        let source = graph.add_node(script(batches), describe("source"));
        let profile = graph.add_node(
            Box::new(VolumeProfile::new(row_size).unwrap()),
            describe("profile"),
        );
        let probe = PriceProbe::default();
        let seen = Rc::clone(&probe.seen);
        let probe = graph.add_node(Box::new(probe), describe("probe"));
        graph.connect(source.output(0), profile.input(0)).unwrap();
        graph.connect(profile.output(0), probe.input(0)).unwrap();
        Self {
            graph,
            source,
            profile,
            seen,
        }
    }

    fn step(&mut self) {
        self.graph.wake(self.source);
        self.graph.step(Timestamp(0)).unwrap();
    }

    fn output(&self) -> Option<&Dataset> {
        self.graph.output(self.profile.output(0))
    }

    fn last_sent(&self) -> Vec<Change> {
        self.seen.borrow().last().cloned().unwrap_or_default()
    }

    fn updates(&self) -> usize {
        self.seen.borrow().len()
    }
}

/// Independent textbook full-rebuild reference matching the pre-incremental `Recompute`
/// implementation, returning `(low, high, volume)` as exact `f64` bit patterns.
fn reference_profile(row_size: f64, input: &Dataset) -> Vec<(u64, u64, u64)> {
    let read = |name: &str| {
        let col = input.column(name).unwrap();
        let ColumnValues::F64(vals) = &col.values else {
            panic!("{name} is not f64");
        };
        (col, vals.as_slice())
    };
    let (low_col, lows) = read("low");
    let (high_col, highs) = read("high");
    let (vol_col, vols) = read("volume");
    let mut placed = Vec::new();
    for row in 0..input.row_count() {
        if !(low_col.is_valid(row) && high_col.is_valid(row) && vol_col.is_valid(row)) {
            continue;
        }
        let (low, high, vol) = (lows[row], highs[row], vols[row]);
        if !(low.is_finite() && high.is_finite() && vol.is_finite()) || high < low || vol < 0.0 {
            continue;
        }
        let (Some(first), Some(ceil_hi)) = (floor(low / row_size), ceil(high / row_size)) else {
            continue;
        };
        let last = ceil_hi.saturating_sub(1).max(first);
        placed.push((first, last, low, high, vol));
    }
    let (Some(first), Some(last)) = (
        placed.iter().map(|b| b.0).min(),
        placed.iter().map(|b| b.1).max(),
    ) else {
        return Vec::new();
    };
    let (merged, count) = rows_per_row(first, last).unwrap();
    let grown_size = row_size * row_as_f64(merged);
    let g_first = first.div_euclid(merged);
    let mut totals = vec![0.0; count];
    for (b_first, b_last, low, high, vol) in placed {
        let (bf, bl) = (b_first.div_euclid(merged), b_last.div_euclid(merged));
        let range = high - low;
        for bin in bf..=bl {
            let share = if bf == bl {
                vol
            } else {
                let top = high.min(row_as_f64(bin + 1) * grown_size);
                let bottom = low.max(row_as_f64(bin) * grown_size);
                vol * ((top - bottom) / range).max(0.0)
            };
            totals[usize::try_from(bin - g_first).unwrap()] += share;
        }
    }
    (g_first..)
        .zip(totals)
        .map(|(bin, vol)| {
            let lo = row_as_f64(bin) * grown_size;
            let hi = row_as_f64(bin + 1) * grown_size;
            (lo.to_bits(), hi.to_bits(), vol.to_bits())
        })
        .collect()
}

/// One bar at `time` with `(low, high, volume)`.
fn one_bar(time: i64, low: f64, high: f64, volume: f64) -> Dataset {
    bars(&[(time, low, high, low, high, volume)])
}

/// What a 1.0-row profile sends for `batch` after resetting to a single bar `(1.0, 4.0, 6.0)`
/// at time 0 (giving rows `(1,2,2), (2,3,2), (3,4,2)`).
fn sent_after_seed_bar(batch: Vec<Change>) -> (Vec<Change>, usize) {
    let mut graph = ProfileGraph::new(1.0, [vec![Change::Reset(one_bar(0, 1.0, 4.0, 6.0))], batch]);
    graph.step();
    graph.step();
    (graph.last_sent(), graph.updates())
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
    let node = graph.add_node(Box::new(profile), describe("node"));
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

#[test]
fn appends_inside_and_above_send_only_the_rows_that_changed() {
    let cases = [
        (
            "a bar inside a middle row",
            one_bar(1, 2.2, 2.8, 3.0),
            vec![Change::Revise {
                rows: 1..2,
                with: profile_rows(&[(2.0, 3.0, 5.0)]),
            }],
        ),
        (
            "a bar inside the top row",
            one_bar(1, 3.2, 3.8, 1.0),
            vec![Change::UpdateLast(profile_rows(&[(3.0, 4.0, 3.0)]))],
        ),
        (
            "a bar above the top row with a gap",
            one_bar(1, 5.2, 5.8, 1.0),
            vec![Change::Append(profile_rows(&[
                (4.0, 5.0, 0.0),
                (5.0, 6.0, 1.0),
            ]))],
        ),
        (
            "a bar crossing the top row and above",
            one_bar(1, 3.5, 5.5, 4.0),
            vec![
                Change::UpdateLast(profile_rows(&[(3.0, 4.0, 3.0)])),
                Change::Append(profile_rows(&[(4.0, 5.0, 2.0), (5.0, 6.0, 1.0)])),
            ],
        ),
        (
            "a zero-volume bar above the top widens the profile",
            one_bar(1, 5.5, 5.5, 0.0),
            vec![Change::Append(profile_rows(&[
                (4.0, 5.0, 0.0),
                (5.0, 6.0, 0.0),
            ]))],
        ),
    ];
    for (case, bar, expected) in cases {
        let (sent, updates) = sent_after_seed_bar(vec![Change::Append(bar)]);
        assert_eq!(updates, 2, "{case}");
        assert_eq!(sent, expected, "{case}");
    }
}

#[test]
fn appends_below_send_only_the_lower_rows() {
    let cases = [
        (
            "a bar below the bottom row with a gap",
            one_bar(1, -1.5, -1.5, 2.0),
            vec![Change::Revise {
                rows: 0..0,
                with: profile_rows(&[(-2.0, -1.0, 2.0), (-1.0, 0.0, 0.0), (0.0, 1.0, 0.0)]),
            }],
        ),
        (
            "a bar crossing the bottom row and below",
            one_bar(1, 0.5, 1.5, 2.0),
            vec![Change::Revise {
                rows: 0..1,
                with: profile_rows(&[(0.0, 1.0, 1.0), (1.0, 2.0, 3.0)]),
            }],
        ),
        (
            "a zero-volume bar below the bottom widens the profile",
            one_bar(1, -0.5, -0.5, 0.0),
            vec![Change::Revise {
                rows: 0..0,
                with: profile_rows(&[(-1.0, 0.0, 0.0), (0.0, 1.0, 0.0)]),
            }],
        ),
    ];
    for (case, bar, expected) in cases {
        let (sent, updates) = sent_after_seed_bar(vec![Change::Append(bar)]);
        assert_eq!(updates, 2, "{case}");
        assert_eq!(sent, expected, "{case}");
    }
}

fn revise_rows(rows: core::ops::Range<usize>, entries: &[(f64, f64, f64)]) -> Change {
    Change::Revise {
        rows,
        with: profile_rows(entries),
    }
}

#[test]
fn updates_of_the_last_bar_and_revises_send_minimal_changes() {
    let cases = [
        (
            "forming bar shrinks from the top",
            vec![Change::UpdateLast(one_bar(0, 1.0, 3.0, 4.0))],
            vec![revise_rows(2..3, &[])],
        ),
        (
            "forming bar shrinks from the bottom",
            vec![Change::UpdateLast(one_bar(0, 2.0, 4.0, 4.0))],
            vec![revise_rows(0..1, &[])],
        ),
        (
            "forming bar moves to a disjoint higher range",
            vec![Change::UpdateLast(one_bar(0, 6.0, 7.0, 5.0))],
            // Removing the old rows carries history (ADR 0044), so the graph turns the append
            // into a revise of no rows at the end.
            vec![
                revise_rows(0..3, &[]),
                revise_rows(0..0, &[(6.0, 7.0, 5.0)]),
            ],
        ),
        (
            "forming bar becomes unplaceable",
            vec![Change::UpdateLast(one_bar(0, f64::NAN, 2.0, 1.0))],
            vec![revise_rows(0..3, &[])],
        ),
        (
            "forming bar updated and next bar appended in one batch",
            vec![
                Change::UpdateLast(one_bar(0, 1.0, 4.0, 9.0)),
                Change::Append(one_bar(1, 3.5, 3.5, 1.0)),
            ],
            vec![revise_rows(
                0..3,
                &[(1.0, 2.0, 3.0), (2.0, 3.0, 3.0), (3.0, 4.0, 4.0)],
            )],
        ),
        (
            "a reset sends a reset",
            vec![Change::Reset(one_bar(0, 5.0, 6.0, 7.0))],
            vec![Change::Reset(profile_rows(&[(5.0, 6.0, 7.0)]))],
        ),
    ];
    for (case, batch, expected) in cases {
        let (sent, updates) = sent_after_seed_bar(batch);
        assert_eq!(updates, 2, "{case}");
        assert_eq!(sent, expected, "{case}");
    }
}

#[test]
fn unchanged_updates_wake_nothing_downstream() {
    let cases = [
        (
            "a zero-volume bar inside the range",
            vec![Change::Append(one_bar(1, 2.5, 2.5, 0.0))],
        ),
        (
            "an unplaceable bar",
            vec![Change::Append(one_bar(1, f64::NAN, 2.0, 1.0))],
        ),
        (
            "an update of the last bar that changes only close",
            vec![Change::UpdateLast(bars(&[(0, 1.0, 4.0, 1.0, 3.5, 6.0)]))],
        ),
        (
            "a revise that leaves the profile identical",
            vec![Change::Revise {
                rows: 0..1,
                with: bars(&[(0, 1.5, 4.0, 1.0, 2.5, 6.0)]),
            }],
        ),
    ];
    for (case, batch) in cases {
        let (_, updates) = sent_after_seed_bar(batch);
        assert_eq!(updates, 1, "{case}: probe should not wake on step 2");
    }
}

#[test]
fn empty_profile_transitions_send_appends_and_skip_noop_batches() {
    let mut graph = ProfileGraph::new(
        1.0,
        [
            vec![Change::Reset(bars_of(&[]))],
            vec![Change::Append(one_bar(0, f64::NAN, 1.0, 1.0))],
            vec![Change::UpdateLast(one_bar(0, 1.5, 1.5, 4.0))],
            vec![Change::Revise {
                rows: 0..1,
                with: bars_of(&[]),
            }],
            vec![Change::Revise {
                rows: 0..0,
                with: one_bar(0, f64::NAN, 1.0, 1.0),
            }],
            vec![Change::Revise {
                rows: 0..1,
                with: one_bar(0, 2.5, 2.5, 3.0),
            }],
        ],
    );
    graph.step();
    assert_eq!(graph.last_sent(), vec![Change::Reset(profile_rows(&[]))]);
    graph.step();
    assert_eq!(graph.updates(), 1, "unplaceable append wakes nothing");
    graph.step();
    assert_eq!(
        graph.last_sent(),
        vec![Change::Append(profile_rows(&[(1.0, 2.0, 4.0)]))],
        "first placeable bar via UpdateLast appends"
    );
    graph.step();
    assert_eq!(
        graph.last_sent(),
        vec![Change::Revise {
            rows: 0..1,
            with: profile_rows(&[]),
        }],
        "deleting the only bar empties the profile"
    );
    let updates_before = graph.updates();
    graph.step();
    assert_eq!(
        graph.updates(),
        updates_before,
        "revise keeping profile empty wakes nothing"
    );
    graph.step();
    // The input revised history, so the graph passes the append on as a revise at the end.
    assert_eq!(
        graph.last_sent(),
        vec![Change::Revise {
            rows: 0..0,
            with: profile_rows(&[(2.0, 3.0, 3.0)]),
        }],
        "revise from empty to non-empty sends the new row"
    );
}

#[test]
fn it_resets_when_it_starts_over() {
    let mut graph = ProfileGraph::new(1.0, [vec![Change::Reset(one_bar(0, 1.0, 2.0, 5.0))]]);
    graph.step();
    graph.graph.disconnect(graph.profile.input(0));
    graph
        .graph
        .connect(graph.source.output(0), graph.profile.input(0))
        .unwrap();
    graph.step();
    assert_eq!(
        graph.last_sent(),
        vec![Change::Reset(profile_rows(&[(1.0, 2.0, 5.0)]))],
        "rewiring the input makes it start over"
    );
    assert_eq!(graph.updates(), 2, "one reset per update");
}

#[test]
fn updating_the_last_bar_avoids_subtraction_rounding_drift() {
    // `(1.0 + 1e16) - 1e16` rounds to `0.0`, losing the `1.0` from bar 0. Restoring the
    // pre-last-bar snapshot keeps the exact `1.0 + 2.0 = 3.0`.
    let mut graph = ProfileGraph::new(
        1.0,
        [
            vec![Change::Reset(bars_of(&[(0.5, 0.5, 1.0), (0.5, 0.5, 1e16)]))],
            vec![Change::UpdateLast(one_bar(1, 0.5, 0.5, 2.0))],
            // Same idea across overflow to `+inf`: restoring `f64::MAX` avoids `inf - inf`.
            vec![Change::Reset(bars_of(&[
                (0.5, 0.5, f64::MAX),
                (0.5, 0.5, f64::MAX),
            ]))],
            vec![Change::UpdateLast(one_bar(1, 0.5, 0.5, 0.0))],
        ],
    );
    graph.step();
    graph.step();
    assert_eq!(
        rows(graph.output().unwrap()),
        [(0.0, 1.0, 3.0)],
        "exact sum after absorbing bar is replaced"
    );
    graph.step();
    assert_eq!(
        rows(graph.output().unwrap()),
        [(0.0, 1.0, f64::INFINITY)],
        "overflowed sum"
    );
    graph.step();
    assert_eq!(
        rows(graph.output().unwrap()),
        [(0.0, 1.0, f64::MAX)],
        "exact f64::MAX restored without subtracting infinity"
    );
}

#[test]
fn negative_zero_volume_matches_full_rebuild_to_the_bit() {
    let mut graph = ProfileGraph::new(
        1.0,
        [
            vec![Change::Reset(one_bar(0, 0.5, 0.5, -0.0))],
            vec![Change::Append(one_bar(1, 0.5, 2.5, -0.0))],
            vec![Change::UpdateLast(one_bar(1, 0.5, 0.5, -0.0))],
        ],
    );
    for (step, expected_input) in [
        bars_of(&[(0.5, 0.5, -0.0)]),
        bars_of(&[(0.5, 0.5, -0.0), (0.5, 2.5, -0.0)]),
        bars_of(&[(0.5, 0.5, -0.0), (0.5, 0.5, -0.0)]),
    ]
    .iter()
    .enumerate()
    {
        graph.step();
        assert_eq!(
            row_bits(graph.output().unwrap()),
            reference_profile(1.0, expected_input),
            "step {step}"
        );
    }
}

/// Calls `VolumeProfile::update` directly with a dataset and changes, returning the output
/// changes from port 0.
fn step_direct(
    node: &mut VolumeProfile,
    dataset: &Dataset,
    changes: &[Change],
    starting_over: bool,
) -> Result<Vec<Change>, achart_core::NodeError> {
    let mut rng = Rng::new(0);
    let mut context = Context::new(Timestamp(0), &mut rng, starting_over);
    let input = Input { dataset, changes };
    let mut outputs = node.update(&mut context, &[input])?;
    Ok(outputs.pop().unwrap_or_default())
}

/// Helper for incrementality test: builds a dataset whose bar 0 is tampered to volume 999.0
/// followed by `tail` bars at times `1..`.
fn tampered_bars(tail: &[(f64, f64, f64)]) -> Dataset {
    let mut all = vec![(0, 1.5, 1.5, 1.5, 1.5, 999.0)];
    for (i, &(low, high, volume)) in tail.iter().enumerate() {
        let time = i64::try_from(i + 1).unwrap();
        all.push((time, low, high, low, high, volume));
    }
    bars(&all)
}

#[test]
fn appends_and_last_bar_updates_do_not_reread_earlier_bars() {
    let mut node = VolumeProfile::new(1.0).unwrap();
    let initial = bars_of(&[(1.5, 1.5, 10.0), (2.5, 2.5, 4.0)]);
    let first = step_direct(&mut node, &initial, &[Change::Reset(initial.clone())], true).unwrap();
    let [Change::Reset(mut output)] = <[Change; 1]>::try_from(first).unwrap() else {
        panic!("expected a single reset");
    };
    let last_ds = tampered_bars(&[
        (2.5, 2.5, 4.0),
        (2.5, 2.5, 3.0),
        (2.5, 2.5, 1.0),
        (2.5, 2.5, 2.0),
    ]);
    let steps = [
        (
            "append in-range",
            tampered_bars(&[(2.5, 2.5, 4.0), (2.5, 2.5, 3.0)]),
            vec![Change::Append(one_bar(2, 2.5, 2.5, 3.0))],
            vec![(1.0, 2.0, 10.0), (2.0, 3.0, 7.0)],
        ),
        (
            "append growing upward",
            tampered_bars(&[(2.5, 2.5, 4.0), (2.5, 2.5, 3.0), (4.5, 4.5, 2.0)]),
            vec![Change::Append(one_bar(3, 4.5, 4.5, 2.0))],
            vec![
                (1.0, 2.0, 10.0),
                (2.0, 3.0, 7.0),
                (3.0, 4.0, 0.0),
                (4.0, 5.0, 2.0),
            ],
        ),
        (
            "update last shrinking upward and growing downward",
            tampered_bars(&[(2.5, 2.5, 4.0), (2.5, 2.5, 3.0), (0.5, 0.5, 5.0)]),
            vec![Change::UpdateLast(one_bar(3, 0.5, 0.5, 5.0))],
            vec![(0.0, 1.0, 5.0), (1.0, 2.0, 10.0), (2.0, 3.0, 7.0)],
        ),
        (
            "update last shrinking downward and appending another bar",
            last_ds.clone(),
            vec![
                Change::UpdateLast(one_bar(3, 2.5, 2.5, 1.0)),
                Change::Append(one_bar(4, 2.5, 2.5, 2.0)),
            ],
            vec![(1.0, 2.0, 10.0), (2.0, 3.0, 10.0)],
        ),
    ];
    for (case, dataset, changes, expected) in steps {
        for change in step_direct(&mut node, &dataset, &changes, false).unwrap() {
            change.apply(&mut output).unwrap();
        }
        assert_eq!(rows(&output), expected, "{case}");
    }
    assert!(
        step_direct(&mut node, &last_ds, &[], false)
            .unwrap()
            .is_empty(),
        "empty changes return nothing"
    );
}

#[test]
fn revising_an_earlier_bar_sends_only_the_changed_middle_row() {
    // Three bars span rows 0..=4; revising bar 0 changes only row 2, so rows 0..2 and 3..5 stay
    // untouched and are not resent.
    let mut graph = ProfileGraph::new(
        1.0,
        [
            vec![Change::Reset(bars_of(&[
                (2.2, 2.8, 1.0),
                (0.2, 0.8, 3.0),
                (4.2, 4.8, 5.0),
            ]))],
            vec![Change::Revise {
                rows: 0..1,
                with: one_bar(0, 2.2, 2.8, 4.0),
            }],
        ],
    );
    graph.step();
    graph.step();
    assert_eq!(
        graph.last_sent(),
        vec![revise_rows(2..3, &[(2.0, 3.0, 4.0)])],
        "only the single revised middle row goes out"
    );
}

#[test]
fn coarsening_grows_and_shrinks_incrementally() {
    let max_rows = f64::from(u32::try_from(MAX_ROWS).unwrap());
    let batches = [
        // Bar 0 stays inside row 0 (`[0, 1)`) at both scale 1 and scale 2 with the exact same
        // volume 4.0, so a shrink from scale 2 -> 1 must still replace row 0's `high` edge.
        vec![Change::Reset(bars_of(&[(0.2, 0.4, 4.0), (5.5, 6.5, 2.0)]))],
        // Forming bar pushes span past MAX_ROWS -> rows_per_row grows 1 -> 2.
        vec![Change::Append(one_bar(2, 10.5, max_rows + 0.5, 10.0))],
        // Forming bar retracts -> rows_per_row shrinks 2 -> 1.
        vec![Change::UpdateLast(one_bar(2, 2.5, 3.5, 6.0))],
        // Append pushes span past 5 * MAX_ROWS -> rows_per_row grows 1 -> 10.
        vec![Change::Append(one_bar(3, 10.5, 5.0 * max_rows + 0.5, 20.0))],
        // Revise removes the extreme bar -> rows_per_row shrinks 10 -> 1.
        vec![Change::Revise {
            rows: 3..4,
            with: bars_of(&[]),
        }],
    ];
    let mut input = bars_of(&[]);
    let mut expected_inputs = Vec::new();
    for batch in &batches {
        for change in batch {
            change.apply(&mut input).unwrap();
        }
        expected_inputs.push(input.clone());
    }
    let mut graph = ProfileGraph::new(1.0, batches);
    for (step, expected_input) in expected_inputs.iter().enumerate() {
        graph.step();
        assert_eq!(
            row_bits(graph.output().unwrap()),
            reference_profile(1.0, expected_input),
            "coarsening step {step}"
        );
    }
}

struct ResizeCase {
    name: &'static str,
    old: (i64, i64),
    initial: &'static [f64],
    new: (i64, i64),
    expected: &'static [f64],
}

fn check_resize(cases: &[ResizeCase]) {
    for c in cases {
        let mut volumes = c.initial.to_vec();
        let old = RowRange {
            first: c.old.0,
            last: c.old.1,
        };
        let new = RowRange {
            first: c.new.0,
            last: c.new.1,
        };
        let new_len = usize::try_from(new.last - new.first + 1).unwrap();
        resize_volumes(&mut volumes, old, new, new_len);
        assert_eq!(volumes, c.expected, "{}", c.name);
    }
}

impl ResizeCase {
    const fn new(
        name: &'static str,
        old: (i64, i64),
        initial: &'static [f64],
        new: (i64, i64),
        expected: &'static [f64],
    ) -> Self {
        Self {
            name,
            old,
            initial,
            new,
            expected,
        }
    }
}

#[test]
fn resize_volumes_handles_shrinks_and_right_growth() {
    check_resize(&[
        ResizeCase::new("same", (5, 7), &[1.0, 2.0, 3.0], (5, 7), &[1.0, 2.0, 3.0]),
        ResizeCase::new(
            "grow right",
            (5, 7),
            &[1.0, 2.0, 3.0],
            (5, 9),
            &[1.0, 2.0, 3.0, 0.0, 0.0],
        ),
        ResizeCase::new(
            "shrink right",
            (5, 7),
            &[1.0, 2.0, 3.0],
            (5, 6),
            &[1.0, 2.0],
        ),
        ResizeCase::new("shrink left", (5, 7), &[1.0, 2.0, 3.0], (6, 7), &[2.0, 3.0]),
        ResizeCase::new(
            "shrink left, grow right",
            (5, 7),
            &[1.0, 2.0, 3.0],
            (6, 8),
            &[2.0, 3.0, 0.0],
        ),
        ResizeCase::new(
            "shrink both",
            (5, 8),
            &[1.0, 2.0, 3.0, 4.0],
            (6, 7),
            &[2.0, 3.0],
        ),
    ]);
}

#[test]
fn resize_volumes_handles_left_growth_and_disjoint_ranges() {
    check_resize(&[
        ResizeCase::new(
            "grow left",
            (5, 7),
            &[1.0, 2.0, 3.0],
            (3, 7),
            &[0.0, 0.0, 1.0, 2.0, 3.0],
        ),
        ResizeCase::new(
            "grow left, shrink right",
            (5, 7),
            &[1.0, 2.0, 3.0],
            (4, 6),
            &[0.0, 1.0, 2.0],
        ),
        ResizeCase::new(
            "grow both",
            (5, 6),
            &[1.0, 2.0],
            (4, 7),
            &[0.0, 1.0, 2.0, 0.0],
        ),
        ResizeCase::new("disjoint right", (5, 6), &[1.0, 2.0], (8, 9), &[0.0, 0.0]),
        ResizeCase::new("disjoint left", (5, 6), &[1.0, 2.0], (1, 2), &[0.0, 0.0]),
        ResizeCase::new("touch right", (5, 6), &[1.0, 2.0], (6, 7), &[2.0, 0.0]),
        ResizeCase::new("touch left", (5, 6), &[1.0, 2.0], (4, 5), &[0.0, 1.0]),
    ]);
}

#[test]
fn errors_for_wrong_input_count_and_handles_extreme_prices() {
    let mut node = VolumeProfile::new(1.0).unwrap();
    let mut rng = Rng::new(0);
    let mut context = Context::new(Timestamp(0), &mut rng, true);
    assert!(node.update(&mut context, &[]).is_err(), "zero inputs");

    let mut huge_node = VolumeProfile::new(1e307).unwrap();
    let wide = bars_of(&[(-1e308, 1e308, 1.0)]);
    assert!(
        step_direct(&mut huge_node, &wide, &[Change::Reset(wide.clone())], true).is_ok(),
        "extreme finite prices"
    );
    let empty_reset = step_direct(&mut node, &bars_of(&[]), &[], true).unwrap();
    assert_eq!(empty_reset, vec![Change::Reset(profile_rows(&[]))]);
}

#[test]
fn rows_near_largest_row_with_colliding_keys_update_cleanly() {
    // Near 2^53, `row_as_f64(row) * 0.3` can round adjacent rows to the same `f64` key.
    let row_size = 0.3;
    let base = (LARGEST_ROW - 10.0) * row_size;
    let step = row_size;
    let batches = [
        vec![Change::Reset(one_bar(0, base, base + 4.0 * step, 10.0))],
        vec![Change::Append(one_bar(
            1,
            base + 2.0 * step,
            base + 8.0 * step,
            20.0,
        ))],
        vec![Change::UpdateLast(one_bar(
            1,
            base + 3.0 * step,
            base + 6.0 * step,
            15.0,
        ))],
    ];
    let mut input = bars_of(&[]);
    let mut expected_inputs = Vec::new();
    for batch in &batches {
        for change in batch {
            change.apply(&mut input).unwrap();
        }
        expected_inputs.push(input.clone());
    }
    let mut graph = ProfileGraph::new(row_size, batches);
    for (idx, expected_input) in expected_inputs.iter().enumerate() {
        graph.step();
        assert_eq!(
            row_bits(graph.output().unwrap()),
            reference_profile(row_size, expected_input),
            "near LARGEST_ROW step {idx}"
        );
    }
}

/// A random number from 0 to `n - 1`.
fn below(rng: &mut Rng, n: usize) -> usize {
    usize::try_from(rng.next_u64() % u64::try_from(n).unwrap()).unwrap()
}

/// The times in the key of `input`.
fn time_values(input: &Dataset) -> Vec<i64> {
    match input.key().map(|key| &key.values) {
        Some(ColumnValues::Timestamp(times)) => times.iter().map(|t| t.0).collect(),
        other => panic!("expected a time key, got {other:?}"),
    }
}

/// Draws a bar at `time` that exercises normal bars, flat bars, zero/negative-zero volume,
/// negative prices, wide swings, invalid values, and missing columns.
fn random_bar_dataset(rng: &mut Rng, time: i64, price_scale: f64) -> Dataset {
    let pick = below(rng, 25);
    let (low, high, volume) = match pick {
        0 => (f64::NAN, 10.0, 5.0),
        1 => (10.0, f64::INFINITY, 5.0),
        2 => (10.0, 20.0, f64::NAN),
        3 => (20.0, 10.0, 5.0),
        4 => (10.0, 20.0, -1.0),
        5 => (1e300, 1e300, 1.0),
        6 => {
            let p = (rng.next_f64() * 2.0 - 1.0) * price_scale;
            (p, p, rng.next_f64() * 100.0)
        }
        7 => {
            let low = (rng.next_f64() * 2.0 - 1.0) * price_scale;
            (low, low + rng.next_f64() * 5.0, 0.0)
        }
        8 => {
            let low = (rng.next_f64() * 2.0 - 1.0) * price_scale;
            (low, low + rng.next_f64() * 5.0, -0.0)
        }
        9 => {
            // Large volume that tests floating-point absorption on UpdateLast.
            let low = (rng.next_f64() * 2.0 - 1.0) * price_scale;
            (low, low + rng.next_f64() * 3.0, 1e15)
        }
        _ => {
            let low = (rng.next_f64() * 2.0 - 1.0) * price_scale;
            let span = rng.next_f64() * (price_scale * 0.25);
            (low, low + span, rng.next_f64() * 500.0)
        }
    };
    let mut ds = one_bar(time, low, high, volume);
    match pick {
        10 => ds = with_missing(&ds, "low", &[0], -9999.0),
        11 => ds = with_missing(&ds, "high", &[0], 9999.0),
        12 => ds = with_missing(&ds, "volume", &[0], 9999.0),
        _ => {}
    }
    ds
}

/// Concatenates bars at `times` into one dataset.
fn random_bars_at(rng: &mut Rng, times: &[i64], price_scale: f64) -> Dataset {
    let mut combined = bars_of(&[]);
    for &time in times {
        let row = random_bar_dataset(rng, time, price_scale);
        combined.append(&row).unwrap();
    }
    combined
}

/// A random change valid for `input`: appends, forming-bar updates, revises, and resets.
fn random_change(rng: &mut Rng, input: &Dataset, price_scale: f64) -> Change {
    let times = time_values(input);
    let len = times.len();
    let next_time = times.last().map_or(1, |last| last + 1);
    match below(rng, 12) {
        0 => {
            let count = below(rng, 8);
            let ts: Vec<i64> = (1..).take(count).collect();
            Change::Reset(random_bars_at(rng, &ts, price_scale))
        }
        1..=5 => {
            let count = 1 + below(rng, 3);
            let ts: Vec<i64> = (next_time..).take(count).collect();
            Change::Append(random_bars_at(rng, &ts, price_scale))
        }
        6..=8 if len > 0 => {
            // Sometimes repeat the exact last bar to test no-op UpdateLast.
            if below(rng, 5) == 0 {
                Change::UpdateLast(input.copy_rows((len - 1)..len).unwrap())
            } else {
                let last = times[len - 1];
                Change::UpdateLast(random_bar_dataset(rng, last, price_scale))
            }
        }
        _ => {
            let start = below(rng, len + 1);
            let end = start + below(rng, len - start + 1);
            let earliest = start.checked_sub(1).map_or(0, |r| times[r]);
            let latest = times.get(end).copied().unwrap_or(earliest + 20);
            let count = below(rng, 4);
            let span = u64::try_from(latest - earliest + 1).unwrap();
            let mut ts: Vec<i64> = (0..count)
                .map(|_| earliest + i64::try_from(rng.next_u64() % span).unwrap())
                .collect();
            ts.sort_unstable();
            Change::Revise {
                rows: start..end,
                with: random_bars_at(rng, &ts, price_scale),
            }
        }
    }
}

/// `steps` batches of 1 to 3 random changes starting with a reset, plus the full input after each
/// batch.
fn random_batches(seed: u64, steps: usize, price_scale: f64) -> (Vec<Vec<Change>>, Vec<Dataset>) {
    let mut rng = Rng::new(seed);
    let mut input = bars_of(&[]);
    let mut batches = Vec::new();
    let mut inputs = Vec::new();
    for step in 0..steps {
        let mut batch = Vec::new();
        for _ in 0..=below(&mut rng, 3) {
            let change = if step == 0 && batch.is_empty() {
                let count = below(&mut rng, 6);
                let ts: Vec<i64> = (1..).take(count).collect();
                Change::Reset(random_bars_at(&mut rng, &ts, price_scale))
            } else {
                random_change(&mut rng, &input, price_scale)
            };
            change.apply(&mut input).unwrap();
            batch.push(change);
        }
        batches.push(batch);
        inputs.push(input.clone());
    }
    (batches, inputs)
}

#[test]
fn streaming_matches_full_rebuild_to_the_bit() {
    let mut appends = 0usize;
    let mut update_lasts = 0usize;
    let mut revises = 0usize;
    for row_size in [0.1_f64, 0.25, 0.3, 1.0, 2.5] {
        for seed in 0..16 {
            let (batches, inputs) = random_batches(seed ^ row_size.to_bits(), 50, 20.0);
            let mut streamed = ProfileGraph::new(row_size, batches);
            for (step, input) in inputs.iter().enumerate() {
                streamed.step();
                let output = streamed.output().unwrap();
                assert_eq!(
                    row_bits(output),
                    reference_profile(row_size, input),
                    "row_size {row_size}, seed {seed}, step {step}"
                );
            }
            for change in streamed.seen.borrow().iter().flatten() {
                match change {
                    Change::Append(_) => appends += 1,
                    Change::UpdateLast(_) => update_lasts += 1,
                    Change::Revise { .. } => revises += 1,
                    Change::Reset(_) => {}
                }
            }
        }
    }
    assert!(appends > 200, "too few appends: {appends}");
    assert!(update_lasts >= 10, "too few update_lasts: {update_lasts}");
    assert!(revises > 500, "too few revises: {revises}");
}

#[test]
fn streaming_across_coarsening_steps_matches_full_rebuild_to_the_bit() {
    // `row_size = 0.01` over prices in `[-120, 120]` spans up to 24,000 base rows, crossing
    // MAX_ROWS (10,000) repeatedly as ranges grow and shrink.
    let row_size = 0.01;
    for seed in 0..12 {
        let (batches, inputs) = random_batches(0xC0A5_E000 + seed, 40, 120.0);
        let mut streamed = ProfileGraph::new(row_size, batches);
        for (step, input) in inputs.iter().enumerate() {
            streamed.step();
            assert_eq!(
                row_bits(streamed.output().unwrap()),
                reference_profile(row_size, input),
                "coarsening seed {seed}, step {step}"
            );
        }
    }
}
