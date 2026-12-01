use super::{read_changes, read_dataset, read_schema, write_changes, write_dataset, write_schema};
use crate::DecodeError;
use crate::read::Reader;
use crate::write::Writer;
use achart_core::{
    Change, Column, ColumnMeta, ColumnSpec, ColumnType, ColumnValues, Dataset, DatasetError,
    Licence, LicenceRule, Precision, Rng, Schema, StrValues, Timestamp, Unit, Validity,
};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

fn encode_dataset(dataset: &Dataset) -> Vec<u8> {
    let mut writer = Writer::new();
    write_dataset(&mut writer, dataset);
    writer.finish().unwrap()
}

fn decode_dataset(bytes: &[u8]) -> Result<Dataset, DecodeError> {
    let mut reader = Reader::new(bytes);
    let dataset = read_dataset(&mut reader)?;
    reader.end()?;
    Ok(dataset)
}

fn encode_changes(changes: &[Change]) -> Vec<u8> {
    let mut writer = Writer::new();
    write_changes(&mut writer, changes);
    writer.finish().unwrap()
}

fn decode_changes(bytes: &[u8]) -> Result<Vec<Change>, DecodeError> {
    let mut reader = Reader::new(bytes);
    let changes = read_changes(&mut reader)?;
    reader.end()?;
    Ok(changes)
}

/// A dataset with a column of every type, keyed by time, two of them with a missing value and
/// two with metadata.
fn every_type() -> Dataset {
    let mut price = Column::with_validity(
        "price",
        ColumnValues::F64(vec![1.5, -0.0, f64::INFINITY]),
        Validity::from_bools([true, false, true]),
    );
    price.meta = ColumnMeta {
        precision: Precision::Step(0.5),
        unit: Unit::Label(String::from("USD")),
        licence: Licence {
            export: LicenceRule::Forbidden,
            redistribute: LicenceRule::Allowed,
        },
    };
    let mut count = Column::new("count", ColumnValues::I64(vec![i64::MIN, 0, i64::MAX]));
    count.meta = ColumnMeta {
        precision: Precision::Decimals(1),
        unit: Unit::Percent,
        licence: Licence {
            export: LicenceRule::Allowed,
            redistribute: LicenceRule::Forbidden,
        },
    };
    Dataset::new(
        vec![
            price,
            count,
            Column::new(
                "time",
                ColumnValues::Timestamp(vec![Timestamp(-5), Timestamp(0), Timestamp(7)]),
            ),
            Column::with_validity(
                "symbol",
                ColumnValues::Str(StrValues::from_strs(["BTC", "ÉTH", "BTC"]).unwrap()),
                Validity::from_bools([false, true, true]),
            ),
            Column::new("open", ColumnValues::Bool(vec![true, false, true])),
        ],
        Some("time"),
    )
    .unwrap()
}

#[test]
fn every_column_type_round_trips() {
    for dataset in [
        every_type(),
        Dataset::new(Vec::new(), None).unwrap(),
        Dataset::new(vec![Column::new("x", ColumnValues::F64(Vec::new()))], None).unwrap(),
    ] {
        let decoded = decode_dataset(&encode_dataset(&dataset)).unwrap();
        assert_eq!(decoded, dataset);
        assert_eq!(
            decoded.key().map(|key| &key.name),
            dataset.key().map(|key| &key.name)
        );
    }
}

#[test]
fn floats_keep_their_bits_and_every_nan_becomes_one() {
    let odd_nan = f64::from_bits(0x7ff8_dead_beef_0001);
    let dataset = Dataset::new(
        vec![Column::new(
            "x",
            ColumnValues::F64(vec![-0.0, odd_nan, -f64::NAN, f64::MIN_POSITIVE / 2.0]),
        )],
        None,
    )
    .unwrap();
    let decoded = decode_dataset(&encode_dataset(&dataset)).unwrap();
    let Some(ColumnValues::F64(values)) = decoded.column("x").map(|column| &column.values) else {
        panic!("expected an f64 column");
    };
    let bits: Vec<u64> = values.iter().map(|value| value.to_bits()).collect();
    let nan = f64::NAN.to_bits();
    assert_eq!(
        bits,
        [
            (-0.0_f64).to_bits(),
            nan,
            nan,
            (f64::MIN_POSITIVE / 2.0).to_bits()
        ]
    );
}

