//! The volume profile, written in the [`Recompute`] style.

use achart_core::{
    Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, NodeError, Recompute, Schema,
};
use alloc::format;
use alloc::vec;
use alloc::vec::Vec;

/// How much volume traded in each row of prices, the data behind a volume profile chart.
///
/// The rows are `row_size` tall and start at multiples of it, so a row size of 0.5 gives rows
/// from 100 to 100.5, from 100.5 to 101, and so on. Each bar spreads its volume evenly over its
/// range from low to high, so a row gets the share of the range it covers. A bar whose low and
/// high are in the same row puts all its volume there.
///
/// The input needs a time key and `f64` columns `high`, `low` and `volume`. The output is keyed
/// by price instead of time: `low` is where a row starts, `high` where it ends, and `volume` is
/// the volume traded in it. The rows run from the lowest low to the highest high, evenly
/// spaced, with a volume of 0 where no bar reached. Bars with a NaN or infinite price or volume,
/// or a high below their low, are left out.
///
/// It works the profile out from every bar on each update, at a cost of one step per bar and
/// row it covers. Wrap it in a [`Recomputed`](achart_core::Recomputed) to add it to a graph,
/// which then sends a revise from the lowest row that changed.
///
/// ```
/// use achart_core::{Graph, Recomputed};
/// use achart_transforms::VolumeProfile;
///
/// let mut graph = Graph::new();
/// graph.add_node(Box::new(Recomputed::new(VolumeProfile::new(0.5).unwrap())));
/// ```
#[derive(Clone, Debug)]
pub struct VolumeProfile {
    /// The height of a row, in price. Positive and finite.
    row_size: f64,
}

impl VolumeProfile {
    /// A profile with rows `row_size` tall.
    ///
    /// `None` unless `row_size` is positive and finite.
    #[must_use]
    pub fn new(row_size: f64) -> Option<Self> {
        (row_size.is_finite() && row_size > 0.0).then_some(Self { row_size })
    }

    /// The bar `(low, high, volume)` as the rows it covers, or `None` if it is left out.
    ///
    /// # Errors
    ///
    /// When a price is so far from 0 that its row number doesn't fit in an `i64`.
    fn rows_of(&self, low: f64, high: f64, volume: f64) -> Result<Option<BarRows>, NodeError> {
        if !(low.is_finite() && high.is_finite() && volume.is_finite()) || high < low {
            return Ok(None);
        }
        let first = self.row_number(low, floor)?;
        // A high on the line between two rows ends the bar in the row below the line. Division
        // can round a high just above its low onto the line below the low, so `max` keeps the
        // last row from coming before the first.
        let last = self.row_number(high, ceil)?.saturating_sub(1).max(first);
        Ok(Some(BarRows {
            first,
            last,
            low,
            high,
            volume,
        }))
    }

    /// The number of the row holding `price`, counting the row from 0 to `row_size` as row 0.
    /// `round` rounds the price in rows to a whole number, so `floor` gives the row holding it.
    fn row_number(&self, price: f64, round: fn(f64) -> Option<i64>) -> Result<i64, NodeError> {
        round(price / self.row_size).ok_or_else(|| NodeError {
            message: format!(
                "the price {price} is too far from 0 for rows {} tall",
                self.row_size
            ),
        })
    }

    /// Where row `row` starts.
    fn row_start(&self, row: i64) -> f64 {
        row_as_f64(row) * self.row_size
    }

    /// The volume of every row from `first` to `last` that `bars` reach.
    fn volumes(&self, bars: &[BarRows], first: i64, last: i64) -> Result<Vec<f64>, NodeError> {
        let count = row_count(first, last).ok_or_else(|| NodeError {
            message: format!(
                "rows {} tall split the prices from {} to {} into more than {MAX_ROWS} rows",
                self.row_size,
                self.row_start(first),
                self.row_start(last.saturating_add(1)),
            ),
        })?;
        let mut volumes = vec![0.0; count];
        for bar in bars {
            for (row, share) in self.shares(bar) {
                let index = usize::try_from(row - first).ok();
                if let Some(volume) = index.and_then(|index| volumes.get_mut(index)) {
                    *volume += share;
                }
            }
        }
        Ok(volumes)
    }

    /// Each row `bar` covers, with the part of its volume that goes there.
    fn shares(&self, bar: &BarRows) -> impl Iterator<Item = (i64, f64)> {
        let range = bar.high - bar.low;
        (bar.first..=bar.last).map(move |row| {
            if bar.first == bar.last {
                return (row, bar.volume);
            }
            let top = bar.high.min(self.row_start(row + 1));
            let bottom = bar.low.max(self.row_start(row));
            // Rounding can leave a sliver of a row slightly below zero.
            (row, bar.volume * ((top - bottom) / range).max(0.0))
        })
    }

