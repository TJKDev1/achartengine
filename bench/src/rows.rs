//! The standard chart's rows: one-minute bars from the random walk of `achart-sources`.
//!
//! A million steps of the walk take about 0.4 s on the reference machine and 95 s under
//! Callgrind, where each counted benchmark at a million rows would take them again in its
//! setup. So `benches/counts.rs` writes the walk's bars to a file with [`write_walk`] before its
//! benchmarks start, outside Valgrind, and each benchmark's [`Walk`] reads them from there
//! (see [`PREPARED_VARIABLE`](crate::PREPARED_VARIABLE)). The file holds the same bars the walk
//! makes.

use std::fs::File;
use std::io::{BufWriter, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

use achart_core::{Change, Column, ColumnValues, Context, Dataset, Rng, Timestamp};
use achart_sources::RandomWalk;

use crate::{Error, SEED};

/// One minute in nanoseconds, the time between two bars.
pub const MINUTE: i64 = 60_000_000_000;

/// When the first bar opens: 2026-01-05 00:00 UTC, a Monday.
pub const FIRST_BAR: Timestamp = Timestamp(1_767_571_200_000_000_000);

/// The file of the walk's bars in the prepared folder.
pub const WALK_FILE: &str = "walk.bin";

/// The bars [`write_walk`] writes for the counted benchmarks: a million for the largest
/// scenarios, and 1,000 more, since a scenario takes up to 1,000 bars after its rows. A
/// graph step at a million rows takes 2, and a dataset reset at 100,000 rows takes another
/// 100,000, which are within the first million.
pub const WALK_FILE_ROWS: usize = 1_001_000;

/// The bytes of one bar in the file: its time as an `i64`, then its open, high, low, close and
/// volume as `f64`s, each little-endian.
const BAR_BYTES: usize = 6 * 8;

/// The price the walk starts at.
const START_PRICE: f64 = 100.0;

/// How far a bar's close may move from its open, as a share of the price.
const VOLATILITY: f64 = 0.002;

/// The time of bar `row`.
#[must_use]
pub fn bar_time(row: usize) -> Timestamp {
    let row = i64::try_from(row).unwrap_or(i64::MAX);
    Timestamp(FIRST_BAR.0.saturating_add(row.saturating_mul(MINUTE)))
}

/// A walk that makes bars from the scenarios' seed, as the graph's would, or reads them from a
/// file [`write_walk`] wrote.
///
/// The walk is updated outside a graph, with a [`Context`] of its own, so a million bars take
/// a million calls to the node and no graph steps.
#[derive(Clone, Debug)]
pub struct Walk {
    source: Source,
    next_row: usize,
}

/// Where a [`Walk`]'s bars come from.
#[derive(Clone, Debug)]
enum Source {
    /// The random walk's node, stepped once per bar.
    Node { node: RandomWalk, rng: Rng },
    /// A file [`write_walk`] wrote.
    File(PathBuf),
}

impl Walk {
    /// A walk whose first bar is at [`FIRST_BAR`]. It reads [`WALK_FILE`] in the prepared
    /// folder if there is one, and steps the node otherwise.
    ///
    /// # Errors
    ///
    /// Never for these constants; the walk's constructor returns an `Option`.
    pub fn new() -> Result<Self, Error> {
        match crate::prepared_folder() {
            Some(folder) => Ok(Self::from_file(folder.join(WALK_FILE))),
            None => Self::from_node(),
        }
    }

    /// A walk that steps the random walk's node for each bar.
    ///
    /// # Errors
    ///
    /// As [`new`](Self::new).
    pub fn from_node() -> Result<Self, Error> {
        let node = RandomWalk::new(START_PRICE, VOLATILITY)
            .ok_or_else(|| Error::new("the walk's start price or volatility is out of range"))?;
        Ok(Self {
            source: Source::Node {
                node,
                rng: Rng::new(SEED),
            },
            next_row: 0,
        })
    }

    /// A walk that reads its bars from `path`, a file [`write_walk`] wrote.
    #[must_use]
    pub fn from_file(path: impl Into<PathBuf>) -> Self {
        Self {
            source: Source::File(path.into()),
            next_row: 0,
        }
    }

    /// The next `count` bars, as one dataset.
    ///
    /// # Errors
    ///
    /// If the walk fails, which it does only when its prices overflow, or `count` is 0. A walk
    /// from a file fails if the file can't be read or holds fewer bars.
    pub fn bars(&mut self, count: usize) -> Result<Dataset, Error> {
        if count == 0 {
            return Err(Error::new("a walk can't make 0 bars"));
        }
        let first = self.next_row;
        let columns = match &mut self.source {
            Source::Node { node, rng } => walked_columns(node, rng, first, count)?,
            Source::File(path) => read_columns(path, first, count)?,
        };
        self.next_row = first.saturating_add(count);
        Dataset::new(columns, Some("time")).map_err(|error| Error::context("the bars", error))
    }

    /// The next bar, as a dataset of one row.
    ///
    /// # Errors
    ///
    /// As [`bars`](Self::bars).
    pub fn next_bar(&mut self) -> Result<Dataset, Error> {
        self.bars(1)
    }
}

/// The first `count` bars of a walk from its node, written to `path` for [`Walk::from_file`].
///
/// # Errors
///
/// If the walk fails or the file can't be written.
pub fn write_walk(path: &Path, count: usize) -> Result<(), Error> {
    let bars = Walk::from_node()?.bars(count)?;
    let failed = |error| Error::context(&path.display().to_string(), error);
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(failed)?;
    }
    let mut file = BufWriter::new(File::create(path).map_err(failed)?);
    for row in 0..count {
        for column in bars.columns() {
            let bytes = match &column.values {
                ColumnValues::Timestamp(values) => values.get(row).map(|time| time.0.to_le_bytes()),
                ColumnValues::F64(values) => values.get(row).map(|value| value.to_le_bytes()),
                ColumnValues::I64(_) | ColumnValues::Str(_) | ColumnValues::Bool(_) => None,
            };
            let bytes = bytes.ok_or_else(|| Error::new("a bar's column isn't a time or an f64"))?;
            file.write_all(&bytes).map_err(failed)?;
        }
    }
    file.flush().map_err(failed)
}

