//! What `Align` and `BarReplay` share: reading a time key.

use achart_core::{ColumnValues, Dataset, NodeError, Timestamp};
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