#[test]
fn the_layout_is_fixed() {
    let dataset = Dataset::new(
        vec![
            Column::new("t", ColumnValues::Timestamp(vec![Timestamp(1)])),
            Column::new("s", ColumnValues::Str(StrValues::from_strs(["a"]).unwrap())),
            Column::with_validity(
                "b",
                ColumnValues::Bool(vec![true]),
                Validity::from_bools([false]),
            ),
        ],
        Some("t"),
    )
    .unwrap();
    #[rustfmt::skip]
    let expected = [
        0x92, // [columns, key]
        0x93, // 3 columns
        0x95, 0xa1, b't', 2, 0xc4, 8, 1, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0xc0, // ["t", timestamp, bin 1, nil, nil]
        0x95, 0xa1, b's', 3, 0x92, 0x91, 0xa1, b'a', 0xc4, 4, 0, 0, 0, 0, 0xc0, 0xc0, // ["s", str, [["a"], bin 0], nil, nil]
        0x95, 0xa1, b'b', 4, 0xc4, 1, 1, 0xc4, 1, 0, 0xc0, // ["b", bool, bin true, bin missing, nil]
        0xa1, b't', // key "t"
    ];
    assert_eq!(encode_dataset(&dataset), expected);
}

#[test]
fn the_metadata_layout_is_fixed() {
    let cases: [(ColumnMeta, &[u8]); 5] = [
        (ColumnMeta::default(), &[0xc0]),
        (
            ColumnMeta {
                precision: Precision::Step(0.25),
                unit: Unit::Label(String::from("USD")),
                licence: Licence {
                    export: LicenceRule::Forbidden,
                    redistribute: LicenceRule::Forbidden,
                },
            },
            // [[2, 0.25], [2, "USD"], [1, 1]]
            &[
                0x93, 0x92, 2, 0xcb, 0x3f, 0xd0, 0, 0, 0, 0, 0, 0, 0x92, 2, 0xa3, b'U', b'S', b'D',
                0x92, 1, 1,
            ],
        ),
        (
            ColumnMeta {
                precision: Precision::Decimals(2),
                unit: Unit::Percent,
                licence: Licence::default(),
            },
            // [[1, 2], [1], [0, 0]]
            &[0x93, 0x92, 1, 2, 0x91, 1, 0x92, 0, 0],
        ),
        (
            ColumnMeta {
                licence: Licence {
                    export: LicenceRule::Forbidden,
                    redistribute: LicenceRule::Allowed,
                },
                ..ColumnMeta::default()
            },
            // [[0], [0], [1, 0]]
            &[0x93, 0x91, 0, 0x91, 0, 0x92, 1, 0],
        ),
        (
            ColumnMeta {
                licence: Licence {
                    export: LicenceRule::Allowed,
                    redistribute: LicenceRule::Forbidden,
                },
                ..ColumnMeta::default()
            },
            // [[0], [0], [0, 1]]
            &[0x93, 0x91, 0, 0x91, 0, 0x92, 0, 1],
        ),
    ];
    for (meta, layout) in cases {
        let mut column = Column::new("x", ColumnValues::F64(Vec::new()));
        column.meta = meta.clone();
        let dataset = Dataset::new(vec![column], None).unwrap();
        let expected = with_meta(0, &[0xc4, 0], &[0xc0], layout);
        assert_eq!(encode_dataset(&dataset), expected, "{meta:?}");
        assert_eq!(decode_dataset(&expected), Ok(dataset), "{meta:?} decodes");
    }
}

#[test]
fn the_default_metadata_may_be_spelled_out() {
    let bytes = with_meta(
        0,
        &[0xc4, 0],
        &[0xc0],
        &[0x93, 0x91, 0, 0x91, 0, 0x92, 0, 0],
    );
    let decoded = decode_dataset(&bytes).unwrap();
    assert_eq!(
        decoded.column("x").map(|column| &column.meta),
        Some(&ColumnMeta::default())
    );
}

