use super::{Dataset, DatasetError};
use crate::column::{Column, ColumnValues, Timestamp};
use crate::validity::Validity;
use alloc::borrow::ToOwned;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

fn times(nanos: &[i64]) -> Column {
    Column::new(
        "t",
        ColumnValues::Timestamp(nanos.iter().copied().map(Timestamp).collect()),
    )
}

/// Bars keyed by `t` with a `close`, missing where it is `None`, with 0 as the placeholder.
fn bars(closes: &[(i64, Option<f64>)]) -> Dataset {
    let keys: Vec<i64> = closes.iter().map(|&(t, _)| t).collect();
    let values = closes
        .iter()
        .map(|&(_, close)| close.unwrap_or(0.0))
        .collect();
    let validity = Validity::from_bools(closes.iter().map(|(_, close)| close.is_some()));
    Dataset::new(
        vec![
            times(&keys),
            Column::with_validity("close", ColumnValues::F64(values), validity),
        ],
        Some("t"),
    )
    .unwrap()
}

fn close_validity(dataset: &Dataset) -> Option<&Validity> {
    dataset.column("close").and_then(|c| c.validity.as_ref())
}

#[test]
fn a_bitmap_must_have_a_row_per_value() {
    let close = Column::with_validity(
        "close",
        ColumnValues::F64(vec![1.0, 2.0]),
        Validity::from_bools([true]),
    );
    assert_eq!(
        Dataset::new(vec![times(&[1, 2]), close], Some("t")),
        Err(DatasetError::ValidityLengthMismatch {
            column: "close".to_owned(),
            expected: 2,
            found: 1,
        }),
        "one bit for two rows"
    );
}

#[test]
fn the_key_must_have_every_value() {
    let key = Column::with_validity(
        "t",
        ColumnValues::Timestamp(vec![Timestamp(1), Timestamp(2), Timestamp(3)]),
        Validity::from_bools([true, true, false]),
    );
    assert_eq!(
        Dataset::new(vec![key.clone()], Some("t")),
        Err(DatasetError::KeyHasMissing {
            column: "t".to_owned(),
            row: 2,
        }),
        "row 2 of the key is missing"
    );
    assert!(
        Dataset::new(vec![key], None).is_ok(),
        "the same column is fine when it isn't the key"
    );
    let full = Column::with_validity(
        "t",
        ColumnValues::Timestamp(vec![Timestamp(1)]),
        Validity::from_bools([true]),
    );
    assert!(
        Dataset::new(vec![full], Some("t")).is_ok(),
        "a key whose bitmap has every row"
    );
}

#[test]
fn a_missing_key_value_is_reported_before_nan_and_order() {
    let key = Column::with_validity(
        "p",
        ColumnValues::F64(vec![3.0, f64::NAN, 1.0]),
        Validity::from_bools([true, true, false]),
    );
    assert_eq!(
        Dataset::new(vec![key], Some("p")),
        Err(DatasetError::KeyHasMissing {
            column: "p".to_owned(),
            row: 2,
        }),
        "missing before NaN and the order"
    );
}

#[test]
fn bitmap_lengths_are_checked_after_column_lengths_and_before_the_key() {
    let short_bitmap = Column::with_validity(
        "close",
        ColumnValues::F64(vec![1.0]),
        Validity::from_bools([]),
    );
    let columns = vec![times(&[1, 2]), short_bitmap.clone()];
    assert!(
        matches!(
            Dataset::new(columns, Some("t")),
            Err(DatasetError::LengthMismatch { .. })
        ),
        "column lengths first"
    );
    let columns = vec![times(&[1]), short_bitmap];
    assert!(
        matches!(
            Dataset::new(columns, Some("x")),
            Err(DatasetError::ValidityLengthMismatch { .. })
        ),
        "then bitmaps, before looking for the key"
    );
}

#[test]
fn a_bitmap_without_missing_rows_is_dropped() {
    let dataset = bars(&[(1, Some(1.5)), (2, Some(2.5))]);
    assert_eq!(close_validity(&dataset), None, "no missing row");
    assert_eq!(
        dataset,
        Dataset::new(
            vec![
                times(&[1, 2]),
                Column::new("close", ColumnValues::F64(vec![1.5, 2.5]))
            ],
            Some("t")
        )
        .unwrap(),
        "equal to the same column built without a bitmap"
    );
    let missing = bars(&[(1, Some(1.5)), (2, None)]);
    assert_eq!(
        close_validity(&missing),
        Some(&Validity::from_bools([true, false])),
        "a missing row keeps the bitmap"
    );
}

