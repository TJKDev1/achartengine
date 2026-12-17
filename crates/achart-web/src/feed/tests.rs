use std::rc::Rc;

use achart_core::{
    Change, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, DatasetError, Node, Rng,
    Timestamp,
};

use super::{
    Edit, FeedError, FeedNode, FeedSchema, Queue, Rows, TIME_COLUMN, checked_change, dataset_of,
};
use crate::time::key_times;

/// Points at `times` milliseconds, whose values are `values`.
fn points(times: &[f64], values: &[f64]) -> Result<Dataset, FeedError> {
    let columns = [values];
    dataset_of(
        FeedSchema::Points,
        &Rows {
            time: times,
            columns: &columns,
        },
    )
}

/// Points at `times` milliseconds, each with the value 1.
fn at(times: &[f64]) -> Dataset {
    points(times, &vec![1.0; times.len()]).unwrap()
}

/// The times of `dataset`, in nanoseconds.
fn nanos(dataset: &Dataset) -> Vec<i64> {
    key_times(dataset).iter().map(|time| time.0).collect()
}

#[test]
fn a_schema_names_its_columns() {
    assert_eq!(FeedSchema::Bars.name(), "bars", "bars");
    assert_eq!(FeedSchema::Points.name(), "points", "points");
    assert_eq!(
        FeedSchema::Bars.columns(),
        ["open", "high", "low", "close", "volume"],
        "a bar's columns"
    );
    assert_eq!(FeedSchema::Points.columns(), ["value"], "a point's");
    let schema = FeedSchema::Points.schema();
    assert_eq!(
        schema.columns,
        [
            ColumnSpec::new(TIME_COLUMN, ColumnType::Timestamp),
            ColumnSpec::new("value", ColumnType::F64)
        ],
        "the time, then the values"
    );
    assert_eq!(schema.key, Some(ColumnType::Timestamp), "keyed by time");
    assert!(schema.tags.is_empty(), "no tags");
}

#[test]
fn rows_become_a_dataset_keyed_by_time_in_nanoseconds() {
    let dataset = points(&[1.0, 2.5], &[10.0, 20.0]).unwrap();
    assert_eq!(nanos(&dataset), [1_000_000, 2_500_000], "times rounded");
    assert_eq!(
        dataset.schema(),
        FeedSchema::Points.schema(),
        "the schema's output"
    );
    let value = dataset.column("value").unwrap();
    assert_eq!(
        value.values,
        ColumnValues::F64(vec![10.0, 20.0]),
        "the values"
    );
    assert_eq!(value.validity, None, "none missing");
}

#[test]
fn nan_is_a_missing_value() {
    let dataset = points(&[1.0, 2.0, 3.0], &[10.0, f64::NAN, 30.0]).unwrap();
    let value = dataset.column("value").unwrap();
    let valid: Vec<bool> = (0..3).map(|row| value.is_valid(row)).collect();
    assert_eq!(valid, [true, false, true], "the NaN is missing");
}

#[test]
fn rows_that_dont_fit_the_schema_are_refused() {
    let none: &[f64] = &[];
    let cases = [
        (
            Rows {
                time: &[1.0],
                columns: &[&[1.0], &[2.0]],
            },
            FeedError::Columns {
                expected: 1,
                found: 2,
            },
            "two columns for points",
        ),
        (
            Rows {
                time: &[1.0, 2.0],
                columns: &[&[1.0]],
            },
            FeedError::Length {
                column: "value",
                rows: 2,
                found: 1,
            },
            "a short column",
        ),
        (
            Rows {
                time: &[1.0, f64::NAN],
                columns: &[&[1.0, 2.0]],
            },
            FeedError::BadTime { row: 1 },
            "a time that isn't a number",
        ),
        (
            Rows {
                time: &[1.0, 3.0, 2.0, 1.0],
                columns: &[&[1.0, 2.0, 3.0, 4.0]],
            },
            FeedError::OutOfOrder { row: 2 },
            "the first row out of order",
        ),
        (
            Rows {
                time: none,
                columns: &[none, none],
            },
            FeedError::Columns {
                expected: 1,
                found: 2,
            },
            "no rows, but too many columns",
        ),
    ];
    for (given, error, case) in cases {
        assert_eq!(dataset_of(FeedSchema::Points, &given), Err(error), "{case}");
    }
}