/// Metadata that doesn't decode: a label, the bytes, what the error expects, and where.
///
/// The metadata starts at byte 9, after the name, the type, an empty bin and a nil bitmap.
const MALFORMED_METADATA: [(&str, &[u8], &str, usize); 15] = [
    (
        "2 fields",
        &[0x92, 0x91, 0, 0x91, 0],
        "a column's metadata: an array of 3 fields, or nil",
        9,
    ),
    (
        "a str",
        &[0xa1, b'a'],
        "a column's metadata: an array of 3 fields, or nil",
        9,
    ),
    (
        "precision tag 3",
        &[0x93, 0x91, 3, 0x91, 0, 0x92, 0, 0],
        "a precision: [0], [1, decimals] or [2, step]",
        10,
    ),
    (
        "decimals without their number",
        &[0x93, 0x91, 1, 0x91, 0, 0x92, 0, 0],
        "a precision: [0], [1, decimals] or [2, step]",
        10,
    ),
    (
        "256 decimals",
        &[0x93, 0x92, 1, 0xcd, 1, 0, 0x91, 0, 0x92, 0, 0],
        "a precision's decimals: 0 to 255",
        12,
    ),
    (
        "a step that isn't a float",
        &[0x93, 0x92, 2, 1, 0x91, 0, 0x92, 0, 0],
        "a precision's step: an f64",
        12,
    ),
    (
        "unit tag 3",
        &[0x93, 0x91, 0, 0x91, 3, 0x92, 0, 0],
        "a unit: [0], [1] or [2, label]",
        12,
    ),
    (
        "a percent with a label",
        &[0x93, 0x91, 0, 0x92, 1, 0xa1, b'%', 0x92, 0, 0],
        "a unit: [0], [1] or [2, label]",
        12,
    ),
    (
        "a licence of one rule",
        &[0x93, 0x91, 0, 0x91, 0, 0x91, 0],
        "a licence: [export, redistribute]",
        14,
    ),
    (
        "a licence that isn't an array",
        &[0x93, 0x91, 0, 0x91, 0, 0],
        "a licence: [export, redistribute]",
        14,
    ),
    (
        "a licence of three rules",
        &[0x93, 0x91, 0, 0x91, 0, 0x93, 0, 0, 0],
        "a licence: [export, redistribute]",
        14,
    ),
    (
        "an export rule that isn't an integer",
        &[0x93, 0x91, 0, 0x91, 0, 0x92, 0xc0, 0],
        "a licence rule: an integer",
        15,
    ),
    (
        "a redistribution rule that isn't an integer",
        &[0x93, 0x91, 0, 0x91, 0, 0x92, 0, 0xa1, b'x'],
        "a licence rule: an integer",
        16,
    ),
    (
        "an empty precision",
        &[0x93, 0x90, 0x91, 0, 0x92, 0, 0],
        "a precision: [0], [1, decimals] or [2, step]",
        10,
    ),
    (
        "an empty unit",
        &[0x93, 0x91, 0, 0x90, 0x92, 0, 0],
        "a unit: [0], [1] or [2, label]",
        12,
    ),
];

#[test]
fn an_unknown_licence_rule_forbids() {
    let forbids_both = Licence {
        export: LicenceRule::Forbidden,
        redistribute: LicenceRule::Forbidden,
    };
    let cases: [(&[u8], Licence); 3] = [
        (
            &[0x92, 2, 0],
            Licence {
                export: LicenceRule::Forbidden,
                redistribute: LicenceRule::Allowed,
            },
        ),
        (
            &[0x92, 0, 0xcc, 0xff],
            Licence {
                export: LicenceRule::Allowed,
                redistribute: LicenceRule::Forbidden,
            },
        ),
        (&[0x92, 7, 1], forbids_both),
    ];
    for (licence, expected) in cases {
        let mut meta = vec![0x93, 0x91, 0, 0x91, 0];
        meta.extend_from_slice(licence);
        let decoded = decode_dataset(&with_meta(0, &[0xc4, 0], &[0xc0], &meta)).unwrap();
        assert_eq!(
            decoded.column("x").map(|column| column.meta.licence),
            Some(expected),
            "{licence:?}"
        );
    }
}

#[test]
fn malformed_metadata_is_refused() {
    for (name, meta, expected, at) in MALFORMED_METADATA {
        assert_eq!(
            decode_dataset(&with_meta(0, &[0xc4, 0], &[0xc0], meta)),
            Err(DecodeError::Malformed { expected, at }),
            "{name}"
        );
    }
}

