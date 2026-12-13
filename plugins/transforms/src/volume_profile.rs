//! The volume profile, written in the [`Recompute`] style.

use achart_core::{
    Column, ColumnMeta, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, NodeError,
    Recompute, Schema,
};
use alloc::format;
use alloc::vec;
use alloc::vec::Vec;

use crate::f64_column::F64Column;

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
/// spaced, with a volume of 0 where no bar reached. Each column has the metadata of the input
/// column's [`derived`](achart_core::ColumnMeta::derived) values, since row edges fall between
/// ticks and a bar's volume is split.
///
/// Bars it can't place are left out, so one bad bar from a feed doesn't stop the profile: a
/// missing, NaN or infinite price or volume, a negative volume, a high below the low, or a price
/// more than 2^53 rows from 0.
///
/// A profile has at most 10,000 rows. If the prices span more rows than that, the rows grow to
/// 2, 5, 10, 20, 50 and so on times `row_size`, the first of those that fits, and still start
/// at multiples of their size. A profile of a small row size keeps working as prices spread out
/// rather than failing, with rows that are coarser than asked for.
///
/// It works the profile out from every bar on each update, at a cost of one step per bar and
/// row it covers. Wrap it in a [`Recomputed`](achart_core::Recomputed) to add it to a graph,
/// which then sends a revise from the lowest row that changed.
///
/// ```
/// use achart_core::{Graph, NodeDescription, Recomputed};
/// use achart_transforms::VolumeProfile;
///
/// let mut graph = Graph::new();
/// let profile = Recomputed::new(VolumeProfile::new(0.5).unwrap());
/// // A host describes its nodes, so a replay or an undo can build them again.
/// let description = NodeDescription {
///     kind: "volume profile".to_owned(),
///     settings: Vec::new(),
///     settings_version: 1,
/// };
/// graph.add_node(Box::new(profile), description);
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
    fn rows_of(&self, low: f64, high: f64, volume: f64) -> Option<BarRows> {
        let placeable = low.is_finite() && high.is_finite() && volume.is_finite();
        if !placeable || high < low || volume < 0.0 {
            return None;
        }
        let first = self.price_in_rows(low, floor)?;
        // A high exactly on a line ends in the row under that line, hence the `- 1`. Dividing by
        // `row_size` can round a high that is barely above its low down past the low's line,
        // which would put `last` before `first`, so `max` holds it at `first`.
        let last = self.price_in_rows(high, ceil)?.saturating_sub(1).max(first);
        Some(BarRows {
            first,
            last,
            low,
            high,
            volume,
        })
    }

    /// `price` measured in rows from 0, rounded to a whole number by `round`.
    ///
    /// Row 0 runs from 0 to `row_size`. `floor` gives the row holding `price`, and `ceil` the
    /// line at the top of that row.
    fn price_in_rows(&self, price: f64, round: fn(f64) -> Option<i64>) -> Option<i64> {
        round(price / self.row_size)
    }

    /// Where row `row` starts.
    fn row_start(&self, row: i64) -> f64 {
        row_as_f64(row) * self.row_size
    }

    /// The volume of every row from `first` to `last` that `bars` reach.
    fn row_volumes(&self, bars: &[BarRows], first: i64, last: i64) -> Result<Vec<f64>, NodeError> {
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
            // A bar inside one row may have no range to divide by.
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
    ///
    /// `meta` holds the metadata of `low`, `high` and `volume`, in that order.
    fn output(
        &self,
        first: i64,
        volumes: Vec<f64>,
        meta: [ColumnMeta; 3],
    ) -> Result<Dataset, NodeError> {
        let [low_meta, high_meta, volume_meta] = meta;
        // The names and order must match `COLUMNS`, and the first is the key.
        let rows = (first..).take(volumes.len());
        let lows = rows.clone().map(|row| self.row_start(row)).collect();
        let highs = rows.map(|row| self.row_start(row + 1)).collect();
        Dataset::new(
            vec![
                Column::new("low", ColumnValues::F64(lows)).with_meta(low_meta),
                Column::new("high", ColumnValues::F64(highs)).with_meta(high_meta),
                Column::new("volume", ColumnValues::F64(volumes)).with_meta(volume_meta),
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
            columns: COLUMNS
                .map(|name| ColumnSpec::new(name, ColumnType::F64))
                .to_vec(),
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: COLUMNS
                .map(|name| ColumnSpec::new(name, ColumnType::F64))
                .to_vec(),
            key: Some(ColumnType::F64),
            tags: Vec::new(),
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
        let lows = F64Column::read(input, "low")?;
        let highs = F64Column::read(input, "high")?;
        let volumes = F64Column::read(input, "volume")?;
        let meta = [lows, highs, volumes].map(|column| column.meta().derived());
        let mut bars = Vec::new();
        for row in 0..input.row_count() {
            let (Some(low), Some(high), Some(volume)) =
                (lows.get(row), highs.get(row), volumes.get(row))
            else {
                continue;
            };
            // `rows_of` gives `None` for a bar that is left out, so `extend` adds nothing for it.
            bars.extend(self.rows_of(low, high, volume));
        }
        let first = bars.iter().map(|bar| bar.first).min();
        let last = bars.iter().map(|bar| bar.last).max();
        let (Some(first), Some(last)) = (first, last) else {
            return Ok(vec![self.output(0, Vec::new(), meta)?]);
        };
        let rows_per_row = rows_per_row(first, last).ok_or_else(|| NodeError {
            message: format!("couldn't fit prices from row {first} to row {last} into rows"),
        })?;
        let grown =
            Self::new(self.row_size * row_as_f64(rows_per_row)).ok_or_else(|| NodeError {
                message: format!(
                    "rows {rows_per_row} times {} tall are too tall",
                    self.row_size
                ),
            })?;
        // A row of the grown size holds `rows_per_row` rows of the asked-for size, so the rows a
        // bar covers are found by dividing, without placing it again.
        let in_grown_rows = |row: i64| row.div_euclid(rows_per_row);
        for bar in &mut bars {
            bar.first = in_grown_rows(bar.first);
            bar.last = in_grown_rows(bar.last);
        }
        let (first, last) = (in_grown_rows(first), in_grown_rows(last));
        let row_volumes = grown.row_volumes(&bars, first, last)?;
        Ok(vec![grown.output(first, row_volumes, meta)?])
    }
}

/// The most rows a profile may have. A 4K screen is 2160 pixels tall, so more rows than this
/// would be under a pixel each, and without a limit a small row size over prices far apart
/// would allocate without bound.
const MAX_ROWS: usize = 10_000;

/// The columns the input needs, and the columns of the output in order, whose first is its key.
const COLUMNS: [&str; 3] = ["low", "high", "volume"];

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

/// How many rows to merge into one so that rows `first` to `last` fit in [`MAX_ROWS`]: the
/// first of 1, 2, 5, 10, 20, 50 and so on that does. `None` only if it would overflow an `i64`.
fn rows_per_row(first: i64, last: i64) -> Option<i64> {
    let mut tens: i64 = 1;
    loop {
        for step in [1, 2, 5] {
            let merged = tens.checked_mul(step)?;
            if row_count(first.div_euclid(merged), last.div_euclid(merged)).is_some() {
                return Some(merged);
            }
        }
        tens = tens.checked_mul(10)?;
    }
}

/// The largest row number that converts to `f64` and back exactly (2^53).
pub(crate) const LARGEST_ROW: f64 = 9_007_199_254_740_992.0;

/// `x` rounded down to a whole number, or `None` if it is NaN or beyond ±[`LARGEST_ROW`].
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

/// A row number as an `f64`, exact within ±[`LARGEST_ROW`].
#[expect(
    clippy::cast_precision_loss,
    reason = "row numbers come from `floor`, which keeps them within ±2^53, where f64 is exact"
)]
const fn row_as_f64(row: i64) -> f64 {
    row as f64
}

#[cfg(test)]
mod tests;
