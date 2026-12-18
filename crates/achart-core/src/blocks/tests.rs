use super::{BLOCK_SIZE, F64Block, F64Blocks, RowExtremes};
use crate::column::{Column, ColumnValues, StrValues, Timestamp};
use crate::dataset::Dataset;
use crate::validity::Validity;
use alloc::vec;
use alloc::vec::Vec;

fn block(min: f64, max: f64, all_finite: bool) -> F64Block {
    F64Block {
        min,
        max,
        min_offset: 0,
        max_offset: 1,
        all_finite,
    }
}

#[test]
fn all_in_range_checks_finite_flag_and_half_open_bounds() {
    let safe = -10.0..10.0;
    assert!(
        block(-10.0, 9.5, true).all_in_range(&safe),
        "inclusive lower bound and strictly below upper bound"
    );
    assert!(
        !block(-10.0, 10.0, true).all_in_range(&safe),
        "upper bound is exclusive"
    );
    assert!(
        !block(-10.5, 9.5, true).all_in_range(&safe),
        "below lower bound"
    );
    assert!(
        !block(0.0, 1.0, false).all_in_range(&safe),
        "non-finite or missing row in block"
    );
}

fn dataset_with(values: Vec<f64>, validity: Option<Validity>) -> Dataset {
    let len = values.len();
    let times = (0..len)
        .map(|row| Timestamp(i64::try_from(row).unwrap()))
        .collect();
    let column = match validity {
        Some(bitmap) => Column::with_validity("v", ColumnValues::F64(values), bitmap),
        None => Column::new("v", ColumnValues::F64(values)),
    };
    Dataset::new(
        vec![Column::new("t", ColumnValues::Timestamp(times)), column],
        Some("t"),
    )
    .unwrap()
}

#[test]
fn get_handles_huge_indices_without_overflow() {
    let empty = dataset_with(vec![1.0; BLOCK_SIZE - 1], None);
    let empty_blocks = empty.f64_blocks("v").unwrap();
    assert_eq!(empty_blocks.get(usize::MAX / 3), None, "empty MAX/3");
    assert_eq!(empty_blocks.get(usize::MAX), None, "empty MAX");

    let full = dataset_with(vec![1.0; BLOCK_SIZE * 2], None);
    let full_blocks = full.f64_blocks("v").unwrap();
    assert_eq!(full_blocks.get(usize::MAX / 3), None, "non-empty MAX/3");
    assert_eq!(full_blocks.get(usize::MAX), None, "non-empty MAX");
}

#[test]
fn dataset_blocks_track_ties_missing_rows_and_edits() {
    let below = dataset_with(vec![1.0; BLOCK_SIZE - 1], None);
    let below_blocks = below.f64_blocks("v").unwrap();
    assert!(below_blocks.is_empty(), "below one block");
    assert_eq!(below_blocks.get(0), None, "no block 0");
    assert!(
        below.f64_blocks("t").is_none(),
        "non-f64 column returns None"
    );
    assert!(below.f64_blocks("missing").is_none(), "unknown column");

    let mut values = vec![10.0; BLOCK_SIZE * 2 + 3];
    values[5] = 2.0;
    values[20] = 2.0;
    values[12] = 50.0;
    values[30] = 50.0;
    values[BLOCK_SIZE + 7] = f64::NAN;
    values[BLOCK_SIZE + 9] = -3.0;
    values[BLOCK_SIZE + 11] = 40.0;
    let mut bitmap_bits = vec![true; values.len()];
    bitmap_bits[BLOCK_SIZE + 2] = false;
    values[BLOCK_SIZE + 2] = -999.0;

    let dataset = dataset_with(values, Some(Validity::from_bools(bitmap_bits)));
    let blocks = dataset.f64_blocks("v").unwrap();
    assert_eq!(blocks.len(), 2, "two full blocks");
    assert!(!blocks.is_empty(), "non-empty");
    assert_eq!(
        blocks.get(0),
        Some(F64Block {
            min: 2.0,
            max: 50.0,
            min_offset: 5,
            max_offset: 12,
            all_finite: true,
        }),
        "block 0 keeps earliest ties and all_finite"
    );
    assert_eq!(
        blocks.get(1),
        Some(F64Block {
            min: -3.0,
            max: 40.0,
            min_offset: 9,
            max_offset: 11,
            all_finite: false,
        }),
        "block 1 skips missing placeholder and NaN"
    );
    assert_eq!(blocks.get(2), None, "out of range block");
}