/// `count` bars from the walk's node, the first at row `first`, as the bars' columns.
fn walked_columns(
    node: &mut RandomWalk,
    rng: &mut Rng,
    first: usize,
    count: usize,
) -> Result<Vec<Column>, Error> {
    let mut columns: Vec<Column> = Vec::new();
    for row in first..first.saturating_add(count) {
        let bar = walked_bar(node, rng, row)?;
        if columns.is_empty() {
            columns = bar.columns().to_vec();
            continue;
        }
        for (column, value) in columns.iter_mut().zip(bar.columns()) {
            push_value(column, value)?;
        }
    }
    Ok(columns)
}

/// Bar `row` of the walk, as a dataset of one row, from one update of its node.
fn walked_bar(node: &mut RandomWalk, rng: &mut Rng, row: usize) -> Result<Dataset, Error> {
    let mut context = Context::new(bar_time(row), rng, false);
    let changes = achart_core::Node::update(node, &mut context, &[])
        .map_err(|error| Error::context("the random walk", error))?;
    match changes.into_iter().flatten().next() {
        Some(Change::Append(bar)) => Ok(bar),
        Some(Change::Reset(_) | Change::UpdateLast(_) | Change::Revise { .. }) | None => {
            Err(Error::new("the random walk didn't append one bar"))
        }
    }
}

/// `count` bars from the file at `path`, the first at row `first`, as the bars' columns.
fn read_columns(path: &Path, first: usize, count: usize) -> Result<Vec<Column>, Error> {
    let failed = |error| Error::context(&path.display().to_string(), error);
    let mut file = File::open(path).map_err(failed)?;
    let too_far = || {
        Error::new(format!(
            "{count} bars from bar {first} overflow a file offset"
        ))
    };
    let offset = first.checked_mul(BAR_BYTES).ok_or_else(too_far)?;
    let length = count.checked_mul(BAR_BYTES).ok_or_else(too_far)?;
    file.seek(SeekFrom::Start(u64::try_from(offset).map_err(Error::new)?))
        .map_err(failed)?;
    let mut bytes = vec![0; length];
    file.read_exact(&mut bytes).map_err(|error| {
        Error::context(
            &path.display().to_string(),
            format!("reading {count} bars from bar {first}: {error}"),
        )
    })?;
    let mut time = Vec::with_capacity(count);
    let mut values: [Vec<f64>; 5] = std::array::from_fn(|_| Vec::with_capacity(count));
    for bar in bytes.chunks_exact(BAR_BYTES) {
        // Chunks of 8 bytes always convert.
        let mut numbers = bar
            .chunks_exact(8)
            .map(|number| <[u8; 8]>::try_from(number).unwrap_or_default());
        time.push(Timestamp(i64::from_le_bytes(
            numbers.next().unwrap_or_default(),
        )));
        for (column, number) in values.iter_mut().zip(numbers) {
            column.push(f64::from_le_bytes(number));
        }
    }
    let [open, high, low, close, volume] = values;
    Ok(vec![
        Column::new("time", ColumnValues::Timestamp(time)),
        Column::new("open", ColumnValues::F64(open)),
        Column::new("high", ColumnValues::F64(high)),
        Column::new("low", ColumnValues::F64(low)),
        Column::new("close", ColumnValues::F64(close)),
        Column::new("volume", ColumnValues::F64(volume)),
    ])
}

/// `count` bars from a fresh [`Walk`].
///
/// # Errors
///
/// As [`Walk::bars`].
pub fn bars(count: usize) -> Result<Dataset, Error> {
    Walk::new()?.bars(count)
}

/// Adds the one value of `bar`'s column to `column`. Bars are built in columns, since a million
/// appends of one-row datasets would check the key a million times.
fn push_value(column: &mut Column, bar: &Column) -> Result<(), Error> {
    match (&mut column.values, &bar.values) {
        (ColumnValues::Timestamp(values), ColumnValues::Timestamp(value)) => {
            values.extend_from_slice(value);
        }
        (ColumnValues::F64(values), ColumnValues::F64(value)) => values.extend_from_slice(value),
        (
            ColumnValues::Timestamp(_)
            | ColumnValues::F64(_)
            | ColumnValues::I64(_)
            | ColumnValues::Str(_)
            | ColumnValues::Bool(_),
            _,
        ) => return Err(Error::new("a bar's column isn't a time or an f64")),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