#[test]
fn rows_may_share_a_time() {
    let same_time = points(&[1.0, 1.0], &[1.0, 2.0]).unwrap();
    assert_eq!(
        nanos(&same_time),
        [1_000_000, 1_000_000],
        "rows may share a time"
    );
}

#[test]
fn bars_take_five_columns() {
    let columns: [&[f64]; 5] = [&[1.0], &[2.0], &[0.5], &[1.5], &[f64::NAN]];
    let given = Rows {
        time: &[1.0],
        columns: &columns,
    };
    let dataset = dataset_of(FeedSchema::Bars, &given).unwrap();
    assert_eq!(
        dataset.schema(),
        FeedSchema::Bars.schema(),
        "the bars' schema"
    );
    assert!(!dataset.column("volume").unwrap().is_valid(0), "no volume");
    assert_eq!(
        dataset.column("low").unwrap().values,
        ColumnValues::F64(vec![0.5]),
        "each column in its place"
    );
}

#[test]
fn each_call_makes_its_change() {
    let have = at(&[1.0, 2.0]);
    let given = at(&[3.0]);
    let cases = [
        (Edit::SetData, Change::Reset(given.clone()), "setData"),
        (Edit::Append, Change::Append(given.clone()), "append"),
        (
            Edit::UpdateLast,
            Change::UpdateLast(given.clone()),
            "updateLast",
        ),
    ];
    for (edit, expected, case) in cases {
        assert_eq!(
            checked_change(edit, Some(&have), given.clone()),
            Ok(expected),
            "{case}"
        );
    }
    let older = at(&[0.5]);
    assert_eq!(
        checked_change(Edit::Prepend, Some(&have), older.clone()),
        Ok(Change::Revise {
            rows: 0..0,
            with: older
        }),
        "prepend puts the rows before the feed's"
    );
}

#[test]
fn appends_must_come_at_or_after_the_last_row() {
    let have = at(&[1.0, 2.0]);
    let cases = [
        (vec![2.0, 3.0], Ok(()), "at the last row's time"),
        (vec![2.5], Ok(()), "after it"),
        (
            vec![1.5, 3.0],
            Err(FeedError::BeforeEnd { row: 0 }),
            "before it",
        ),
    ];
    for (times, expected, case) in cases {
        let found = checked_change(Edit::Append, Some(&have), at(&times)).map(|_| ());
        assert_eq!(found, expected, "{case}");
    }
    assert!(
        checked_change(Edit::Append, None, at(&[0.0])).is_ok(),
        "a feed without rows takes any"
    );
    assert!(
        checked_change(Edit::SetData, Some(&have), at(&[0.0])).is_ok(),
        "setData replaces the rows, so any time goes"
    );
}

#[test]
fn an_update_replaces_the_last_row_with_one_at_or_after_the_one_before() {
    let have = at(&[1.0, 2.0]);
    let cases = [
        (vec![2.0], Ok(()), "the last row's time"),
        (vec![1.5], Ok(()), "between the last two"),
        (vec![1.0], Ok(()), "at the row before the last"),
        (vec![3.0], Ok(()), "after the last"),
        (
            vec![0.5],
            Err(FeedError::BeforeEnd { row: 0 }),
            "before the row before the last",
        ),
        (
            vec![2.0, 3.0],
            Err(FeedError::NotOneRow { found: 2 }),
            "two rows",
        ),
        (vec![], Err(FeedError::NotOneRow { found: 0 }), "no row"),
    ];
    for (times, expected, case) in cases {
        let found = checked_change(Edit::UpdateLast, Some(&have), at(&times)).map(|_| ());
        assert_eq!(found, expected, "{case}");
    }
    assert_eq!(
        checked_change(Edit::UpdateLast, Some(&at(&[5.0])), at(&[0.0])).map(|_| ()),
        Ok(()),
        "the only row may take any time"
    );
    assert_eq!(
        checked_change(Edit::UpdateLast, Some(&at(&[])), at(&[1.0])),
        Err(FeedError::NoLastRow),
        "no rows"
    );
    assert_eq!(
        checked_change(Edit::UpdateLast, None, at(&[1.0])),
        Err(FeedError::NoLastRow),
        "no output yet"
    );
}

