use super::{Dataset, EditError};
use crate::column::{Column, ColumnValues, StrValues, Timestamp};
use alloc::borrow::ToOwned;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

/// Bars keyed by `t`. `close` is `t + 0.5`, so each row's values show which time it came from.
fn bars(times: &[i64]) -> Dataset {
    let closes = times
        .iter()
        .map(|&t| f64::from(i32::try_from(t).unwrap()) + 0.5)
        .collect();
    Dataset::new(
        vec![
            Column::new(
                "t",
                ColumnValues::Timestamp(times.iter().copied().map(Timestamp).collect()),
            ),
            Column::new("close", ColumnValues::F64(closes)),
        ],
        Some("t"),
    )
    .unwrap()
}

#[test]
fn append_adds_rows_at_the_end() {
    let mut dataset = bars(&[1, 2]);
    dataset.append(&bars(&[2, 3, 4])).unwrap();
    assert_eq!(dataset, bars(&[1, 2, 2, 3, 4]), "appended");
    assert_eq!(dataset.row_count(), 5, "row count follows");
}

#[test]
fn update_last_replaces_the_last_row() {
    let mut dataset = bars(&[1, 2, 3]);
    dataset.update_last(&bars(&[4])).unwrap();
    assert_eq!(dataset, bars(&[1, 2, 4]), "last row replaced");
    assert_eq!(dataset.row_count(), 3, "same row count");
}

#[test]
fn update_last_needs_one_row_and_a_last_row() {
    let cases = [
        (bars(&[1]), bars(&[]), EditError::NotOneRow { found: 0 }),
        (bars(&[1]), bars(&[2, 3]), EditError::NotOneRow { found: 2 }),
        (bars(&[]), bars(&[2]), EditError::Empty),
    ];
    for (mut dataset, row, error) in cases {
        let before = dataset.clone();
        assert_eq!(dataset.update_last(&row), Err(error.clone()), "{error}");
        assert_eq!(dataset, before, "{error}: unchanged");
    }
}

#[test]
fn replace_takes_any_number_of_rows_anywhere() {
    // (rows, with, expected)
    let cases: [(Range<usize>, &[i64], &[i64]); 7] = [
        (1..2, &[2, 2, 3], &[1, 2, 2, 3, 3, 4]),
        (1..3, &[], &[1, 4]),
        (0..0, &[0], &[0, 1, 2, 3, 4]),
        (2..2, &[2, 3], &[1, 2, 2, 3, 3, 4]),
        (4..4, &[5, 6], &[1, 2, 3, 4, 5, 6]),
        (0..4, &[7], &[7]),
        (0..4, &[], &[]),
    ];
    for (rows, with, expected) in cases {
        let mut dataset = bars(&[1, 2, 3, 4]);
        dataset.replace(rows.clone(), &bars(with)).unwrap();
        assert_eq!(dataset, bars(expected), "{rows:?} with {with:?}");
        assert_eq!(
            dataset.row_count(),
            expected.len(),
            "{rows:?} with {with:?}: row count"
        );
    }
}

#[test]
fn rows_outside_the_dataset_are_refused() {
    #[expect(
        clippy::reversed_empty_ranges,
        reason = "a range that ends before it starts is the case under test"
    )]
    let backwards = 3..2;
    for rows in [backwards, 0..5, 5..5] {
        let mut dataset = bars(&[1, 2, 3, 4]);
        assert_eq!(
            dataset.replace(rows.clone(), &bars(&[])),
            Err(EditError::RowsOutOfRange {
                rows: rows.clone(),
                row_count: 4
            }),
            "{rows:?}"
        );
    }
}

#[test]
fn new_rows_must_have_the_same_columns_and_key() {
    let t = |name: &str| Column::new(name, ColumnValues::Timestamp(vec![Timestamp(9)]));
    let close = |name: &str| Column::new(name, ColumnValues::F64(vec![9.5]));
    let cases = [
        (
            "renamed column",
            Dataset::new(vec![t("t"), close("last")], Some("t")),
        ),
        (
            "retyped column",
            Dataset::new(
                vec![t("t"), Column::new("close", ColumnValues::I64(vec![9]))],
                Some("t"),
            ),
        ),
        ("no key", Dataset::new(vec![t("t"), close("close")], None)),
        (
            "swapped columns",
            Dataset::new(vec![close("close"), t("t")], Some("t")),
        ),
        ("missing column", Dataset::new(vec![t("t")], Some("t"))),
        (
            "extra column",
            Dataset::new(vec![t("t"), close("close"), close("open")], Some("t")),
        ),
    ];
    for (case, with) in cases {
        let mut dataset = bars(&[1, 2]);
        assert_eq!(
            dataset.append(&with.unwrap()),
            Err(EditError::ColumnsDiffer),
            "{case}"
        );
        assert_eq!(dataset, bars(&[1, 2]), "{case}: unchanged");
    }
}