#[test]
fn is_valid_reads_the_bitmap() {
    let dataset = bars(&[(1, None), (2, Some(2.5))]);
    let close = dataset.column("close").unwrap();
    assert!(!close.is_valid(0), "row 0 is missing");
    assert!(close.is_valid(1), "row 1 has a value");
    assert!(!close.is_valid(2), "past the end");
    let key = dataset.key().unwrap();
    assert!(key.is_valid(1), "no bitmap: every row has a value");
    assert!(!key.is_valid(2), "no bitmap: past the end");
}

#[test]
fn edits_carry_the_missing_rows() {
    /// A label, the rows to replace, the new rows and the expected dataset.
    type Case = (
        &'static str,
        Range<usize>,
        &'static [(i64, Option<f64>)],
        &'static [(i64, Option<f64>)],
    );
    // Each case edits rows 1, 2 (missing), 3.
    let cases: [Case; 6] = [
        (
            "append a missing row",
            3..3,
            &[(4, None)],
            &[(1, Some(1.5)), (2, None), (3, Some(3.5)), (4, None)],
        ),
        (
            "append a full row",
            3..3,
            &[(4, Some(4.5))],
            &[(1, Some(1.5)), (2, None), (3, Some(3.5)), (4, Some(4.5))],
        ),
        (
            "fill the missing row",
            1..2,
            &[(2, Some(2.5))],
            &[(1, Some(1.5)), (2, Some(2.5)), (3, Some(3.5))],
        ),
        (
            "delete the missing row",
            1..2,
            &[],
            &[(1, Some(1.5)), (3, Some(3.5))],
        ),
        (
            "insert before the missing row",
            1..1,
            &[(1, None), (2, Some(2.5))],
            &[
                (1, Some(1.5)),
                (1, None),
                (2, Some(2.5)),
                (2, None),
                (3, Some(3.5)),
            ],
        ),
        (
            "update the last row to missing",
            2..3,
            &[(3, None)],
            &[(1, Some(1.5)), (2, None), (3, None)],
        ),
    ];
    for (case, rows, with, expected) in cases {
        let mut dataset = bars(&[(1, Some(1.5)), (2, None), (3, Some(3.5))]);
        dataset.replace(rows, &bars(with)).unwrap();
        assert_eq!(dataset, bars(expected), "{case}");
    }
}

#[test]
fn a_missing_row_can_join_a_column_without_a_bitmap() {
    let mut dataset = bars(&[(1, Some(1.5))]);
    assert_eq!(close_validity(&dataset), None, "no bitmap yet");
    dataset.append(&bars(&[(2, None)])).unwrap();
    assert_eq!(
        close_validity(&dataset),
        Some(&Validity::from_bools([true, false])),
        "the old row is valid, the new one missing"
    );
    dataset.update_last(&bars(&[(2, Some(2.5))])).unwrap();
    assert_eq!(close_validity(&dataset), None, "filled again");
}

#[test]
fn copied_rows_keep_their_missing_values() {
    let dataset = bars(&[(1, Some(1.5)), (2, None), (3, Some(3.5))]);
    assert_eq!(
        dataset.copy_rows(1..3),
        Some(bars(&[(2, None), (3, Some(3.5))])),
        "rows 1..3"
    );
    assert_eq!(
        close_validity(&dataset.copy_rows(2..3).unwrap()),
        None,
        "a copy without missing rows drops the bitmap"
    );
}

#[test]
fn a_missing_value_only_matches_a_missing_value() {
    let dataset = bars(&[(1, Some(1.5)), (2, None), (3, Some(3.5))]);
    let cases = [
        (
            bars(&[(1, Some(1.5)), (2, None), (3, Some(3.5))]),
            3,
            "the same rows",
        ),
        (
            bars(&[(1, Some(1.5)), (2, Some(0.0)), (3, Some(3.5))]),
            1,
            "row 1 has a value equal to the missing row's placeholder",
        ),
        (
            bars(&[(1, None), (2, None), (3, Some(3.5))]),
            0,
            "row 0 is missing",
        ),
        (
            bars(&[(1, Some(1.5)), (2, None), (3, None)]),
            2,
            "row 2 is missing",
        ),
    ];
    for (other, prefix, case) in cases {
        assert_eq!(dataset.common_prefix(&other), prefix, "{case}");
        assert_eq!(other.common_prefix(&dataset), prefix, "{case}, reversed");
    }
}

#[test]
fn error_messages() {
    let cases = [
        (
            DatasetError::ValidityLengthMismatch {
                column: "close".to_owned(),
                expected: 3,
                found: 2,
            },
            "column `close` has 3 values, but its validity bitmap has 2 rows",
        ),
        (
            DatasetError::KeyHasMissing {
                column: "t".to_owned(),
                row: 4,
            },
            "key column `t` has no value at row 4",
        ),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message, "message for {error:?}");
    }
}