#[test]
fn dataset_blocks_stay_synced_across_in_place_and_resizing_edits() {
    let mut dataset = dataset_with(
        (0..BLOCK_SIZE * 2 + 3)
            .map(|i| f64::from(u32::try_from(i).unwrap()))
            .collect(),
        None,
    );
    let patch_start = BLOCK_SIZE - 2;
    let patch_end = BLOCK_SIZE + 3;
    let patch_times: Vec<Timestamp> = (patch_start..patch_end)
        .map(|r| Timestamp(i64::try_from(r).unwrap()))
        .collect();
    let patch = Dataset::new(
        vec![
            Column::new("t", ColumnValues::Timestamp(patch_times)),
            Column::new("v", ColumnValues::F64(vec![-8.0, 70.0, 90.0, 1.0, 1.0])),
        ],
        Some("t"),
    )
    .unwrap();
    dataset.replace(patch_start..patch_end, &patch).unwrap();
    let rebuilt = Dataset::new(dataset.columns().to_vec(), Some("t")).unwrap();
    let a = dataset.f64_blocks("v").unwrap();
    let b = rebuilt.f64_blocks("v").unwrap();
    assert_eq!(a.len(), b.len(), "block count matches");
    for i in 0..a.len() {
        assert_eq!(a.get(i), b.get(i), "block {i} matches fresh build");
    }

    let empty = dataset.copy_rows(0..0).unwrap();
    dataset.replace(10..dataset.row_count(), &empty).unwrap();
    assert!(
        dataset.f64_blocks("v").unwrap().is_empty(),
        "shrinking below BLOCK_SIZE leaves no full blocks"
    );
}

#[test]
fn replace_toggling_validity_flips_all_finite() {
    let mut dataset = dataset_with(vec![10.0; BLOCK_SIZE * 2], None);
    assert!(
        dataset.f64_blocks("v").unwrap().get(0).unwrap().all_finite,
        "initially validity is None and all_finite is true"
    );

    // Replace a row with a missing value: validity becomes Some and all_finite becomes false.
    let missing_patch = Dataset::new(
        vec![
            Column::new("t", ColumnValues::Timestamp(vec![Timestamp(5)])),
            Column::with_validity(
                "v",
                ColumnValues::F64(vec![-999.0]),
                Validity::from_bools(vec![false]),
            ),
        ],
        Some("t"),
    )
    .unwrap();
    dataset.replace(5..6, &missing_patch).unwrap();
    assert!(
        dataset.column("v").unwrap().validity.is_some(),
        "column gained a validity bitmap"
    );
    assert!(
        !dataset.f64_blocks("v").unwrap().get(0).unwrap().all_finite,
        "missing row flips all_finite to false"
    );
    assert_blocks_match_fresh(&dataset, "v", "validity None -> Some");

    // Replace that missing row with a finite valid value: validity drops back to None.
    let valid_patch = Dataset::new(
        vec![
            Column::new("t", ColumnValues::Timestamp(vec![Timestamp(5)])),
            Column::new("v", ColumnValues::F64(vec![20.0])),
        ],
        Some("t"),
    )
    .unwrap();
    dataset.replace(5..6, &valid_patch).unwrap();
    assert!(
        dataset.column("v").unwrap().validity.is_none(),
        "validity dropped back to None"
    );
    assert!(
        dataset.f64_blocks("v").unwrap().get(0).unwrap().all_finite,
        "clearing the missing row restores all_finite to true"
    );
    assert_blocks_match_fresh(&dataset, "v", "validity Some -> None");
}

#[test]
fn failed_edits_leave_block_summaries_untouched() {
    let mut dataset = dataset_with(vec![10.0; BLOCK_SIZE * 2], None);
    let snapshot: Vec<F64Block> = (0..dataset.f64_blocks("v").unwrap().len())
        .map(|i| dataset.f64_blocks("v").unwrap().get(i).unwrap())
        .collect();
    let valid_patch = Dataset::new(
        vec![
            Column::new("t", ColumnValues::Timestamp(vec![Timestamp(5)])),
            Column::new("v", ColumnValues::F64(vec![20.0])),
        ],
        Some("t"),
    )
    .unwrap();
    let wrong_schema = Dataset::new(
        vec![
            Column::new("t", ColumnValues::Timestamp(vec![Timestamp(500)])),
            Column::new("other", ColumnValues::F64(vec![999.0])),
        ],
        Some("t"),
    )
    .unwrap();
    assert!(dataset.replace(0..1, &wrong_schema).is_err());
    assert!(dataset.replace(0..BLOCK_SIZE * 5, &valid_patch).is_err());
    assert!(dataset.append(&wrong_schema).is_err());
    assert!(dataset.update_last(&wrong_schema).is_err());
    let after: Vec<F64Block> = (0..dataset.f64_blocks("v").unwrap().len())
        .map(|i| dataset.f64_blocks("v").unwrap().get(i).unwrap())
        .collect();
    assert_eq!(after, snapshot, "failed edits leave blocks untouched");
}

