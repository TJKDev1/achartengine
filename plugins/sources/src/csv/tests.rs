use super::{CsvBars, CsvError};
use crate::bars_schema;
use achart_core::{
    ColumnValues, Dataset, DatasetError, Graph, Node, NodeDescription, NodeError, Timestamp,
};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

/// A description for a node the test builds itself. Nothing builds it again from this.
fn describe(kind: &str) -> NodeDescription {
    NodeDescription {
        kind: kind.to_owned(),
        settings: Vec::new(),
        settings_version: 1,
    }
}

const HEADER: &str = "time,open,high,low,close,volume\n";
const DAY: i64 = 86_400 * 1_000_000_000;
const SECOND: i64 = 1_000_000_000;
/// 2024-01-02, midnight UTC.
const JAN_2: i64 = 19_724 * DAY;

fn times(bars: &Dataset) -> Vec<i64> {
    match bars.column("time").map(|column| &column.values) {
        Some(ColumnValues::Timestamp(times)) => times.iter().map(|time| time.0).collect(),
        other => panic!("expected timestamps, got {other:?}"),
    }
}

fn numbers(bars: &Dataset, column: &str) -> Vec<f64> {
    match bars.column(column).map(|column| &column.values) {
        Some(ColumnValues::F64(values)) => values.clone(),
        other => panic!("expected f64 {column}, got {other:?}"),
    }
}

#[test]
fn reads_columns_in_any_order_and_case() {
    let text = "Date,Volume,Open,High,Low,Close,Adj Close\r\n\
                2024-01-02,100,10,12,9,11,10.5\r\n\
                \r\n\
                2024-01-03,200.5,11,13,10,12.25,12\r\n";
    let csv = CsvBars::parse(text).unwrap();
    let bars = csv.bars();
    assert_eq!(bars.schema(), bars_schema(), "the schema");
    assert_eq!(times(bars), [JAN_2, JAN_2 + DAY], "time");
    assert_eq!(numbers(bars, "open"), [10.0, 11.0], "open");
    assert_eq!(numbers(bars, "high"), [12.0, 13.0], "high");
    assert_eq!(numbers(bars, "low"), [9.0, 10.0], "low");
    assert_eq!(numbers(bars, "close"), [11.0, 12.25], "close");
    assert_eq!(numbers(bars, "volume"), [100.0, 200.5], "volume");
}

#[test]
fn times_can_have_a_time_of_day() {
    let cases = [
        ("2024-01-02", 0),
        ("2024-01-02Z", 0),
        ("2024-01-02T09:30", 9 * 3600 + 30 * 60),
        ("2024-01-02 09:30:15", 9 * 3600 + 30 * 60 + 15),
        ("2024-01-02T23:59:59Z", 86_399),
    ];
    for (time, seconds) in cases {
        let text = format!("{HEADER}{time},1,1,1,1,1");
        let csv = CsvBars::parse(&text).unwrap();
        assert_eq!(times(csv.bars()), [JAN_2 + seconds * SECOND], "{time}");
    }
}

#[test]
fn a_byte_order_mark_is_skipped() {
    let text = format!("\u{feff}{HEADER}2024-01-02,1,1,1,1,1");
    let csv = CsvBars::parse(&text).unwrap();
    assert_eq!(times(csv.bars()), [JAN_2], "time");
}

#[test]
fn a_header_must_name_every_column() {
    let cases = [
        ("", CsvError::NoHeader),
        (" \n\n", CsvError::NoHeader),
        (
            "time,open,high,low,close\n",
            CsvError::MissingColumn { column: "volume" },
        ),
        (
            "open,high,low,close,volume\n",
            CsvError::MissingColumn { column: "time" },
        ),
    ];
    for (text, error) in cases {
        assert_eq!(CsvBars::parse(text).unwrap_err(), error, "{text:?}");
    }
}

