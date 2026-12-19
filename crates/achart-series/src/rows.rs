//! Reading a dataset for a series (its time key, its columns, the rows in view) and building what
//! a series' bind returns.
//!
//! The series in this crate use these, and so can series in other crates, such as the candles of
//! `achart-market-series`, so every series reads missing values and places bars the same way.

use achart_core::{
    Column, ColumnSpec, ColumnType, ColumnValues, Dataset, F64Blocks, Schema, StrValues, Timestamp,
};
use achart_view::{AxisFit, FitColumn, XScale, YScale, pixel_columns};
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

use crate::SeriesError;

/// The time key of `dataset`.
///
/// # Errors
///
/// [`SeriesError::NoTimeKey`] when the dataset has no key, or its key isn't a timestamp column.
pub fn time_key(dataset: &Dataset) -> Result<&[Timestamp], SeriesError> {
    match dataset.key().map(|key| &key.values) {
        Some(ColumnValues::Timestamp(times)) => Ok(times),
        Some(
            ColumnValues::F64(_)
            | ColumnValues::I64(_)
            | ColumnValues::Str(_)
            | ColumnValues::Bool(_),
        )
        | None => Err(SeriesError::NoTimeKey),
    }
}

/// The `f64` column of `dataset` called `name`.
///
/// # Errors
///
/// [`SeriesError::MissingColumn`] when the dataset has no column called `name`, or it holds
/// another type.
pub fn f64_column<'a>(dataset: &'a Dataset, name: &str) -> Result<F64Column<'a>, SeriesError> {
    match (
        dataset.column(name).map(|column| (column, &column.values)),
        dataset.f64_blocks(name),
    ) {
        (Some((column, ColumnValues::F64(values))), Some(blocks)) => Ok(F64Column {
            column,
            values,
            blocks,
        }),
        (
            Some((
                _,
                ColumnValues::F64(_)
                | ColumnValues::I64(_)
                | ColumnValues::Timestamp(_)
                | ColumnValues::Str(_)
                | ColumnValues::Bool(_),
            ))
            | None,
            _,
        ) => Err(SeriesError::MissingColumn(String::from(name))),
    }
}

/// The string column of `dataset` called `name`.
///
/// # Errors
///
/// [`SeriesError::MissingStrColumn`] when the dataset has no column called `name`, or it holds
/// another type.
pub fn str_column<'a>(dataset: &'a Dataset, name: &str) -> Result<StrColumn<'a>, SeriesError> {
    let column = dataset.column(name);
    match column.map(|column| (column, &column.values)) {
        Some((column, ColumnValues::Str(values))) => Ok(StrColumn { column, values }),
        Some((
            _,
            ColumnValues::F64(_)
            | ColumnValues::I64(_)
            | ColumnValues::Timestamp(_)
            | ColumnValues::Bool(_),
        ))
        | None => Err(SeriesError::MissingStrColumn(String::from(name))),
    }
}

/// A string column that reads a missing row as no string.
#[derive(Clone, Copy, Debug)]
pub struct StrColumn<'a> {
    column: &'a Column,
    values: &'a StrValues,
}

impl<'a> StrColumn<'a> {
    /// The string in `row`, or `None` if the row has none or is past the last row.
    #[must_use]
    pub fn get(self, row: usize) -> Option<&'a str> {
        self.column
            .is_valid(row)
            .then(|| self.values.get(row))
            .flatten()
    }
}

/// An `f64` column that reads a missing row as NaN.
///
/// Series skip a NaN value or break a line at it, so a missing value draws as a gap without each
/// series checking the column's validity.
#[derive(Clone, Copy, Debug)]
pub struct F64Column<'a> {
    column: &'a Column,
    values: &'a [f64],
    blocks: F64Blocks<'a>,
}

impl<'a> F64Column<'a> {
    /// Precomputed block summaries of this column.
    pub(crate) const fn blocks(self) -> F64Blocks<'a> {
        self.blocks
    }

    /// Raw slice of values of this column.
    pub(crate) const fn values(self) -> &'a [f64] {
        self.values
    }

    /// The value of `row`, NaN if the row has none, or `None` past the last row.
    #[inline]
    #[must_use]
    pub fn get(self, row: usize) -> Option<f64> {
        let value = *self.values.get(row)?;
        let valid = self
            .column
            .validity
            .as_ref()
            .is_none_or(|bitmap| bitmap.get(row) == Some(true));
        Some(if valid { value } else { f64::NAN })
    }

    /// The values in row order, NaN where a row has none.
    pub fn iter(self) -> impl Iterator<Item = f64> + 'a {
        (0..self.values.len()).filter_map(move |row| self.get(row))
    }
}

/// The rows in view grouped by pixel column, and how far apart bars drawn for them are.
#[derive(Clone, Debug, PartialEq)]
pub struct Columns {
    rows: Vec<Range<usize>>,
    spacing: f32,
}