#[test]
fn extremes_in_range_matches_slices_across_boundaries() {
    let len = BLOCK_SIZE * 3 + 5;
    let mut values: Vec<f64> = (0..len)
        .map(|i| f64::from(u32::try_from((i * 17) % 100).unwrap()))
        .collect();
    values[5] = -10.0;
    values[BLOCK_SIZE + 3] = 200.0;
    let ds = dataset_with(values.clone(), None);
    let blocks = ds.f64_blocks("v").unwrap();
    let safe = -1000.0..1000.0;
    assert_eq!(
        blocks.extremes_in_range(&values, 2..BLOCK_SIZE * 2 + 10, &safe),
        Some(RowExtremes {
            min: -10.0,
            min_row: 5,
            max: 200.0,
            max_row: BLOCK_SIZE + 3,
        }),
        "spans head, full block, and tail"
    );
    assert_eq!(
        blocks.extremes_in_range(&values, 0..len, &safe),
        None,
        "trailing unblocked rows return None"
    );
}

fn reference_extremes(values: &[f64], rows: core::ops::Range<usize>) -> Option<RowExtremes> {
    let slice = values.get(rows.clone())?;
    if slice.is_empty() {
        return None;
    }
    let mut extremes = RowExtremes {
        min: f64::INFINITY,
        min_row: 0,
        max: f64::NEG_INFINITY,
        max_row: 0,
    };
    for (offset, &value) in slice.iter().enumerate() {
        let row = rows.start + offset;
        if value < extremes.min {
            extremes.min = value;
            extremes.min_row = row;
        }
        if value > extremes.max {
            extremes.max = value;
            extremes.max_row = row;
        }
    }
    Some(extremes)
}

fn assert_blocks_match_fresh(dataset: &Dataset, column: &str, context: &str) {
    let fresh = Dataset::new(dataset.columns().to_vec(), Some("t")).unwrap();
    let got = dataset.f64_blocks(column).unwrap();
    let expected = fresh.f64_blocks(column).unwrap();
    assert_eq!(got.len(), expected.len(), "{context}: block count");
    assert_eq!(got.is_empty(), expected.is_empty(), "{context}: is_empty");
    for i in 0..=got.len() {
        assert_eq!(got.get(i), expected.get(i), "{context}: block {i}");
    }
}

#[test]
fn all_in_range_and_extremes_in_range_cover_all_alignments_and_edges() {
    let len = BLOCK_SIZE * 3;
    let mut values: Vec<f64> = (0..len)
        .map(|i| match i {
            0 => -0.0,
            1 => 0.0,
            2 => f64::from_bits(1),
            3 => -f64::from_bits(1),
            _ => f64::from(u32::try_from((i * 13) % 11).unwrap()) - 5.0,
        })
        .collect();
    values[BLOCK_SIZE - 1] = -20.0;
    values[BLOCK_SIZE] = -20.0;
    values[BLOCK_SIZE + 5] = 30.0;
    values[BLOCK_SIZE * 2] = 30.0;
    let ds = dataset_with(values.clone(), None);
    let blocks = ds.f64_blocks("v").unwrap();
    let safe = -20.0..30.5;

    assert!(blocks.all_in_range(0..0, &safe), "empty range is in range");
    assert!(blocks.all_in_range(10..10, &safe), "empty non-zero range");
    assert!(blocks.all_in_range(0..len, &safe), "exact full blocks");
    assert!(!blocks.all_in_range(0..len + 1, &safe), "past last block");
    assert_eq!(
        blocks.extremes_in_range(&values, 0..0, &safe),
        None,
        "empty"
    );
    assert_eq!(
        blocks.extremes_in_range(&values, 0..len + 1, &safe),
        None,
        "oob"
    );

    let cuts = [
        0,
        1,
        BLOCK_SIZE - 1,
        BLOCK_SIZE,
        BLOCK_SIZE + 1,
        BLOCK_SIZE * 2 - 1,
        BLOCK_SIZE * 2,
        BLOCK_SIZE * 2 + 1,
        len - 1,
        len,
    ];
    for &start in &cuts {
        for &end in &cuts {
            if start < end {
                assert_eq!(
                    blocks.extremes_in_range(&values, start..end, &safe),
                    reference_extremes(&values, start..end),
                    "range {start}..{end}"
                );
            }
        }
    }
    assert_tight_boundary_rejections(blocks, &values, len);
}

