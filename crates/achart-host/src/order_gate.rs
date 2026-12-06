//! The gate on a live broker's orders input, which passes orders only while the user has armed
//! the broker (ADR 0031).

use achart_core::{Change, ColumnValues, Dataset, NodeError, Timestamp};
use alloc::vec::Vec;

use crate::link::Arming;

/// Passes the orders that reach a live broker's input while it's armed.
///
/// Each order row passes once, when the gate first sees its time, and only if the broker is
/// armed then. A row the gate has seen never passes later: arming doesn't send the orders that
/// came while it was disarmed, and a later version of a row, from an update or a revise, doesn't
/// reach the broker, since an order at a live exchange can't be taken back by editing the
/// dataset. The orders are keyed by time, so the new rows of a change are those after the last
/// time the gate saw.
///
/// The broker's copy of the input holds the orders that passed since its last reset. A reset
/// reaches it as an empty reset with the new columns: its rows are the strategy's history, and
/// none of them pass. It also disarms the broker unless it's the first the gate sees, since a
/// later one means the wire, the strategy or its data changed. The first comes with the wire
/// the user may have armed the new node for.
#[derive(Debug, Default)]
pub(crate) struct OrderGate {
    /// The time of the last row the gate saw, passed or not.
    last_seen: Option<Timestamp>,
    /// Whether a reset has come through, so the next one disarms.
    reset_before: bool,
}

impl OrderGate {
    /// The changes to give the broker for `changes` on its orders input.
    ///
    /// # Errors
    ///
    /// If a change's dataset has no time key, which the input's schema rules out.
    pub(crate) fn pass(
        &mut self,
        changes: &[Change],
        arming: &Arming,
    ) -> Result<Vec<Change>, NodeError> {
        let mut passed = Vec::new();
        for change in changes {
            match change {
                Change::Reset(rows) => {
                    if self.reset_before {
                        arming.disarm();
                    }
                    self.reset_before = true;
                    // A reset carries the strategy's history, so its rows are seen and never
                    // passed, even on an armed broker.
                    self.see(rows)?;
                    passed.push(Change::Reset(rows_from(rows, rows.row_count())?));
                }
                Change::Append(rows)
                | Change::UpdateLast(rows)
                | Change::Revise { with: rows, .. } => {
                    let new_rows = self.see(rows)?;
                    if arming.armed() && new_rows.row_count() > 0 {
                        passed.push(Change::Append(new_rows));
                    }
                }
            }
        }
        Ok(passed)
    }

    /// The rows of `rows` after the last time the gate saw, which it now has seen.
    fn see(&mut self, rows: &Dataset) -> Result<Dataset, NodeError> {
        let Some(ColumnValues::Timestamp(times)) = rows.key().map(|key| &key.values) else {
            return Err(NodeError {
                message: "the orders have no time key".into(),
            });
        };
        let first_new = self
            .last_seen
            .map_or(0, |seen| times.partition_point(|&time| time <= seen));
        if let Some(&last) = times.last() {
            self.last_seen = Some(self.last_seen.map_or(last, |seen| seen.max(last)));
        }
        rows_from(rows, first_new)
    }
}

/// The rows of `rows` from `first` on.
///
/// # Errors
///
/// If `first` is past the last row, which the callers rule out.
fn rows_from(rows: &Dataset, first: usize) -> Result<Dataset, NodeError> {
    rows.copy_rows(first..rows.row_count())
        .ok_or_else(|| NodeError {
            message: "the order gate asked for rows past the end".into(),
        })
}

#[cfg(test)]
mod tests;