#[test]
fn a_step_of_zero_is_refused() {
    // [[2, 0.0], [0], [0, 0]]
    let meta = [
        0x93, 0x92, 2, 0xcb, 0, 0, 0, 0, 0, 0, 0, 0, 0x91, 0, 0x92, 0, 0,
    ];
    assert_eq!(
        decode_dataset(&with_meta(0, &[0xc4, 0], &[0xc0], &meta)),
        Err(DecodeError::InvalidDataset(DatasetError::InvalidStep {
            column: "x".into()
        }))
    );
}

#[test]
fn schemas_round_trip() {
    for schema in [
        every_type().schema(),
        Schema {
            columns: vec![ColumnSpec::new("close", ColumnType::F64)],
            key: None,
        },
    ] {
        let mut writer = Writer::new();
        write_schema(&mut writer, &schema);
        let bytes = writer.finish().unwrap();
        let mut reader = Reader::new(&bytes);
        assert_eq!(read_schema(&mut reader).unwrap(), schema);
        reader.end().unwrap();
    }
}

#[test]
fn every_change_round_trips() {
    let rows = every_type();
    let changes = vec![
        Change::Reset(rows.clone()),
        Change::Append(rows.clone()),
        Change::UpdateLast(rows.clone()),
        Change::Revise {
            rows: 1..3,
            with: rows.clone(),
        },
        // An empty range inserts rows.
        Change::Revise {
            rows: 2..2,
            with: rows,
        },
    ];
    assert_eq!(decode_changes(&encode_changes(&changes)).unwrap(), changes);
}

#[test]
fn str_columns_drop_entries_no_row_uses() {
    let symbols = StrValues::from_strs(["a", "b"]).unwrap();
    let mut dataset =
        Dataset::new(vec![Column::new("s", ColumnValues::Str(symbols))], None).unwrap();
    // Replacing "b" leaves an empty, unused entry in the dictionary.
    let with = Dataset::new(
        vec![Column::new(
            "s",
            ColumnValues::Str(StrValues::from_strs(["a"]).unwrap()),
        )],
        None,
    )
    .unwrap();
    dataset.replace(1..2, &with).unwrap();
    let decoded = decode_dataset(&encode_dataset(&dataset)).unwrap();
    let Some(ColumnValues::Str(values)) = decoded.column("s").map(|column| &column.values) else {
        panic!("expected a str column");
    };
    assert_eq!(values, &StrValues::from_strs(["a", "a"]).unwrap());
    assert_eq!(values.dictionary(), ["a"]);
}

/// The bytes of `[["x", type, values, nil, nil]]` with no key.
fn one_column(column_type: u8, values: &[u8]) -> Vec<u8> {
    with_validity(column_type, values, &[0xc0])
}

/// The bytes of `[["x", type, values, validity, nil]]` with no key.
fn with_validity(column_type: u8, values: &[u8], validity: &[u8]) -> Vec<u8> {
    with_meta(column_type, values, validity, &[0xc0])
}

/// The bytes of `[["x", type, values, validity, meta]]` with no key.
fn with_meta(column_type: u8, values: &[u8], validity: &[u8], meta: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0x92, 0x91, 0x95, 0xa1, b'x', column_type];
    bytes.extend_from_slice(values);
    bytes.extend_from_slice(validity);
    bytes.extend_from_slice(meta);
    bytes.push(0xc0);
    bytes
}

