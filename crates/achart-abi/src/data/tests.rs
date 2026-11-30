use super::{read_changes, read_dataset, read_schema, write_changes, write_dataset, write_schema};
use crate::DecodeError;
use crate::read::Reader;
use crate::write::Writer;
use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Dataset, DatasetError, Rng, Schema,
    StrValues, Timestamp,
};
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

/// A dataset with a column of every type, keyed by time.
fn every_type() -> Dataset {
    Dataset::new(
        vec![
            Column::new("price", ColumnValues::F64(vec![1.5, -0.0, f64::INFINITY])),
            Column::new("count", ColumnValues::I64(vec![i64::MIN, 0, i64::MAX])),
            Column::new(
                "time",
                ColumnValues::Timestamp(vec![Timestamp(-5), Timestamp(0), Timestamp(7)]),
            ),
            Column::new(
                "symbol",
                ColumnValues::Str(StrValues::from_strs(["BTC", "ÉTH", "BTC"]).unwrap()),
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
            Column::new("b", ColumnValues::Bool(vec![true])),
        ],
        Some("t"),
    )
    .unwrap();
    #[rustfmt::skip]
    let expected = [
        0x92, // [columns, key]
        0x93, // 3 columns
        0x93, 0xa1, b't', 2, 0xc4, 8, 1, 0, 0, 0, 0, 0, 0, 0, // ["t", timestamp, bin 1]
        0x93, 0xa1, b's', 3, 0x92, 0x91, 0xa1, b'a', 0xc4, 4, 0, 0, 0, 0, // ["s", str, [["a"], bin 0]]
        0x93, 0xa1, b'b', 4, 0xc4, 1, 1, // ["b", bool, bin true]
        0xa1, b't', // key "t"
    ];
    assert_eq!(encode_dataset(&dataset), expected);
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

/// The bytes of `[["x", type, values]]` with no key.
fn one_column(column_type: u8, values: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0x92, 0x91, 0x93, 0xa1, b'x', column_type];
    bytes.extend_from_slice(values);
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
            "a column of 2 fields",
            vec![0x92, 0x91, 0x92, 0xa1, b'x', 0],
            "a column: an array of 3 fields",
            2,
        ),
        (
            "a name that isn't UTF-8",
            vec![0x92, 0x91, 0x93, 0xa2, 0xff, 0xfe, 0],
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
    let mut bytes = vec![0x92, 0x91, 0x93, 0xa1, b't', 2, 0xc4, 16];
    bytes.extend_from_slice(&2_i64.to_le_bytes());
    bytes.extend_from_slice(&1_i64.to_le_bytes());
    bytes.extend_from_slice(&[0xa1, b't']);
    assert_eq!(
        decode_dataset(&bytes),
        Err(DecodeError::InvalidDataset(DatasetError::KeyNotSorted {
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