fn assert_tight_boundary_rejections(blocks: F64Blocks<'_>, values: &[f64], len: usize) {
    let tight = -20.0..30.0;
    assert!(blocks.all_in_range(0..BLOCK_SIZE, &tight), "block 0 < 30.0");
    let pos_safe = -5.0..31.0;
    assert!(
        !blocks.all_in_range(0..BLOCK_SIZE, &pos_safe),
        "block 0 has -20.0"
    );
    assert!(
        !blocks.all_in_range(BLOCK_SIZE..BLOCK_SIZE * 2, &tight),
        "bad non-zero start block 1 holds 30.0 == tight.end"
    );
    assert!(
        blocks.all_in_range(BLOCK_SIZE * 2..BLOCK_SIZE * 3, &pos_safe),
        "block 2 alone starts at non-zero offset and stays inside pos_safe"
    );
    assert!(
        blocks.all_in_range(BLOCK_SIZE * 2 + 5..BLOCK_SIZE * 3, &pos_safe),
        "unaligned non-zero rows.start inside block 2 stays inside pos_safe"
    );
    assert_eq!(
        blocks.extremes_in_range(values, 10..BLOCK_SIZE + 5, &tight),
        None,
        "straddling bad second block returns None"
    );
    assert_eq!(
        blocks.extremes_in_range(values, 0..BLOCK_SIZE, &tight),
        reference_extremes(values, 0..BLOCK_SIZE),
        "block 0 alone succeeds"
    );
    for (range, msg) in [
        (BLOCK_SIZE + 1..len, "bad head block"),
        (1..len, "bad interior block"),
        (0..BLOCK_SIZE + 1, "bad tail block"),
        (BLOCK_SIZE + 2..BLOCK_SIZE + 10, "single bad block"),
    ] {
        assert_eq!(
            blocks.extremes_in_range(values, range, &tight),
            None,
            "{msg}"
        );
    }
    assert_eq!(
        blocks.extremes_in_range(values, 1..BLOCK_SIZE, &tight),
        reference_extremes(values, 1..BLOCK_SIZE),
        "aligned end before bad block succeeds"
    );
    assert_eq!(
        blocks.extremes_in_range(values, 1..len, &(-20.0..31.0)),
        reference_extremes(values, 1..len),
        "aligned end at dataset len succeeds"
    );
}

fn make_mixed_rows(times: &[i64], a: &[f64], b: &[f64]) -> Dataset {
    let n = times.len();
    let tags = StrValues::from_strs(core::iter::repeat_n("x", n)).unwrap();
    Dataset::new(
        vec![
            Column::new(
                "t",
                ColumnValues::Timestamp(times.iter().copied().map(Timestamp).collect()),
            ),
            Column::new("flag", ColumnValues::Bool(vec![true; n])),
            Column::new("a", ColumnValues::F64(a.to_vec())),
            Column::new("tag", ColumnValues::Str(tags)),
            Column::new(
                "idx",
                ColumnValues::I64((0..n).map(|i| i64::try_from(i).unwrap()).collect()),
            ),
            Column::new("b", ColumnValues::F64(b.to_vec())),
        ],
        Some("t"),
    )
    .unwrap()
}

#[test]
fn block_table_stays_synced_across_all_edit_kinds_and_mixed_columns() {
    let init_len = BLOCK_SIZE - 1;
    let t0: Vec<i64> = (0..init_len)
        .map(|i| i64::try_from(i * 10).unwrap())
        .collect();
    let a0: Vec<f64> = (0..init_len)
        .map(|i| f64::from(u32::try_from(i).unwrap()))
        .collect();
    let b0: Vec<f64> = a0.iter().map(|&v| -v).collect();
    let mut ds = make_mixed_rows(&t0, &a0, &b0);
    assert!(
        ds.blocks().columns.is_empty(),
        "below BLOCK_SIZE allocates no block columns"
    );
    for non_f64 in ["flag", "tag", "idx"] {
        assert!(
            ds.f64_blocks(non_f64).is_none(),
            "{non_f64} has no f64 blocks"
        );
    }
    assert_blocks_match_fresh(&ds, "a", "init");

    let one = make_mixed_rows(&[i64::try_from(init_len * 10).unwrap()], &[-99.0], &[99.0]);
    ds.append(&one).unwrap();
    assert_eq!(ds.f64_blocks("a").unwrap().len(), 1, "crossed 1 block");
    assert_eq!(
        ds.f64_blocks("a").unwrap().get(0),
        Some(F64Block {
            min: -99.0,
            max: 62.0,
            min_offset: 63,
            max_offset: 62,
            all_finite: true,
        }),
        "column a keeps its own slot 0 summary"
    );
    assert_eq!(
        ds.f64_blocks("b").unwrap().get(0),
        Some(F64Block {
            min: -62.0,
            max: 99.0,
            min_offset: 62,
            max_offset: 63,
            all_finite: true,
        }),
        "column b keeps its own slot 1 summary distinct from column a"
    );
    assert_blocks_match_fresh(&ds, "a", "append to BLOCK_SIZE");
    assert_blocks_match_fresh(&ds, "b", "append to BLOCK_SIZE");
    append_second_batch(&mut ds);
    exercise_revise_and_shrink(&mut ds);
}

