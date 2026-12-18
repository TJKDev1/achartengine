//! Precomputed summaries of fixed-size row blocks for level of detail and axis fitting (#293).
//!
//! Each [`Dataset`](crate::Dataset) with at least [`BLOCK_SIZE`] rows keeps one [`F64Block`] per
//! full block of every `f64` column and updates only the blocks an edit touches, so series drawing
//! and axis fitting skip interior blocks instead of visiting every row in view.

use alloc::vec::Vec;
use core::ops::Range;

use crate::column::{Column, ColumnValues};
use crate::dataset::Dataset;

/// Number of consecutive rows summarized by one [`F64Block`].
///
/// A power of two compiles block indexing to shifts and masks. At 64 rows, a 1,000,000-row
/// column holds 15,625 blocks (375 KB, under 5% of the column's 8 MB).
pub const BLOCK_SIZE: usize = 64;

/// Words stored per `(block, f64 column)` entry in [`BlockTable`]: `[min_bits, max_bits, meta]`.
const WORDS_PER_ENTRY: usize = 3;

/// Precomputed summary of [`BLOCK_SIZE`] consecutive rows of an `f64` column.
///
/// `min` and `max` are the lowest and highest valid finite values in the block, or
/// `f64::INFINITY` and `f64::NEG_INFINITY` if the block has none. When rows tie for `min` or
/// `max`, `min_offset` and `max_offset` name the earliest row in the block (`0..BLOCK_SIZE`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct F64Block {
    /// Lowest valid finite value in the block, or `f64::INFINITY` if none.
    pub min: f64,
    /// Highest valid finite value in the block, or `f64::NEG_INFINITY` if none.
    pub max: f64,
    /// Row offset within the block (`0..BLOCK_SIZE`) of the first row holding `min`.
    pub min_offset: u8,
    /// Row offset within the block (`0..BLOCK_SIZE`) of the first row holding `max`.
    pub max_offset: u8,
    /// `true` when every row in the block is valid and finite.
    pub all_finite: bool,
}

impl F64Block {
    /// Whether every row in the block is valid, finite and inside the half-open `range`.
    #[must_use]
    pub fn all_in_range(self, range: &Range<f64>) -> bool {
        self.all_finite && self.min >= range.start && self.max < range.end
    }
}

/// Lowest and highest values of a row range, with the earliest row holding each.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowExtremes {
    /// Lowest value in the range.
    pub min: f64,
    /// Earliest row in the range holding `min`.
    pub min_row: usize,
    /// Highest value in the range.
    pub max: f64,
    /// Earliest row in the range holding `max`.
    pub max_row: usize,
}

/// Borrowed view of the precomputed [`F64Block`] summaries for one `f64` column of a [`Dataset`].
#[derive(Clone, Copy, Debug)]
pub struct F64Blocks<'a> {
    words: &'a [u64],
}

impl F64Blocks<'_> {
    /// Number of complete [`BLOCK_SIZE`]-row blocks summarized for this column.
    #[must_use]
    pub const fn len(self) -> usize {
        self.words.len() / WORDS_PER_ENTRY
    }

    /// Whether the column has no complete blocks.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.words.is_empty()
    }

    /// The summary of block `index` (covering rows `index * BLOCK_SIZE..(index + 1) * BLOCK_SIZE`),
    /// or `None` if `index >= self.len()`.
    #[inline]
    #[must_use]
    pub fn get(self, index: usize) -> Option<F64Block> {
        let &[min, max, meta] = self.words.as_chunks::<WORDS_PER_ENTRY>().0.get(index)?;
        let [min_offset, max_offset, all_finite, ..] = meta.to_le_bytes();
        Some(F64Block {
            min: f64::from_bits(min),
            max: f64::from_bits(max),
            min_offset,
            max_offset,
            all_finite: all_finite != 0,
        })
    }

    #[inline]
    fn block_in_range(self, index: usize, safe: &Range<f64>) -> Option<F64Block> {
        self.get(index).filter(|block| block.all_in_range(safe))
    }

    /// Whether every block touching `rows` is precomputed and has every row valid, finite and
    /// inside the half-open `safe` range.
    ///
    /// Passing `f64::NEG_INFINITY..f64::INFINITY` checks only that every touching block is
    /// precomputed and all-finite.
    #[must_use]
    pub fn all_in_range(self, rows: Range<usize>, safe: &Range<f64>) -> bool {
        if rows.is_empty() {
            return true;
        }
        let first_block = rows.start / BLOCK_SIZE;
        let last_block = (rows.end - 1) / BLOCK_SIZE;
        for block_index in first_block..=last_block {
            if self.block_in_range(block_index, safe).is_none() {
                return false;
            }
        }
        true
    }

    /// Exact [`RowExtremes`] of `rows` in `values` when every block touching `rows` is precomputed
    /// and has every row valid, finite and inside `safe`.
    ///
    /// `values` must be the `f64` slice of the column this view came from. Returns `None` if
    /// `rows` is empty, reaches past `values`, or touches a block that isn't precomputed or leaves
    /// `safe`, so callers fall back to scanning row by row.
    #[must_use]
    pub fn extremes_in_range(
        self,
        values: &[f64],
        rows: Range<usize>,
        safe: &Range<f64>,
    ) -> Option<RowExtremes> {
        if rows.is_empty() || rows.end > values.len() {
            return None;
        }
        let mut extremes = RowExtremes {
            min: f64::INFINITY,
            min_row: 0,
            max: f64::NEG_INFINITY,
            max_row: 0,
        };
        let first_full = rows.start.div_ceil(BLOCK_SIZE);
        let end_full = rows.end / BLOCK_SIZE;
        let head_end = if first_full > end_full {
            rows.end
        } else {
            first_full * BLOCK_SIZE
        };
        if rows.start != head_end {
            self.block_in_range(rows.start / BLOCK_SIZE, safe)?;
            scan_into(values, rows.start..head_end, &mut extremes);
        }
        if head_end < rows.end {
            for block_index in first_full..end_full {
                let block = self.block_in_range(block_index, safe)?;
                let start = block_index * BLOCK_SIZE;
                if block.min < extremes.min {
                    extremes.min = block.min;
                    extremes.min_row = start + usize::from(block.min_offset);
                }
                if block.max > extremes.max {
                    extremes.max = block.max;
                    extremes.max_row = start + usize::from(block.max_offset);
                }
            }
            let tail_start = end_full * BLOCK_SIZE;
            if tail_start < rows.end {
                self.block_in_range(end_full, safe)?;
                scan_into(values, tail_start..rows.end, &mut extremes);
            }
        }
        Some(extremes)
    }
}