#[test]
fn older_rows_keep_only_those_before_the_first_row() {
    let have = at(&[5.0, 6.0]);
    let cases = [
        (vec![3.0, 4.0], vec![3.0, 4.0], "all before it"),
        (
            vec![4.0, 5.0],
            vec![4.0],
            "a row at its time stays the feed's",
        ),
        (
            vec![3.0, 4.0, 5.0, 5.5, 7.0],
            vec![3.0, 4.0],
            "a fetch that overlaps the rows the feed has",
        ),
        (vec![6.0], vec![], "all at or after it"),
    ];
    for (times, kept, case) in cases {
        let found = checked_change(Edit::Prepend, Some(&have), at(&times));
        let expected = Change::Revise {
            rows: 0..0,
            with: at(&kept),
        };
        assert_eq!(found, Ok(expected), "{case}");
    }
    assert_eq!(
        checked_change(Edit::Prepend, Some(&at(&[])), at(&[9.0])),
        Ok(Change::Revise {
            rows: 0..0,
            with: at(&[9.0])
        }),
        "a feed without rows takes any"
    );
    assert_eq!(
        checked_change(Edit::Prepend, None, at(&[9.0])),
        Ok(Change::Revise {
            rows: 0..0,
            with: at(&[9.0])
        }),
        "a feed without an output yet takes any"
    );
}

/// The changes `node` sends in an update, starting over or not.
fn update(node: &mut FeedNode, starting_over: bool) -> Vec<Vec<Change>> {
    let mut rng = Rng::new(0);
    let mut context = Context::new(Timestamp(0), &mut rng, starting_over);
    node.update(&mut context, &[]).unwrap()
}

#[test]
fn a_feed_sends_what_is_queued_once() {
    let queue = Queue::default();
    let mut node = FeedNode::new(FeedSchema::Points, Rc::clone(&queue));
    let rows = at(&[1.0]);
    queue.borrow_mut().push(Change::Reset(rows.clone()));
    queue.borrow_mut().push(Change::Append(at(&[2.0])));
    assert_eq!(
        update(&mut node, true),
        [vec![Change::Reset(rows), Change::Append(at(&[2.0]))]],
        "the queue, which starts with a reset"
    );
    assert!(queue.borrow().is_empty(), "the queue is emptied");
    assert_eq!(update(&mut node, false), [vec![]], "nothing more to send");
}

#[test]
fn a_feed_starting_over_without_a_reset_starts_from_no_rows() {
    let queue = Queue::default();
    let mut node = FeedNode::new(FeedSchema::Points, Rc::clone(&queue));
    assert_eq!(
        update(&mut node, true),
        [vec![Change::Reset(at(&[]))]],
        "nothing queued"
    );
    queue.borrow_mut().push(Change::Append(at(&[2.0])));
    assert_eq!(
        update(&mut node, true),
        [vec![Change::Reset(at(&[])), Change::Append(at(&[2.0]))]],
        "an append queued"
    );
}

#[test]
fn a_feed_is_a_journaled_source_whose_rows_are_all_live() {
    let node = FeedNode::new(FeedSchema::Bars, Queue::default());
    assert!(node.inputs().is_empty(), "no inputs");
    assert_eq!(node.outputs(), [FeedSchema::Bars.schema()], "its schema");
    assert!(node.journaled(), "its rows come from outside the graph");
    assert_eq!(node.live_window(), u64::MAX, "every row is live");
    assert_eq!(format!("{node:?}"), "FeedNode", "debug name");
}

#[test]
fn errors_name_the_row() {
    let cases = [
        (
            FeedError::Columns {
                expected: 5,
                found: 4,
            },
            "the rows have 4 columns of values, not 5",
        ),
        (
            FeedError::Length {
                column: "close",
                rows: 3,
                found: 2,
            },
            "column `close` has 2 values for 3 times",
        ),
        (
            FeedError::BadTime { row: 2 },
            "row 2 has no time in the years 1677 to 2262 that the chart can show",
        ),
        (
            FeedError::OutOfOrder { row: 3 },
            "row 3 is dated before the row before it",
        ),
        (
            FeedError::BeforeEnd { row: 0 },
            "row 0 is dated before the rows the feed has",
        ),
        (
            FeedError::NotOneRow { found: 2 },
            "updating the last row takes one row, not 2",
        ),
        (FeedError::NoLastRow, "the feed has no last row to update"),
        (
            FeedError::Dataset(DatasetError::KeyNotFound {
                column: "time".into(),
            }),
            "no column named `time` for the key",
        ),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message, "{error:?}");
    }
}
