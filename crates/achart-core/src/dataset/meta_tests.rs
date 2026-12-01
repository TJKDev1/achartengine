use super::{Dataset, DatasetError, EditError};
use crate::column::{Column, ColumnType, ColumnValues, StrValues, Timestamp};
use crate::meta::{ColumnMeta, Licence, LicenceRule, Precision, Unit};
use crate::validity::Validity;
use alloc::borrow::ToOwned;
use alloc::string::{String, ToString};
use alloc::vec;

/// A price column holding `closes`, with `meta`.
fn close(closes: &[f64], meta: ColumnMeta) -> Column {
    Column::new("close", ColumnValues::F64(closes.to_vec())).with_meta(meta)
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

const NO_EXPORT: Licence = Licence {
    export: LicenceRule::Forbidden,
    redistribute: LicenceRule::Allowed,
};

const NO_REDISTRIBUTION: Licence = Licence {
    export: LicenceRule::Allowed,
    redistribute: LicenceRule::Forbidden,
};

fn licensed(licence: Licence) -> ColumnMeta {
    ColumnMeta {
        licence,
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
fn the_precision_must_fit_the_column_type() {
    let values = [
        ColumnValues::F64(vec![1.0]),
        ColumnValues::I64(vec![1]),
        ColumnValues::Timestamp(vec![Timestamp(1)]),
        ColumnValues::Str(StrValues::from_strs(["a"]).unwrap()),
        ColumnValues::Bool(vec![true]),
    ];
    let precisions = [
        Precision::Auto,
        Precision::Decimals(2),
        Precision::Step(0.25),
        Precision::Step(5.0),
    ];
    for values in values {
        let column_type = values.column_type();
        for precision in precisions {
            let column = Column::new("x", values.clone()).with_meta(ColumnMeta {
                precision,
                ..ColumnMeta::default()
            });
            let fractional = precision == Precision::Step(0.25);
            let expected = if precision == Precision::Auto {
                Ok(())
            } else {
                match column_type {
                    ColumnType::I64 if fractional => Err(DatasetError::FractionalStep {
                        column: "x".to_owned(),
                    }),
                    ColumnType::F64 | ColumnType::I64 => Ok(()),
                    ColumnType::Timestamp | ColumnType::Str | ColumnType::Bool => {
                        Err(DatasetError::PrecisionOnNonNumber {
                            column: "x".to_owned(),
                            column_type,
                        })
                    }
                }
            };
            assert_eq!(
                Dataset::new(vec![column], None).map(|_| ()),
                expected,
                "{column_type:?} with {precision:?}"
            );
        }
    }
}

#[test]
fn the_step_is_checked_before_the_whole_number() {
    let column = Column::new("x", ColumnValues::I64(vec![1])).with_meta(tick(f64::NAN));
    assert_eq!(
        Dataset::new(vec![column], None).map(|_| ()),
        Err(DatasetError::InvalidStep {
            column: "x".to_owned()
        })
    );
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
fn a_dataset_forbids_a_use_if_any_column_does() {
    let open = |meta: ColumnMeta| Column::new("open", ColumnValues::F64(vec![1.0])).with_meta(meta);
    let both = Licence {
        export: LicenceRule::Forbidden,
        redistribute: LicenceRule::Forbidden,
    };
    let cases = [
        ("no columns", vec![], Licence::default()),
        (
            "both allow",
            vec![open(ColumnMeta::default()), close(&[1.0], tick(0.5))],
            Licence::default(),
        ),
        (
            "the first forbids export",
            vec![
                open(licensed(NO_EXPORT)),
                close(&[1.0], ColumnMeta::default()),
            ],
            NO_EXPORT,
        ),
        (
            "the second forbids redistribution",
            vec![
                open(ColumnMeta::default()),
                close(&[1.0], licensed(NO_REDISTRIBUTION)),
            ],
            NO_REDISTRIBUTION,
        ),
        (
            "each forbids one use",
            vec![
                open(licensed(NO_EXPORT)),
                close(&[1.0], licensed(NO_REDISTRIBUTION)),
            ],
            both,
        ),
    ];
    for (case, columns, licence) in cases {
        let dataset = Dataset::new(columns, None).unwrap();
        assert_eq!(dataset.licence(), licence, "{case}");
    }
}

#[test]
fn edits_keep_the_metadata() {
    let usd = ColumnMeta {
        precision: Precision::Decimals(2),
        unit: Unit::Label(String::from("USD")),
        licence: NO_REDISTRIBUTION,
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
    let dataset = bars(1, &[1.0, 2.0, 3.0], licensed(NO_EXPORT));
    let copy = dataset.copy_rows(1..3).unwrap();
    assert_eq!(
        copy.column("close").map(|column| &column.meta),
        Some(&licensed(NO_EXPORT)),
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
        ("an export rule", licensed(NO_EXPORT)),
        ("a redistribution rule", licensed(NO_REDISTRIBUTION)),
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
        bars(1, &[1.0], licensed(NO_REDISTRIBUTION)),
        "redistribution rule"
    );
}

#[test]
fn error_messages() {
    let cases = [
        (
            DatasetError::InvalidStep {
                column: "close".to_owned(),
            },
            "column `close` has a step that isn't finite and above 0",
        ),
        (
            DatasetError::FractionalStep {
                column: "volume".to_owned(),
            },
            "i64 column `volume` has a step that isn't a whole number",
        ),
        (
            DatasetError::PrecisionOnNonNumber {
                column: "symbol".to_owned(),
                column_type: ColumnType::Str,
            },
            "column `symbol` has type Str, which takes no precision",
        ),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message, "{error:?}");
    }
}