fn append_second_batch(ds: &mut Dataset) {
    let extra_len = BLOCK_SIZE + 6;
    let t1: Vec<i64> = (BLOCK_SIZE..BLOCK_SIZE + extra_len)
        .map(|i| i64::try_from(i * 10).unwrap())
        .collect();
    let a1: Vec<f64> = (0..extra_len)
        .map(|i| {
            if i == 10 {
                f64::NAN
            } else {
                f64::from(u32::try_from(i).unwrap())
            }
        })
        .collect();
    let b1: Vec<f64> = (0..extra_len)
        .map(|i| {
            if i == 20 {
                f64::INFINITY
            } else {
                f64::from(u32::try_from(i * 2).unwrap())
            }
        })
        .collect();
    ds.append(&make_mixed_rows(&t1, &a1, &b1)).unwrap();
    assert_blocks_match_fresh(ds, "a", "append past 2 blocks");
    assert_blocks_match_fresh(ds, "b", "append past 2 blocks");
}

fn exercise_revise_and_shrink(ds: &mut Dataset) {
    let last_t = i64::try_from((ds.row_count() - 1) * 10).unwrap();
    ds.update_last(&make_mixed_rows(&[last_t], &[500.0], &[-500.0]))
        .unwrap();
    assert_blocks_match_fresh(ds, "a", "update_last in tail");

    let (ps, pe) = (BLOCK_SIZE - 1, BLOCK_SIZE + 12);
    let tp: Vec<i64> = (ps..pe).map(|i| i64::try_from(i * 10).unwrap()).collect();
    ds.replace(
        ps..pe,
        &make_mixed_rows(&tp, &vec![42.0; pe - ps], &vec![-42.0; pe - ps]),
    )
    .unwrap();
    assert_blocks_match_fresh(ds, "a", "in-place revise across boundary");
    assert_blocks_match_fresh(ds, "b", "in-place revise across boundary");

    let older = make_mixed_rows(&[-30, -20, -10], &[1.0, 2.0, 3.0], &[4.0, 5.0, 6.0]);
    ds.replace(0..0, &older).unwrap();
    assert_blocks_match_fresh(ds, "a", "growing revise at start");

    let empty = ds.copy_rows(0..0).unwrap();
    ds.replace(10..30, &empty).unwrap();
    assert_blocks_match_fresh(ds, "a", "shrinking revise in middle");

    let slice = ds.copy_rows(5..5 + BLOCK_SIZE + 3).unwrap();
    assert_blocks_match_fresh(&slice, "a", "copy_rows slice");
    assert_blocks_match_fresh(&slice, "b", "copy_rows slice");

    ds.replace(BLOCK_SIZE - 5..ds.row_count(), &empty).unwrap();
    assert!(
        ds.blocks().columns.is_empty(),
        "shrinking below BLOCK_SIZE clears columns"
    );
    assert_blocks_match_fresh(ds, "a", "shrunk below BLOCK_SIZE");
}

#[test]
fn dataset_traits_and_equality_hold_with_block_summaries() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Dataset>();
    assert_send_sync::<F64Block>();
    assert_send_sync::<RowExtremes>();
    assert_send_sync::<F64Blocks<'static>>();

    let values: Vec<f64> = (0..BLOCK_SIZE + 4)
        .map(|i| f64::from(u32::try_from(i).unwrap()))
        .collect();
    let a = dataset_with(values, None);
    let b = a.clone();
    assert_eq!(a, b, "cloned dataset compares equal");
    assert_eq!(
        a.f64_blocks("v").unwrap().get(0),
        b.f64_blocks("v").unwrap().get(0),
        "cloned dataset keeps identical block summaries"
    );
    let debug = alloc::format!("{a:?}");
    assert!(
        debug.contains("Dataset") && debug.contains("row_count"),
        "Debug formats Dataset fields cleanly: {debug}"
    );
}
