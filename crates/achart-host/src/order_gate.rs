//! The gate on a live broker's orders input, which passes orders only while the user has armed
//! the broker (ADR 0031).

use achart_core::{Change, ColumnValues, Dataset, NodeError, Timestamp};
use alloc::vec::Vec;

use crate::link::Arming;

/// Passes the orders that reach a live broker's input while it's armed.
///
/// Each order row passes once, when the gate first sees it, and only if the broker is armed
/// then. A row the gate has seen never passes later: arming doesn't send the orders that came
/// while it was disarmed, and a later version of a row, from an update or a revise, doesn't
/// reach the broker, since an order at a live exchange can't be taken back by editing the
/// dataset.
///
/// The orders are keyed by time, so the gate tells new rows by the last time it saw. An update
/// or a revise rewrites rows, so only its rows after that time are new. An append adds rows, so
/// a row it adds at that time is new too: a second order on the same bar. The time only moves
/// forward, even across a reset whose history ends earlier, so an order dated before the latest
/// one the gate saw never passes. In live trading every new decision comes after the last, and
/// dropping a backdated order is safer than sending one twice.
///
/// The broker's copy of the input holds the orders that passed since its last reset. A reset
/// reaches it as an empty reset with the new columns: its rows are the strategy's history, and
/// none of them pass. Every reset but the first disarms the broker, since it means the wire,
/// the strategy or its data changed. The first is the input's start, and the user may have
/// armed the new node just before it arrived.
#[derive(Debug, Default)]
pub(crate) struct OrderGate {
    /// The time of the last row the gate saw, passed or not.
    last_seen: Option<Timestamp>,
    /// Whether the input's first reset has come, so the next one disarms.
    seen_reset: bool,
}

/// Which rows of a change are new to the gate.
#[derive(Clone, Copy)]
enum NewRows {
    /// Those after the last time seen, for a change that rewrites rows.
    After,
    /// Those at the last time seen or after, for an append.
    AtOrAfter,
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
            let new_rows = match change {
                Change::Reset(rows) => {
                    if self.seen_reset {
                        arming.disarm();
                    }
                    self.seen_reset = true;
                    // The history is seen and never passed, even on an armed broker.
                    self.mark_seen(rows, NewRows::After)?;
                    passed.push(Change::Reset(rows_from(rows, rows.row_count())?));
                    continue;
                }
                Change::Append(rows) => self.mark_seen(rows, NewRows::AtOrAfter)?,
                Change::UpdateLast(rows) | Change::Revise { with: rows, .. } => {
                    self.mark_seen(rows, NewRows::After)?
                }
            };
            if arming.armed() && new_rows.row_count() > 0 {
                passed.push(Change::Append(new_rows));
            }
        }
        Ok(passed)
    }

    /// Marks `rows` as seen, and returns those that are new.
    fn mark_seen(&mut self, rows: &Dataset, new: NewRows) -> Result<Dataset, NodeError> {
        let Some(ColumnValues::Timestamp(times)) = rows.key().map(|key| &key.values) else {
            return Err(NodeError {
                message: "the orders have no time key".into(),
            });
        };
        // The key is sorted, so the new rows are the ones after a cut, which is at most the row
        // count.
        let first_new = self.last_seen.map_or(0, |seen| match new {
            NewRows::After => times.partition_point(|&time| time <= seen),
            NewRows::AtOrAfter => times.partition_point(|&time| time < seen),
        });
        if let Some(&last) = times.last() {
            self.last_seen = Some(self.last_seen.map_or(last, |seen| seen.max(last)));
        }
        rows_from(rows, first_new)
    }
}

/// The rows of `rows` from `first` on, or none if `first` is the row count.
///
/// # Errors
///
/// If `first` is past the row count, which the callers rule out.
fn rows_from(rows: &Dataset, first: usize) -> Result<Dataset, NodeError> {
    rows.copy_rows(first..rows.row_count())
        .ok_or_else(|| NodeError {
            message: "the order gate asked for rows past the end".into(),
        })
}

#[cfg(test)]
mod tests;