#[test]
fn malformed_columns_are_refused() {
    let cases = [
        (
            "an f64 bin of 7 bytes",
            one_column(0, &[0xc4, 7, 0, 0, 0, 0, 0, 0, 0]),
            "a column: a bin of 8 bytes a row",
            6,
        ),
        (
            "a bool of 2",
            one_column(4, &[0xc4, 1, 2]),
            "a bool column: a bin of bytes 0 or 1",
            6,
        ),
        (
            "code 1 in a dictionary of 1",
            one_column(3, &[0x92, 0x91, 0xa1, b'a', 0xc4, 4, 1, 0, 0, 0]),
            "a str column's codes: each below the dictionary's length",
            10,
        ),
        (
            "codes of 3 bytes",
            one_column(3, &[0x92, 0x90, 0xc4, 3, 0, 0, 0]),
            "a str column's codes: a bin of 4 bytes a row",
            8,
        ),
        ("type 5", one_column(5, &[]), "a column type: 0 to 4", 5),
        (
            "a column of 4 fields, as in ABI version 5",
            vec![0x92, 0x91, 0x94, 0xa1, b'x', 0, 0xc4, 0, 0xc0],
            "a column: an array of 5 fields",
            2,
        ),
        (
            "a name that isn't UTF-8",
            vec![0x92, 0x91, 0x95, 0xa2, 0xff, 0xfe, 0],
            "a column name: a str",
            3,
        ),
    ];
    for (name, bytes, expected, at) in cases {
        assert_eq!(
            decode_dataset(&bytes),
            Err(DecodeError::Malformed { expected, at }),
            "{name}"
        );
    }
}

#[test]
fn values_that_break_a_dataset_are_refused() {
    // A key that runs backwards.
    let mut bytes = vec![0x92, 0x91, 0x95, 0xa1, b't', 2, 0xc4, 16];
    bytes.extend_from_slice(&2_i64.to_le_bytes());
    bytes.extend_from_slice(&1_i64.to_le_bytes());
    bytes.extend_from_slice(&[0xc0, 0xc0, 0xa1, b't']);
    assert_eq!(
        decode_dataset(&bytes),
        Err(DecodeError::InvalidDataset(DatasetError::KeyNotSorted {
            column: "t".into(),
            row: 1,
        }))
    );
}

#[test]
fn validity_round_trips_for_random_columns() {
    let mut rng = Rng::new(7);
    for case in 0..200 {
        let rows = usize::try_from(rng.next_u64() % 40).unwrap();
        let mut bits = || {
            (0..rows)
                .map(|_| !rng.next_u64().is_multiple_of(3))
                .collect::<Vec<_>>()
        };
        let (float_bits, int_bits, bool_bits) = (bits(), bits(), bits());
        let dataset = Dataset::new(
            vec![
                Column::new(
                    "t",
                    ColumnValues::Timestamp(
                        (0..rows)
                            .map(|row| Timestamp(row.try_into().unwrap()))
                            .collect(),
                    ),
                ),
                Column::with_validity(
                    "f",
                    ColumnValues::F64(vec![0.5; rows]),
                    Validity::from_bools(float_bits),
                ),
                Column::with_validity(
                    "i",
                    ColumnValues::I64(vec![3; rows]),
                    Validity::from_bools(int_bits),
                ),
                Column::with_validity(
                    "b",
                    ColumnValues::Bool(vec![true; rows]),
                    Validity::from_bools(bool_bits),
                ),
            ],
            Some("t"),
        )
        .unwrap();
        let decoded = decode_dataset(&encode_dataset(&dataset)).unwrap();
        assert_eq!(decoded, dataset, "case {case}, {rows} rows");
    }
}

#[test]
fn a_validity_bitmap_of_the_wrong_size_is_refused() {
    const EXPECTED: &str = "a validity bitmap: a bin of one bit a row, or nil";
    // Two bool rows, then the bitmap at byte 10.
    let values = [0xc4, 2, 1, 0];
    let cases: [(&str, &[u8]); 4] = [
        ("no bytes", &[0xc4, 0]),
        ("two bytes", &[0xc4, 2, 1, 0]),
        ("a str", &[0xa1, 1]),
        ("an integer", &[1]),
    ];
    for (name, validity) in cases {
        assert_eq!(
            decode_dataset(&with_validity(4, &values, validity)),
            Err(DecodeError::Malformed {
                expected: EXPECTED,
                at: 10
            }),
            "{name}"
        );
    }
    let no_rows = with_validity(4, &[0xc4, 0], &[0xc4, 1, 0]);
    assert_eq!(
        decode_dataset(&no_rows),
        Err(DecodeError::Malformed {
            expected: EXPECTED,
            at: 8
        }),
        "a byte for no rows"
    );
}

