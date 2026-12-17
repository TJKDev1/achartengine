//! Projects a series' changes to the columns Bind declared and splits large resets into Feed
//! chunks of at most [`MAX_RESET_FEED_BYTES`](super::MAX_RESET_FEED_BYTES) bytes (ADR 0065).

use achart_abi::encode_feed;
use achart_core::{Change, Dataset, Schema};
use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

use super::SeriesCallError;

/// One input's reset dataset being split into chunks for a series with `inputs_len` inputs.
#[derive(Clone, Copy)]
pub(super) struct ResetTarget<'a> {
    pub(super) inputs_len: usize,
    pub(super) input: usize,
    pub(super) dataset: &'a Dataset,
}

/// Whether any input's change list carries a [`Change::Reset`].
pub(super) fn has_reset(inputs: &[Vec<Change>]) -> bool {
    inputs
        .iter()
        .flatten()
        .any(|change| matches!(change, Change::Reset(_)))
}

/// Encodes `changes` for one `input` of a series with `inputs_len` inputs, with empty lists for
/// the other inputs.
pub(super) fn encode_input_changes(
    inputs_len: usize,
    input: usize,
    changes: &[Change],
) -> Result<Vec<u8>, SeriesCallError> {
    let mut feed_inputs: Vec<&[Change]> = vec![&[]; inputs_len];
    if let Some(slot) = feed_inputs.get_mut(input) {
        *slot = changes;
    }
    encode_feed(&feed_inputs).map_err(|_too_large| SeriesCallError::TooLarge)
}

/// Encodes one chunk of `target` covering `rows`: a `Change::Reset` when starting at row 0, and
/// a `Change::Revise` of no rows at `rows.start` after that.
pub(super) fn encode_reset_chunk(
    target: ResetTarget<'_>,
    rows: Range<usize>,
) -> Result<Vec<u8>, SeriesCallError> {
    let start = rows.start;
    let slice = target
        .dataset
        .copy_rows(rows)
        .ok_or(SeriesCallError::TooLarge)?;
    let change = if start == 0 {
        Change::Reset(slice)
    } else {
        Change::Revise {
            rows: start..start,
            with: slice,
        }
    };
    encode_input_changes(target.inputs_len, target.input, &[change])
}

/// Packs the largest prefix of `target` starting at `start` whose encoded Feed fits in
/// `max_bytes`, returning `(end, encoded_bytes)` with `end > start`.
pub(super) fn next_reset_chunk(
    target: ResetTarget<'_>,
    start: usize,
    max_bytes: usize,
) -> Result<(usize, Vec<u8>), SeriesCallError> {
    let remaining = target.dataset.row_count() - start;
    // Double the row count until it passes `max_bytes` or `remaining`, so a multi-million-row
    // reset never copies or encodes more than about twice `max_bytes` at once.
    let mut fits = 0usize;
    let mut best: Option<Vec<u8>> = None;
    let mut overflow_bytes = 0usize;
    let mut probe = 1usize;
    for _ in 0..usize::BITS {
        if probe > remaining {
            break;
        }
        let bytes = encode_reset_chunk(target, start..start + probe)?;
        if bytes.len() <= max_bytes {
            fits = probe;
            best = Some(bytes);
            let Some(doubled) = probe.checked_mul(2) else {
                break;
            };
            probe = doubled;
        } else {
            overflow_bytes = bytes.len();
            break;
        }
    }
    let Some(mut best_bytes) = best else {
        return Err(SeriesCallError::ResetTooLarge(overflow_bytes));
    };
    // `fits` is a power of two, so testing each smaller bit below it finds the exact maximum
    // row count within `remaining` and `max_bytes` without re-checking `2 * fits`.
    for shift in (0..fits.trailing_zeros()).rev() {
        let try_count = fits + (1usize << shift);
        if try_count <= remaining {
            let bytes = encode_reset_chunk(target, start..start + try_count)?;
            if bytes.len() <= max_bytes {
                fits = try_count;
                best_bytes = bytes;
            }
        }
    }
    Ok((start + fits, best_bytes))
}

/// `change` with only the key and the columns `schema` names, as a Feed carries it.
pub(super) fn project(change: &Change, schema: &Schema) -> Change {
    let keep = |dataset: &Dataset| project_dataset(dataset, schema);
    match change {
        Change::Reset(dataset) => Change::Reset(keep(dataset)),
        Change::Append(rows) => Change::Append(keep(rows)),
        Change::UpdateLast(row) => Change::UpdateLast(keep(row)),
        Change::Revise { rows, with } => Change::Revise {
            rows: rows.clone(),
            with: keep(with),
        },
    }
}

fn project_dataset(dataset: &Dataset, schema: &Schema) -> Dataset {
    let key = dataset.key().map(|key| key.name.as_str());
    let columns = dataset
        .columns()
        .iter()
        .filter(|column| {
            Some(column.name.as_str()) == key
                || schema.columns.iter().any(|spec| spec.name == column.name)
        })
        .cloned()
        .collect();
    // Columns of a valid dataset, its key among them, make a valid dataset again, so the
    // fallback, which sends every column, never runs.
    Dataset::new(columns, key).unwrap_or_else(|_never| dataset.clone())
}

/// The rows of a dataset of `rows` once `changes` are applied, without applying them.
pub(super) fn rows_after(rows: usize, changes: &[Change]) -> usize {
    changes.iter().fold(rows, |rows, change| match change {
        Change::Reset(dataset) => dataset.row_count(),
        Change::Append(added) => rows.saturating_add(added.row_count()),
        Change::UpdateLast(_) => rows,
        Change::Revise {
            rows: replaced,
            with,
        } => rows
            .saturating_sub(replaced.len())
            .saturating_add(with.row_count()),
    })
}