impl Columns {
    /// Groups the rows of `times` in view of `x` by [`pixel_columns`].
    #[must_use]
    pub fn in_view(times: &[Timestamp], x: &XScale) -> Self {
        let columns = pixel_columns(times, visible(times, x), x);
        let width = columns.width();
        let mut rows = Vec::new();
        let mut merged = false;
        let mut prev: Option<f32> = None;
        let mut gap: Option<f32> = None;
        for column in columns {
            merged |= holds_several_times(times, &column);
            if let Some(&time) = times.get(column.start) {
                let center = to_f32(x.pixel_of(time));
                if let Some(before) = prev {
                    let step = (center - before).abs();
                    gap = Some(gap.map_or(step, |smallest| smallest.min(step)));
                }
                prev = Some(center);
            }
            rows.push(column);
        }
        if merged {
            let step = to_f32(width);
            gap = Some(gap.map_or(step, |smallest| smallest.min(step)));
        }
        Self {
            spacing: gap.unwrap_or_else(|| to_f32(x.pixels().max() - x.pixels().min())),
            rows,
        }
    }

    /// The rows of each pixel column that holds any, in order.
    #[must_use]
    pub fn rows(&self) -> &[Range<usize>] {
        &self.rows
    }

    /// The smallest gap in pixels between the first rows of neighbouring columns.
    ///
    /// A column that merges rows at several times counts its own pixel width as a gap, since the
    /// rows it merges were closer than that. One pair of columns much closer than the rest
    /// narrows every bar. With fewer than two columns and no merging, the spacing is the pixel
    /// width of the whole time scale.
    #[must_use]
    pub const fn spacing(&self) -> f32 {
        self.spacing
    }
}

/// The rows of `times` inside the domain of `x`, plus one row on each side if there is one.
///
/// The extra rows let a line run to the edge of the view instead of stopping at the last row
/// inside it. `times` must be ascending, as a dataset's key always is.
#[must_use]
pub fn visible(times: &[Timestamp], x: &XScale) -> Range<usize> {
    let (first, last) = (x.start().min(x.end()), x.start().max(x.end()));
    let start = times.partition_point(|&time| time < first);
    let end = times.partition_point(|&time| time <= last);
    start.saturating_sub(1)..end.saturating_add(1).min(times.len())
}

/// The width of bars `spacing` pixels apart: `fraction` of the spacing, and at least one pixel.
/// A `fraction` outside 0 to 1 is clamped to that range.
#[must_use]
pub fn bar_width(spacing: f32, fraction: f32) -> f32 {
    (spacing * fraction.max(0.0).min(1.0)).max(1.0)
}

/// Conservative half-open value range whose pixels on `y` are guaranteed to be finite `f32`s.
///
/// Series pass this range to [`F64Blocks::extremes_in_range`](achart_core::F64Blocks::extremes_in_range)
/// and [`F64Blocks::all_in_range`](achart_core::F64Blocks::all_in_range) so blocks whose values
/// stay inside the range skip per-row `pixel_of` checks.
#[must_use]
pub fn safe_y_range(y: &YScale) -> Option<Range<f64>> {
    let (lo, hi) = match y {
        YScale::Linear(_) => (-1e15, 1e15),
        YScale::Log(_) => (f64::MIN_POSITIVE, f64::MAX),
    };
    (to_f32(y.pixel_of(lo)).is_finite() && to_f32(y.pixel_of(hi)).is_finite()).then_some(lo..hi)
}

/// Narrows a pixel position from the `f64` of the scales to the `f32` of draw commands.
#[expect(
    clippy::cast_possible_truncation,
    reason = "pixel positions are far inside f32's range, and rounding to f32 is the point"
)]
#[must_use]
pub const fn to_f32(position: f64) -> f32 {
    position as f32
}

/// Whether the rows of `column` have more than one time, so a bar drawn for them merges bars.
fn holds_several_times(times: &[Timestamp], column: &Range<usize>) -> bool {
    let last = column.end.checked_sub(1).and_then(|row| times.get(row));
    times.get(column.start) != last
}

/// A schema keyed by time, with `f64` columns called `columns`, for [`Bound::inputs`](crate::Bound::inputs).
#[must_use]
pub fn time_keyed(columns: &[&str]) -> Schema {
    let mut specs = Vec::with_capacity(columns.len());
    for &name in columns {
        specs.push(ColumnSpec::new(name, ColumnType::F64));
    }
    Schema {
        columns: specs,
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

/// An axis fit of `columns` of input `input`, including `include`, for
/// [`Bound::fit`](crate::Bound::fit).
#[must_use]
pub fn fit(input: usize, columns: &[&str], include: &[f64]) -> AxisFit {
    let mut specs = Vec::with_capacity(columns.len());
    for &column in columns {
        specs.push(FitColumn {
            input,
            column: column.into(),
        });
    }
    AxisFit {
        columns: specs,
        include: include.to_vec(),
    }
}

/// The dataset of input `index` of the datasets a series' draw was given.
///
/// # Errors
///
/// [`SeriesError::MissingInput`] if there is none.
pub fn input<'a>(inputs: &[&'a Dataset], index: usize) -> Result<&'a Dataset, SeriesError> {
    inputs
        .get(index)
        .copied()
        .ok_or(SeriesError::MissingInput(index))
}

