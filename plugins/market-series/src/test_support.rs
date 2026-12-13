//! Datasets and scales the tests share.
//!
//! Most of these copy the helpers in `achart-series`'s own `test_support`, which another crate
//! can't use, since test code isn't part of a crate's public API.

use achart_core::{Column, ColumnValues, Dataset, Timestamp, Validity};
use achart_view::{LinearScale, Span, TimeScale, XScale};
use alloc::vec;
use alloc::vec::Vec;

/// Bars with `time`, `open`, `high`, `low` and `close`, keyed by `time`.
pub(crate) fn bars(rows: &[(i64, [f64; 4])]) -> Dataset {
    let times = rows.iter().map(|&(t, _)| Timestamp(t)).collect();
    let price_column = |i: usize| -> Vec<f64> { rows.iter().map(|(_, ohlc)| ohlc[i]).collect() };
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("open", ColumnValues::F64(price_column(0))),
            Column::new("high", ColumnValues::F64(price_column(1))),
            Column::new("low", ColumnValues::F64(price_column(2))),
            Column::new("close", ColumnValues::F64(price_column(3))),
        ],
        Some("time"),
    )
    .unwrap()
}

/// Bars whose prices are all `closes`, at times 1, 2, 3 and so on.
pub(crate) fn closes(closes: &[f64]) -> Dataset {
    let rows: Vec<(i64, [f64; 4])> = (1..)
        .zip(closes)
        .map(|(t, &close)| (t, [close; 4]))
        .collect();
    bars(&rows)
}

/// `dataset` with no value in `rows` of the column `name`.
pub(crate) fn without(dataset: &Dataset, name: &str, rows: &[usize]) -> Dataset {
    let columns = dataset
        .columns()
        .iter()
        .cloned()
        .map(|mut column| {
            if column.name == name {
                let valid = (0..column.values.len()).map(|row| !rows.contains(&row));
                column.validity = Some(Validity::from_bools(valid));
            }
            column
        })
        .collect();
    Dataset::new(columns, dataset.key().map(|key| key.name.as_str())).unwrap()
}

/// A time scale from `start` to `end` over the pixels `left` to `right`.
pub(crate) fn time_scale(start: i64, end: i64, left: f64, right: f64) -> XScale {
    XScale::Time(TimeScale::new(Timestamp(start), Timestamp(end), Span::new(left, right)).unwrap())
}

/// A price scale that maps 0 to pixel 100 and 100 to pixel 0, so a price is 100 minus its pixel.
pub(crate) fn price_scale() -> LinearScale {
    LinearScale::new(Span::new(0.0, 100.0), Span::new(100.0, 0.0)).unwrap()
}