#[test]
fn new_rows_must_fit_between_their_neighbours() {
    // (rows, with, first row out of order). In the first case 1..2 of [1, 2, 3, 4] becomes
    // [1, 4], giving [1, 1, 4, 3, 4], so row 3 is smaller than the row before it.
    let cases: [(Range<usize>, &[i64], usize); 4] = [
        (1..2, &[1, 4], 3),
        (1..2, &[0], 1),
        (4..4, &[3], 4),
        (0..0, &[5], 1),
    ];
    for (rows, with, row) in cases {
        let mut dataset = bars(&[1, 2, 3, 4]);
        assert_eq!(
            dataset.replace(rows.clone(), &bars(with)),
            Err(EditError::KeyNotSorted { row }),
            "{rows:?} with {with:?}"
        );
        assert_eq!(dataset, bars(&[1, 2, 3, 4]), "{rows:?}: unchanged");
    }
}

#[test]
fn integer_and_float_keys_are_checked_at_the_seams() {
    let keyed = |values: ColumnValues| Dataset::new(vec![Column::new("k", values)], Some("k"));
    let cases = [
        (
            ColumnValues::I64(vec![1, 2]),
            ColumnValues::I64(vec![1]),
            ColumnValues::I64(vec![2]),
        ),
        (
            ColumnValues::F64(vec![1.0, 2.0]),
            ColumnValues::F64(vec![1.5]),
            ColumnValues::F64(vec![2.5]),
        ),
    ];
    for (start, too_small, fits) in cases {
        let mut dataset = keyed(start).unwrap();
        assert_eq!(
            dataset.append(&keyed(too_small).unwrap()),
            Err(EditError::KeyNotSorted { row: 2 }),
            "{dataset:?}: smaller than the last row"
        );
        assert_eq!(dataset.append(&keyed(fits).unwrap()), Ok(()), "{dataset:?}");
    }
}

#[test]
fn rows_without_a_key_go_anywhere() {
    let close = |values: &[f64]| {
        Dataset::new(
            vec![Column::new("close", ColumnValues::F64(values.to_vec()))],
            None,
        )
        .unwrap()
    };
    let mut dataset = close(&[3.0, 1.0]);
    dataset.replace(1..1, &close(&[9.0, 0.0])).unwrap();
    assert_eq!(dataset, close(&[3.0, 9.0, 0.0, 1.0]), "inserted unsorted");
}

#[test]
fn new_strings_join_the_dictionary_and_known_ones_reuse_their_codes() {
    let symbols = |strs: &[&str]| {
        let values = StrValues::from_strs(strs.iter().copied()).unwrap();
        Dataset::new(vec![Column::new("symbol", ColumnValues::Str(values))], None).unwrap()
    };
    let mut dataset = symbols(&["BTC", "ETH"]);
    dataset
        .replace(1..1, &symbols(&["SOL", "BTC", "SOL"]))
        .unwrap();
    let Some(ColumnValues::Str(values)) = dataset.column("symbol").map(|c| &c.values) else {
        panic!("expected a string column, got {dataset:?}");
    };
    assert_eq!(values.dictionary(), ["BTC", "ETH", "SOL"], "dictionary");
    assert_eq!(values.codes(), [0, 2, 0, 2, 1], "codes");
    let decoded: Vec<_> = (0..values.len())
        .filter_map(|row| values.get(row))
        .collect();
    assert_eq!(decoded, ["BTC", "SOL", "BTC", "SOL", "ETH"], "decoded rows");
}

#[test]
fn error_messages() {
    let cases = [
        (
            EditError::RowsOutOfRange {
                rows: 2..5,
                row_count: 4,
            },
            "rows 2..5 are out of range for a dataset of 4 rows",
        ),
        (
            EditError::ColumnsDiffer,
            "the new rows have different columns",
        ),
        (
            EditError::KeyNotSorted { row: 3 },
            "the key would be out of order at row 3",
        ),
        (
            EditError::TooManyStrings {
                column: "symbol".to_owned(),
            },
            "column `symbol` would have too many distinct strings",
        ),
        (
            EditError::NotOneRow { found: 2 },
            "updating the last row needs one row, but got 2",
        ),
        (EditError::Empty, "the dataset has no last row to update"),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message, "message for {error:?}");
    }
}
