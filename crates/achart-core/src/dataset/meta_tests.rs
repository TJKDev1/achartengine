use super::{Dataset, DatasetError, EditError};
use crate::column::{Column, ColumnValues, Timestamp};
use crate::meta::{ColumnMeta, Export, Precision, Unit};
use crate::validity::Validity;
use alloc::borrow::ToOwned;
use alloc::string::{String, ToString};
use alloc::vec;

/// A price column holding `closes`, with `meta`.
fn close(closes: &[f64], meta: ColumnMeta) -> Column {
    let mut column = Column::new("close", ColumnValues::F64(closes.to_vec()));
    column.meta = meta;
    column
}

/// Bars keyed by `t` at times `first`, `first + 1`, …, whose `close` has `meta`.
fn bars(first: i64, closes: &[f64], meta: ColumnMeta) -> Dataset {
    let times = (first..).take(closes.len()).map(Timestamp).collect();
    Dataset::new(
        vec![
            Column::new("t", ColumnValues::Timestamp(times)),
            close(closes, meta),
        ],
        Some("t"),
    )
    .unwrap()
}

fn tick(step: f64) -> ColumnMeta {
    ColumnMeta {
        precision: Precision::Step(step),
        ..ColumnMeta::default()
    }
}

fn licensed() -> ColumnMeta {
    ColumnMeta {
        export: Export::Forbidden,
        ..ColumnMeta::default()
    }
}

#[test]
fn a_step_must_be_a_number_above_zero() {
    let cases = [
        (0.25, true),
        (f64::MIN_POSITIVE, true),
        (0.0, false),
        (-0.0, false),
        (-0.25, false),
        (f64::INFINITY, false),
        (f64::NAN, false),
    ];
    for (step, valid) in cases {
        let result = Dataset::new(vec![close(&[1.0], tick(step))], None);
        let expected = if valid {
            Ok(())
        } else {
            Err(DatasetError::InvalidStep {
                column: "close".to_owned(),
            })
        };
        assert_eq!(result.map(|_| ()), expected, "step {step}");
    }
}

#[test]
fn the_step_is_checked_after_the_bitmaps_and_before_the_key() {
    let mut bad_bitmap = close(&[1.0], tick(0.0));
    bad_bitmap.validity = Some(Validity::from_bools([true, false]));
    assert!(
        matches!(
            Dataset::new(vec![bad_bitmap], None),
            Err(DatasetError::ValidityLengthMismatch { .. })
        ),
        "bitmap before step"
    );
    assert!(
        matches!(
            Dataset::new(vec![close(&[1.0], tick(0.0))], Some("t")),
            Err(DatasetError::InvalidStep { .. })
        ),
        "step before key"
    );
}

#[test]
fn a_dataset_forbids_export_if_any_column_does() {
    let open = |meta: ColumnMeta| {
        let mut column = Column::new("open", ColumnValues::F64(vec![1.0]));
        column.meta = meta;
        column
    };
    let cases = [
        ("no columns", vec![], Export::Allowed),
        (
            "both allow",
            vec![open(ColumnMeta::default()), close(&[1.0], tick(0.5))],
            Export::Allowed,
        ),
        (
            "the first forbids",
            vec![open(licensed()), close(&[1.0], ColumnMeta::default())],
            Export::Forbidden,
        ),
        (
            "the second forbids",
            vec![open(ColumnMeta::default()), close(&[1.0], licensed())],
            Export::Forbidden,
        ),
    ];
    for (case, columns, export) in cases {
        let dataset = Dataset::new(columns, None).unwrap();
        assert_eq!(dataset.export(), export, "{case}");
    }
}

#[test]
fn edits_keep_the_metadata() {
    let usd = ColumnMeta {
        precision: Precision::Decimals(2),
        unit: Unit::Label(String::from("USD")),
        export: Export::Forbidden,
    };
    let mut dataset = bars(1, &[1.0, 2.0], usd.clone());
    dataset.append(&bars(3, &[3.0], usd.clone())).unwrap();
    dataset.update_last(&bars(3, &[4.0], usd.clone())).unwrap();
    dataset.replace(0..1, &bars(1, &[], usd.clone())).unwrap();
    assert_eq!(dataset, bars(2, &[2.0, 4.0], usd.clone()), "the rows");
    assert_eq!(
        dataset.column("close").map(|column| &column.meta),
        Some(&usd),
        "after an append, an update and a delete"
    );
}

#[test]
fn copied_rows_keep_the_metadata() {
    let dataset = bars(1, &[1.0, 2.0, 3.0], licensed());
    let copy = dataset.copy_rows(1..3).unwrap();
    assert_eq!(
        copy.column("close").map(|column| &column.meta),
        Some(&licensed()),
        "rows 1..3"
    );
}

#[test]
fn only_a_reset_changes_the_metadata() {
    let cases = [
        ("a step", tick(0.5)),
        (
            "decimals",
            ColumnMeta {
                precision: Precision::Decimals(2),
                ..ColumnMeta::default()
            },
        ),
        (
            "a unit",
            ColumnMeta {
                unit: Unit::Percent,
                ..ColumnMeta::default()
            },
        ),
        ("an export rule", licensed()),
    ];
    for (case, meta) in cases {
        let mut dataset = bars(1, &[1.0], ColumnMeta::default());
        let before = dataset.clone();
        let row = bars(2, &[2.0], meta);
        assert_eq!(
            dataset.append(&row),
            Err(EditError::ColumnsDiffer),
            "{case}"
        );
        assert_eq!(dataset, before, "{case}: unchanged");
        assert!(
            !dataset.has_same_columns(&row),
            "{case}: not the same columns"
        );
        assert_eq!(dataset.common_prefix(&row), 0, "{case}: no common rows");
    }
}

#[test]
fn metadata_counts_for_equality() {
    assert_ne!(
        bars(1, &[1.0], ColumnMeta::default()),
        bars(1, &[1.0], licensed()),
        "export rule"
    );
}

#[test]
fn invalid_step_message() {
    let error = DatasetError::InvalidStep {
        column: "close".to_owned(),
    };
    assert_eq!(
        error.to_string(),
        "column `close` has a step that isn't a number above 0"
    );
}