#[cfg(test)]
mod tests {
    use super::{f64_column, time_key, visible};
    use crate::SeriesError;
    use crate::test_support::{bars, closes, time_scale, without};
    use achart_core::{Column, ColumnValues, Dataset, Timestamp};
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    #[test]
    fn visible_rows_reach_one_past_each_edge() {
        let times: Vec<Timestamp> = [10, 20, 30, 40, 50].map(Timestamp).to_vec();
        let cases = [
            ((25, 35), 1..4, "one row inside, a neighbour each side"),
            ((20, 40), 0..5, "rows on the edges count as inside"),
            ((0, 100), 0..5, "everything"),
            ((35, 25), 1..4, "a reversed scale"),
            (
                (60, 70),
                4..5,
                "after the last row, which still shows its edge",
            ),
            ((0, 5), 0..1, "before the first row"),
            ((31, 39), 2..4, "between two rows"),
        ];
        for ((start, end), expected, case) in cases {
            let x = time_scale(start, end, 0.0, 100.0);
            assert_eq!(visible(&times, &x), expected, "{case}");
        }
        assert_eq!(
            visible(&[], &time_scale(0, 1, 0.0, 1.0)),
            0..0,
            "no rows at all"
        );
    }

    #[test]
    fn a_missing_value_reads_as_nan() {
        let dataset = without(&closes(&[1.0, 2.0, 3.0]), "close", &[1]);
        let close = f64_column(&dataset, "close").unwrap();
        let read: Vec<f64> = close.iter().collect();
        assert_eq!(read.len(), 3, "a value for every row");
        assert_eq!((read[0], read[2]), (1.0, 3.0), "rows with a value");
        assert!(read[1].is_nan(), "the missing row");
        assert_eq!(close.get(0), Some(1.0), "row 0");
        assert!(close.get(1).is_some_and(f64::is_nan), "row 1");
        assert_eq!(close.get(3), None, "past the last row");
    }

    #[test]
    fn columns_are_found_by_type() {
        let bars = bars(&[(1, [1.0, 2.0, 0.5, 1.5])]);
        assert_eq!(time_key(&bars), Ok(&[Timestamp(1)][..]), "the time key");
        let values = |name| f64_column(&bars, name).map(|column| column.iter().collect::<Vec<_>>());
        assert_eq!(values("close"), Ok(vec![1.5]), "an f64 column");
        assert_eq!(
            values("time"),
            Err(SeriesError::MissingColumn(String::from("time"))),
            "a column of another type"
        );
        assert_eq!(
            values("volume"),
            Err(SeriesError::MissingColumn(String::from("volume"))),
            "a column that isn't there"
        );
        let unkeyed = Dataset::new(
            vec![Column::new("close", ColumnValues::F64(vec![1.0]))],
            None,
        )
        .unwrap();
        assert_eq!(time_key(&unkeyed), Err(SeriesError::NoTimeKey), "no key");
        let counted = Dataset::new(
            vec![Column::new("n", ColumnValues::I64(vec![1]))],
            Some("n"),
        )
        .unwrap();
        assert_eq!(
            time_key(&counted),
            Err(SeriesError::NoTimeKey),
            "an i64 key"
        );
    }

    #[test]
    fn columns_spacing_uses_merged_width_and_nonzero_pixel_origin() {
        // Two distinct times in one pixel column: no neighbouring column pair, so `merged`
        // narrows spacing from the full 100 px span to one pixel column (1 px).
        let x = time_scale(0, 1_000, 0.0, 100.0);
        let merged = super::Columns::in_view(&[Timestamp(1), Timestamp(2)], &x);
        assert_eq!(
            merged.rows(),
            core::slice::from_ref(&(0..2)),
            "one merged column"
        );
        assert!(
            (merged.spacing() - 1.0).abs() < 1e-4,
            "merged column spacing is one column width, got {}",
            merged.spacing()
        );

        // Single row on a scale whose pixel span starts away from 0: spacing is max - min.
        let shifted = time_scale(0, 1_000, 20.0, 120.0);
        let single = super::Columns::in_view(&[Timestamp(500)], &shifted);
        assert!(
            (single.spacing() - 100.0).abs() < 1e-4,
            "single column spacing is pixel width 100, got {}",
            single.spacing()
        );
    }
}