    /// The output dataset: one row per entry of `volumes`, the first being row `first`.
    fn output(&self, first: i64, volumes: Vec<f64>) -> Result<Dataset, NodeError> {
        let rows = (first..).take(volumes.len());
        let lows = rows.clone().map(|row| self.row_start(row)).collect();
        let highs = rows.map(|row| self.row_start(row + 1)).collect();
        Dataset::new(
            vec![
                Column::new("low", ColumnValues::F64(lows)),
                Column::new("high", ColumnValues::F64(highs)),
                Column::new("volume", ColumnValues::F64(volumes)),
            ],
            Some("low"),
        )
        .map_err(|error| NodeError {
            message: format!("couldn't build the volume profile: {error}"),
        })
    }
}

impl Recompute for VolumeProfile {
    fn inputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: ["high", "low", "volume"]
                .map(|name| ColumnSpec::new(name, ColumnType::F64))
                .to_vec(),
            key: Some(ColumnType::Timestamp),
        }]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: OUTPUT_COLUMNS
                .map(|name| ColumnSpec::new(name, ColumnType::F64))
                .to_vec(),
            key: Some(ColumnType::F64),
        }]
    }

    fn recompute(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[&Dataset],
    ) -> Result<Vec<Dataset>, NodeError> {
        let [input] = inputs else {
            return Err(NodeError {
                message: format!("a volume profile has one input, got {}", inputs.len()),
            });
        };
        let [lows, highs, volumes] = ["low", "high", "volume"].map(|name| f64_column(input, name));
        let (lows, highs, volumes) = (lows?, highs?, volumes?);
        let mut bars = Vec::new();
        for ((&low, &high), &volume) in lows.iter().zip(highs).zip(volumes) {
            bars.extend(self.rows_of(low, high, volume)?);
        }
        let first = bars.iter().map(|bar| bar.first).min();
        let last = bars.iter().map(|bar| bar.last).max();
        let (Some(first), Some(last)) = (first, last) else {
            return Ok(vec![self.output(0, Vec::new())?]);
        };
        let volumes = self.volumes(&bars, first, last)?;
        Ok(vec![self.output(first, volumes)?])
    }
}

/// The most rows a profile may have. A 4K screen is 2160 pixels tall, so more rows than this
/// would be under a pixel each, and a row size that small is almost certainly a mistake that
/// would otherwise allocate without limit.
const MAX_ROWS: usize = 10_000;

/// The output's columns, in order. The first is the key.
const OUTPUT_COLUMNS: [&str; 3] = ["low", "high", "volume"];

/// One bar of the input as the rows it covers.
#[derive(Clone, Copy, Debug)]
struct BarRows {
    /// The first and last row it covers. `first <= last`.
    first: i64,
    last: i64,
    low: f64,
    high: f64,
    volume: f64,
}

/// How many rows run from `first` to `last`, or `None` if that is more than [`MAX_ROWS`].
fn row_count(first: i64, last: i64) -> Option<usize> {
    let count = usize::try_from(last.checked_sub(first)?.checked_add(1)?).ok()?;
    (count <= MAX_ROWS).then_some(count)
}

/// The `f64` column called `name` of `input`.
///
/// # Errors
///
/// When `input` lacks it. It doesn't happen in practice, because the graph checks the input
/// against [`VolumeProfile::inputs`] when it is connected.
fn f64_column<'a>(input: &'a Dataset, name: &str) -> Result<&'a [f64], NodeError> {
    match input.column(name).map(|column| &column.values) {
        Some(ColumnValues::F64(values)) => Ok(values),
        Some(
            ColumnValues::I64(_)
            | ColumnValues::Timestamp(_)
            | ColumnValues::Str(_)
            | ColumnValues::Bool(_),
        )
        | None => Err(NodeError {
            message: format!("the input has no f64 column `{name}`"),
        }),
    }
}

/// Every whole number up to 2^53 in size is an `f64`, so row numbers this size and below
/// convert both ways exactly.
const LARGEST_ROW: f64 = 9_007_199_254_740_992.0;

/// `x` rounded down to a whole number, or `None` if it is NaN or more than [`LARGEST_ROW`] in
/// size.
///
/// The crate is `no_std`, where `f64::floor` isn't available, so this rounds with casts.
#[expect(
    clippy::cast_possible_truncation,
    reason = "`x` is checked to be within ±2^53, which fits in an i64"
)]
fn floor(x: f64) -> Option<i64> {
    if x.is_nan() || x.abs() > LARGEST_ROW {
        return None;
    }
    // A cast rounds towards zero, which is down for positive numbers but up for negative ones.
    let truncated = x as i64;
    Some(if row_as_f64(truncated) > x {
        truncated - 1
    } else {
        truncated
    })
}

/// `x` rounded up to a whole number, under the same limits as [`floor`].
fn ceil(x: f64) -> Option<i64> {
    floor(-x).map(|row| -row)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "row numbers come from `floor`, which keeps them within ±2^53, where f64 is exact"
)]
const fn row_as_f64(row: i64) -> f64 {
    row as f64
}

#[cfg(test)]
mod tests;