#[test]
fn bad_rows_are_reported_with_their_line() {
    let row = |fields: &str| format!("{HEADER}{fields}");
    let bad_time = |text: &str| CsvError::BadTime {
        line: 2,
        text: text.to_owned(),
    };
    let cases = [
        (
            row("2024-01-02,1,1,1,1"),
            CsvError::WrongFieldCount {
                line: 2,
                expected: 6,
                found: 5,
            },
        ),
        (row("2024-1-02,1,1,1,1,1"), bad_time("2024-1-02")),
        (row("2024-02-30,1,1,1,1,1"), bad_time("2024-02-30")),
        (row("2024-01-02-03,1,1,1,1,1"), bad_time("2024-01-02-03")),
        (row("+024-01-02,1,1,1,1,1"), bad_time("+024-01-02")),
        (
            row("2024-01-02T24:00,1,1,1,1,1"),
            bad_time("2024-01-02T24:00"),
        ),
        (
            row("2024-01-02T09:60,1,1,1,1,1"),
            bad_time("2024-01-02T09:60"),
        ),
        (
            row("2024-01-02T09:30:60,1,1,1,1,1"),
            bad_time("2024-01-02T09:30:60"),
        ),
        (row("2024-01-02T09,1,1,1,1,1"), bad_time("2024-01-02T09")),
        (
            row("2024-01-02T09:30:00:00,1,1,1,1,1"),
            bad_time("2024-01-02T09:30:00:00"),
        ),
        (
            row("2024-01-03,1,1,1,1,1\n\n2024-01-02,1,1,1,1,1"),
            CsvError::Bars(DatasetError::KeyNotSorted {
                column: "time".to_owned(),
                row: 1,
            }),
        ),
    ];
    for (text, error) in cases {
        assert_eq!(CsvBars::parse(&text).unwrap_err(), error, "{text:?}");
    }
}

#[test]
fn numbers_must_be_finite() {
    let cases = [
        ("2024-01-02,1,1,x,1,1", "low", "x"),
        ("2024-01-02,1,NaN,1,1,1", "high", "NaN"),
        ("2024-01-02,1,1,1,inf,1", "close", "inf"),
        ("2024-01-02,1,1,1,1,1e999", "volume", "1e999"),
    ];
    for (fields, column, text) in cases {
        let error = CsvError::BadNumber {
            line: 2,
            column,
            text: text.to_owned(),
        };
        let csv = format!("{HEADER}{fields}");
        assert_eq!(CsvBars::parse(&csv).unwrap_err(), error, "{fields}");
    }
}

#[test]
fn each_error_has_a_message() {
    let cases = [
        (CsvError::NoHeader, "the CSV has no header line"),
        (
            CsvError::MissingColumn { column: "time" },
            "the CSV has no `time` column",
        ),
        (
            CsvError::WrongFieldCount {
                line: 3,
                expected: 6,
                found: 5,
            },
            "line 3 has 5 fields, but the header has 6",
        ),
        (
            CsvError::BadTime {
                line: 3,
                text: "noon".to_owned(),
            },
            "line 3: `noon` isn't a time",
        ),
        (
            CsvError::BadNumber {
                line: 3,
                column: "low",
                text: "x".to_owned(),
            },
            "line 3: `x` isn't a finite number for `low`",
        ),
        (
            CsvError::Bars(DatasetError::KeyNotSorted {
                column: "time".to_owned(),
                row: 1,
            }),
            "the CSV rows aren't valid bars: key column `time` is out of order at row 1",
        ),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message, "message for {error:?}");
    }
}

const TWO_BARS: &str = "time,open,high,low,close,volume\n\
                        2024-01-02,10,12,9,11,100\n\
                        2024-01-03,11,13,10,12,200\n";

#[test]
fn the_bars_are_sent_once_as_a_reset() {
    let mut graph = Graph::new();
    let csv = CsvBars::parse(TWO_BARS).unwrap();
    assert_eq!(csv.outputs(), [bars_schema()], "the declared outputs");
    let expected = csv.bars().clone();
    let source = graph.add_node(Box::new(csv), describe("source"));
    graph.step(Timestamp(0)).unwrap();
    assert_eq!(
        graph.output(source.output(0)),
        Some(&expected),
        "first step"
    );

    graph.wake(source);
    graph.step(Timestamp(1)).unwrap();
    let journal = graph.journal();
    // The source's entry in the second step.
    let second = &journal.steps[1].entries[0];
    assert_eq!(
        second.result,
        Ok(vec![Vec::new()]),
        "a wake changes nothing"
    );
}

#[test]
fn a_replay_uses_the_journaled_bars_not_the_file() {
    // Each factory reads its own copy of the file.
    let reading = |file: &'static str| {
        move |_: &NodeDescription| -> Result<Box<dyn Node>, NodeError> {
            Ok(Box::new(CsvBars::parse(file).unwrap()))
        }
    };
    let csv = NodeDescription {
        kind: "csv".to_owned(),
        settings: Vec::new(),
        settings_version: 1,
    };
    let mut graph = Graph::new();
    let recorded = graph.add_described(csv, &mut reading(TWO_BARS)).unwrap();
    graph.step(Timestamp(0)).unwrap();

    let changed_file = "time,open,high,low,close,volume\n2025-06-01,1,1,1,1,1\n";
    let mut replay = Graph::new();
    let mut changed = reading(changed_file);
    for step in &graph.journal().steps {
        replay.replay(step, &mut changed).unwrap();
    }
    assert_eq!(
        replay.output(recorded.output(0)),
        graph.output(recorded.output(0)),
        "the replay has the recorded bars"
    );
}
