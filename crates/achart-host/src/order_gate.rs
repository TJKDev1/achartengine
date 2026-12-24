//! The gate on a live broker's orders input, which passes orders only while the user has armed
//! the broker (ADR 0031), and the one on any broker's input for orders placed by hand (ADR 0105).

use achart_core::{Change, ColumnValues, Dataset, NodeError, Timestamp};
use alloc::vec::Vec;

use crate::link::Arming;

/// Passes each new order that reaches a broker's input once: on a live broker's input for a
/// strategy's orders while it's armed, and on an input for orders [by hand](Self::by_hand) always.
///
/// Only an append's rows can be new orders. An update or a revise passes nothing, because it
/// rewrites rows the gate has seen or carries history: the graph sends a node's appends on as a
/// revise after a change on an input that may carry history, and bar replay sends the bars it
/// reaches as one (ADR 0037, ADR 0044).
///
/// Each order row passes once, when the gate first sees it, and only if the broker is armed
/// then. A row the gate has seen never passes later: arming doesn't send the orders that came
/// while it was disarmed, and a later version of a row doesn't reach the broker, since an order
/// at a live exchange can't be taken back by editing the dataset.
///
/// The orders are keyed by time, so the gate also tells an append's new rows by the last time
/// it saw: a row at that time is new, a second order on the same bar, and one before it isn't.
/// The time only moves forward, even across a reset whose history ends earlier, so an order
/// dated before the latest one the gate saw never passes. In live trading every new decision
/// comes after the last, and dropping a backdated order is safer than sending one twice.
///
/// The broker's copy of the input holds the orders that passed since its last reset. A reset
/// reaches it as an empty reset with the new columns: its rows are the strategy's history, and
/// none of them pass. Every reset but the first disarms the broker, since it means the wire,
/// the strategy or its data changed. The first is the input's start, and the user may have
/// armed the new node just before it arrived.
///
/// An [optional](achart_core::Node::input_is_optional) orders input starts with the empty dataset
/// it reads while no strategy feeds it, so every reset after that one disarms the broker.
/// Anything that makes the broker start over disarms it, on any of its inputs. So does the first
/// dataset of a strategy that had none, even if the user armed the broker after connecting it. The
/// app has to show it, so the user can arm the broker again.
///
/// A gate for orders [by hand](Self::by_hand) passes rows by the same rules, but has nothing to do
/// with arming: it passes them while the broker is disarmed, and a reset of its input disarms
/// nothing. It has a time of its own, so an order by hand at 12:30 doesn't hold back the row an
/// hourly strategy dates 12:00.
#[derive(Debug, Default)]
pub(crate) struct OrderGate {
    /// Whether the input takes orders placed by hand, which need no arming.
    by_hand: bool,
    /// The time of the last row the gate saw, passed or not.
    last_seen: Option<Timestamp>,
    /// Whether the input's first reset has come, so the next one disarms.
    seen_reset: bool,
}

impl OrderGate {
    /// The gate of an input for orders placed by hand.
    pub(crate) fn by_hand() -> Self {
        Self {
            by_hand: true,
            ..Self::default()
        }
    }

    /// Whether the user has to arm the broker for the gate to pass orders.
    pub(crate) const fn needs_arming(&self) -> bool {
        !self.by_hand
    }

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
                    if self.seen_reset && self.needs_arming() {
                        arming.disarm();
                    }
                    self.seen_reset = true;
                    // The history is seen and never passed, even on an armed broker.
                    self.mark_seen(rows)?;
                    passed.push(Change::Reset(rows_from(rows, rows.row_count())?));
                }
                Change::Append(rows) => {
                    let first_new = self.mark_seen(rows)?;
                    let new_rows = rows_from(rows, first_new)?;
                    let may_pass = !self.needs_arming() || arming.armed();
                    if may_pass && new_rows.row_count() > 0 {
                        passed.push(Change::Append(new_rows));
                    }
                }
                Change::UpdateLast(rows) | Change::Revise { with: rows, .. } => {
                    self.mark_seen(rows)?;
                }
            }
        }
        Ok(passed)
    }

    /// Marks `rows` as seen, and returns the index of their first row at or after the last
    /// time seen before, or the row count if there's none.
    fn mark_seen(&mut self, rows: &Dataset) -> Result<usize, NodeError> {
        let Some(ColumnValues::Timestamp(times)) = rows.key().map(|key| &key.values) else {
            return Err(NodeError {
                message: "the orders have no time key".into(),
            });
        };
        // The key is sorted, so the rows from that time on are the ones after a cut.
        let first_new = self
            .last_seen
            .map_or(0, |seen| times.partition_point(|&time| time < seen));
        if let Some(&last) = times.last() {
            self.last_seen = Some(self.last_seen.map_or(last, |seen| seen.max(last)));
        }
        Ok(first_new)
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