#[test]
fn bits_past_the_last_row_are_ignored() {
    // Two bool rows; the bitmap has row 1 missing and the six bits after row 1 set.
    let bytes = with_validity(4, &[0xc4, 2, 1, 0], &[0xc4, 1, 0b1111_1101]);
    let decoded = decode_dataset(&bytes).unwrap();
    let column = decoded.column("x").unwrap();
    assert_eq!(
        column.validity,
        Some(Validity::from_bools([true, false])),
        "padding cleared"
    );
    let all_set = with_validity(4, &[0xc4, 2, 1, 0], &[0xc4, 1, 0xff]);
    assert_eq!(
        decode_dataset(&all_set)
            .unwrap()
            .column("x")
            .unwrap()
            .validity,
        None,
        "a bitmap whose rows are all set decodes as none"
    );
}

#[test]
fn a_key_with_a_missing_value_is_refused() {
    let mut bytes = vec![0x92, 0x91, 0x95, 0xa1, b't', 2, 0xc4, 16];
    bytes.extend_from_slice(&1_i64.to_le_bytes());
    bytes.extend_from_slice(&2_i64.to_le_bytes());
    bytes.extend_from_slice(&[0xc4, 1, 0b01, 0xc0, 0xa1, b't']);
    assert_eq!(
        decode_dataset(&bytes),
        Err(DecodeError::InvalidDataset(DatasetError::KeyHasMissing {
            column: "t".into(),
            row: 1,
        }))
    );
}

#[test]
fn malformed_changes_are_refused() {
    let dataset = encode_dataset(&Dataset::new(Vec::new(), None).unwrap());
    let with_dataset = |prefix: &[u8]| {
        let mut bytes = prefix.to_vec();
        bytes.extend_from_slice(&dataset);
        bytes
    };
    let cases = [
        (
            "tag 4",
            with_dataset(&[0x91, 0x92, 4]),
            "a change: tag 0 to 3, with its fields",
            1,
        ),
        (
            "a reset of 3 fields",
            with_dataset(&[0x91, 0x93, 0]),
            "a change: tag 0 to 3, with its fields",
            1,
        ),
        (
            "rows 2..1",
            with_dataset(&[0x91, 0x94, 3, 2, 1]),
            "a revise's end: at least its start",
            4,
        ),
    ];
    for (name, bytes, expected, at) in cases {
        assert_eq!(
            decode_changes(&bytes),
            Err(DecodeError::Malformed { expected, at }),
            "{name}"
        );
    }
}

#[test]
fn huge_lengths_fail_without_allocating_them() {
    // An array32 claiming 4 billion columns, and a bin32 claiming 4 GB, in a few bytes.
    for bytes in [
        vec![0x92, 0xdd, 0xff, 0xff, 0xff, 0xff],
        one_column(0, &[0xc6, 0xff, 0xff, 0xff, 0xff, 0]),
    ] {
        assert!(decode_dataset(&bytes).is_err(), "{bytes:x?}");
    }
}

fn some_changes() -> Vec<u8> {
    encode_changes(&[
        Change::Reset(every_type()),
        Change::Revise {
            rows: 0..1,
            with: every_type(),
        },
    ])
}

#[test]
fn every_truncation_is_an_error() {
    let bytes = some_changes();
    for len in 0..bytes.len() {
        let prefix = bytes.get(..len).unwrap();
        assert!(
            decode_changes(prefix).is_err(),
            "a prefix of {len} bytes decoded"
        );
    }
}

#[test]
fn corruption_never_panics_and_what_decodes_encodes_stably() {
    let bytes = some_changes();
    let mut rng = Rng::new(1);
    for _ in 0..2_000 {
        let mut corrupt = bytes.clone();
        let bytes_to_change = 1 + rng.next_u64() % 4;
        for _ in 0..bytes_to_change {
            // Reduce in u64 first: usize is 32 bits on wasm32.
            let len = u64::try_from(corrupt.len()).unwrap();
            let at = usize::try_from(rng.next_u64() % len).unwrap();
            if let Some(byte) = corrupt.get_mut(at) {
                *byte = rng.next_u64().to_le_bytes()[0];
            }
        }
        // Some corruptions still decode, such as a changed price. What decodes must encode the
        // same way again; bytes, unlike datasets, compare NaN as equal.
        if let Ok(changes) = decode_changes(&corrupt) {
            let again = encode_changes(&changes);
            assert_eq!(encode_changes(&decode_changes(&again).unwrap()), again);
        }
    }
}