/// Per-column [`F64Block`] summaries for every `f64` column of a [`Dataset`].
///
/// Each `f64` column keeps its own contiguous `Vec<u64>` of `[min_bits, max_bits, meta]` triples
/// so single-column scans stay in L2 cache, appends never shift neighbouring columns, and wasm
/// builds reuse `Validity`'s `Vec<u64>` instantiations.
#[derive(Clone, Debug, Default)]
pub(crate) struct BlockTable {
    columns: Vec<Vec<u64>>,
}

impl BlockTable {
    /// Rebuilds or updates `self` after replacing `rows` with `inserted` rows across `columns`,
    /// leaving `row_count` rows in each column.
    pub(crate) fn sync(
        &mut self,
        columns: &[Column],
        rows: Range<usize>,
        inserted: usize,
        row_count: usize,
    ) {
        let total = row_count / BLOCK_SIZE;
        if total == 0 {
            self.columns.clear();
            return;
        }
        let new_len = total * WORDS_PER_ENTRY;
        let first = rows.start / BLOCK_SIZE;
        let end = if rows.len() == inserted {
            rows.end.div_ceil(BLOCK_SIZE).min(total)
        } else {
            total
        };
        let mut slot = 0_usize;
        for column in columns {
            let ColumnValues::F64(values) = &column.values else {
                continue;
            };
            if slot == self.columns.len() {
                self.columns.push(Vec::new());
            }
            if let Some(words) = self.columns.get_mut(slot) {
                words.resize(new_len, 0);
                for index in first..end {
                    write_block(
                        words,
                        index,
                        summarize_at(column, values, index * BLOCK_SIZE),
                    );
                }
            }
            slot += 1;
        }
    }

    /// Precomputed summaries for the `f64` column named `name` in `dataset`, if it exists.
    pub(crate) fn find<'a>(dataset: &'a Dataset, name: &str) -> Option<F64Blocks<'a>> {
        let mut slot = 0_usize;
        for col in dataset.columns() {
            if !matches!(col.values, ColumnValues::F64(_)) {
                continue;
            }
            if col.name == name {
                let words = dataset
                    .blocks()
                    .columns
                    .get(slot)
                    .map_or(&[][..], Vec::as_slice);
                return Some(F64Blocks { words });
            }
            slot += 1;
        }
        None
    }
}

fn write_block(words: &mut [u64], index: usize, block: F64Block) {
    if let Some([min, max, meta]) = words.as_chunks_mut::<WORDS_PER_ENTRY>().0.get_mut(index) {
        *min = block.min.to_bits();
        *max = block.max.to_bits();
        *meta = u64::from_le_bytes([
            block.min_offset,
            block.max_offset,
            u8::from(block.all_finite),
            0,
            0,
            0,
            0,
            0,
        ]);
    }
}

fn scan_into(values: &[f64], rows: Range<usize>, extremes: &mut RowExtremes) {
    let Some(slice) = values.get(rows.clone()) else {
        return;
    };
    for (offset, &value) in slice.iter().enumerate() {
        let row = rows.start + offset;
        if value < extremes.min {
            extremes.min = value;
            extremes.min_row = row;
        }
        if value > extremes.max {
            extremes.max = value;
            extremes.max_row = row;
        }
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "slice length is BLOCK_SIZE (64), so every offset fits in u8"
)]
fn summarize_at(column: &Column, values: &[f64], start: usize) -> F64Block {
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    let mut min_offset = 0_u8;
    let mut max_offset = 0_u8;
    let mut all_finite = false;
    if let Some(slice) = values.get(start..start + BLOCK_SIZE) {
        all_finite = true;
        for (offset, &value) in slice.iter().enumerate() {
            if column.is_valid(start + offset) && value.is_finite() {
                if value < min {
                    min = value;
                    min_offset = offset as u8;
                }
                if value > max {
                    max = value;
                    max_offset = offset as u8;
                }
            } else {
                all_finite = false;
            }
        }
    }
    F64Block {
        min,
        max,
        min_offset,
        max_offset,
        all_finite,
    }
}

#[cfg(test)]
mod tests;
