//! Helpers that `Align` and `BarReplay` share: reading a time key, and building the change that
//! resends the output from the first row that changed.

use achart_core::{Change, ColumnValues, Dataset, NodeError, Timestamp};
use alloc::format;

/// The time key of `input`, called `name` in the error.
///
/// # Errors
///
/// When `input` has no time key. It doesn't happen in practice, because the graph checks each
/// input against the node's schemas when it is connected.
pub(crate) fn time_key<'a>(input: &'a Dataset, name: &str) -> Result<&'a [Timestamp], NodeError> {
    match input.key().map(|key| &key.values) {
        Some(ColumnValues::Timestamp(times)) => Ok(times),
        Some(
            ColumnValues::F64(_)
            | ColumnValues::I64(_)
            | ColumnValues::Str(_)
            | ColumnValues::Bool(_),
        )
        | None => Err(NodeError {
            message: format!("{name} has no time key"),
        }),
    }
}

/// The change that replaces output rows `first..sent` with `rows`, leaving `len` rows. `None`
/// if nothing changed.
pub(crate) fn change_for(first: usize, sent: usize, len: usize, rows: Dataset) -> Option<Change> {
    if first == sent && len == sent {
        None
    } else if first == sent {
        Some(Change::Append(rows))
    } else if first + 1 == sent && len == sent {
        Some(Change::UpdateLast(rows))
    } else {
        Some(Change::Revise {
            rows: first..sent,
            with: rows,
        })
    }
}
