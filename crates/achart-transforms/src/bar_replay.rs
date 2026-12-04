//! Bar replay: a dataset's rows passed on as the logical clock reaches their times.

use achart_core::{
    Change, ColumnSpec, ColumnType, Context, Dataset, Input, Node, NodeError, Schema,
    first_changed_row,
};
use alloc::format;
use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

use crate::rows::{change_for, time_key};

/// The rows of a dataset up to the step's time, so the nodes downstream see bars one at a time,
/// as they would arrive live (DESIGN §7, ADR 0028).
///
/// The input needs a time key and the columns passed to [`BarReplay::new`]. The output is the
/// input's rows whose time is at or before [`Context::now`], with all of the input's columns
/// and their metadata. Its schema lists only the columns passed to [`BarReplay::new`], so a
/// node downstream can be wired to read only those. A step to a bar's time shows that bar
/// whole, so the host steps from one bar's time to the next.
///
/// A step that only moves the clock doesn't change the input, so the node doesn't update by
/// itself. The host [wakes](achart_core::Graph::wake) it each time it moves the clock, and the
/// journal records the wakes, so a replay of the session wakes it in the same steps.
///
/// Moving the clock forward appends the rows it reaches. Moving it back revises away the rows
/// past the new time, so a seek to an earlier time gives the outputs that time had. A change to
/// a row the clock has reached is passed on from that row; rows past the clock wait for it.
///
/// Each update copies only the rows it sends.
#[derive(Clone, Debug)]
pub struct BarReplay {
    /// The columns the input needs, and the output promises.
    columns: Vec<ColumnSpec>,
    /// How many rows the input had after the last update.
    input_rows: usize,
    /// How many rows have been passed on, which is the output's length.
    shown: usize,
}

impl BarReplay {
    /// A replay of an input with `columns` besides its time key, such as the bars' `open`,
    /// `high`, `low`, `close` and `volume`.
    #[must_use]
    pub fn new(columns: Vec<ColumnSpec>) -> Self {
        Self {
            columns,
            input_rows: 0,
            shown: 0,
        }
    }

    fn schema(&self) -> Schema {
        Schema {
            columns: self.columns.clone(),
            key: Some(ColumnType::Timestamp),
        }
    }
}

impl Node for BarReplay {
    fn inputs(&self) -> Vec<Schema> {
        vec![self.schema()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![self.schema()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [input] = inputs else {
            return Err(NodeError {
                message: format!("a bar replay has one input, got {}", inputs.len()),
            });
        };
        let times = time_key(input.dataset, "the input")?;
        let now = context.now();
        let shown = times.partition_point(|&time| time <= now);
        let changed = if context.starting_over() {
            None
        } else {
            first_changed_row(self.input_rows, input.changes)
        };
        let change = match changed {
            None => Some(Change::Reset(copy_rows(input.dataset, 0..shown)?)),
            Some(changed) => {
                // Rows past what was sent or what is shown now don't count: nothing downstream
                // has them, or they are about to go.
                let first = changed.min(self.shown).min(shown);
                let rows = copy_rows(input.dataset, first..shown)?;
                change_for(first, self.shown, shown, rows)
            }
        };
        self.input_rows = times.len();
        self.shown = shown;
        Ok(vec![change.into_iter().collect()])
    }
}

/// The rows `rows` of `dataset`.
///
/// # Errors
///
/// When `rows` is out of range, which the callers' arithmetic rules out.
fn copy_rows(dataset: &Dataset, rows: Range<usize>) -> Result<Dataset, NodeError> {
    let row_count = dataset.row_count();
    dataset.copy_rows(rows.clone()).ok_or_else(|| NodeError {
        message: format!("rows {rows:?} are out of range of the input's {row_count}"),
    })
}

#[cfg(test)]
mod tests;
