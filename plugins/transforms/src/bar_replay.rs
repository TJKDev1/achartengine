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

/// Passes on the input's rows whose time is at or before [`Context::now`], so the nodes
/// downstream see bars as they would arrive live (DESIGN §7, ADR 0028).
///
/// The input needs a time key and the columns given to [`BarReplay::new`]. The output carries
/// every input column with its metadata. Its output schema is its input's
/// ([`Node::outputs_for`]), so a node downstream can read a column the replay wasn't told
/// about, such as open interest. A bar shows whole once the clock reaches its time, so the host
/// steps the clock to each bar's time in turn.
///
/// A step that only moves the clock doesn't change the input, so the node doesn't update by
/// itself. The host [wakes](achart_core::Graph::wake) it each time it moves the clock, and the
/// journal records the wakes, so a replay of the session wakes it in the same steps.
///
/// Moving the clock forward adds the rows it reaches at the end, as a revise of no rows rather
/// than an append: they are history, so no alert fires for them and no live broker gets a
/// strategy's orders on them (ADR 0037). Moving it back revises away the rows
/// past the new time, so a seek to an earlier time gives the outputs that time had. A change to
/// a row the clock has reached is passed on from that row, as a revise too; rows past the clock
/// wait for it.
#[derive(Clone, Debug)]
pub struct BarReplay {
    /// The columns the input needs, and the output promises while the input is unconnected.
    columns: Vec<ColumnSpec>,
    /// How many rows the input had after the last update.
    input_rows: usize,
    /// How many rows the last update left in the output.
    sent: usize,
}

impl BarReplay {
    /// A replay of an input with `columns` besides its time key, such as the bars' `open`,
    /// `high`, `low`, `close` and `volume`.
    #[must_use]
    pub fn new(columns: Vec<ColumnSpec>) -> Self {
        Self {
            columns,
            input_rows: 0,
            sent: 0,
        }
    }

    fn schema(&self) -> Schema {
        Schema {
            columns: self.columns.clone(),
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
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

    fn outputs_for(&self, inputs: &[Schema]) -> Vec<Schema> {
        inputs.to_vec()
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
        let visible = times.partition_point(|&time| time <= now);
        let changed = if context.starting_over() {
            None
        } else {
            first_changed_row(self.input_rows, input.changes)
        };
        let change = match changed {
            // The node is starting over or the input was reset: send every visible row.
            None => Some(Change::Reset(rows_of(input.dataset, 0..visible)?)),
            Some(changed) => {
                // Downstream has the rows before `sent`. Those from `changed` on are out of date
                // and those from `visible` on must go, so resend from the first of the three.
                let first = changed.min(self.sent).min(visible);
                let rows = rows_of(input.dataset, first..visible)?;
                change_for(first, self.sent, visible, rows).map(|change| as_history(change, first))
            }
        };
        self.input_rows = times.len();
        self.sent = visible;
        Ok(vec![change.into_iter().collect()])
    }
}

/// `change` with an append or an update of the last row made a revise from `first`, the
/// first output row it changes, which applies the same. The rows the clock reaches are history,
/// so no alert fires for them and no live broker gets the orders a strategy makes on them
/// (ADR 0037). An update counts too: the output never gets an append, so it has no live rows,
/// and the graph treats every revise of it as history (ADR 0044).
fn as_history(change: Change, first: usize) -> Change {
    match change {
        Change::Append(rows) => Change::Revise {
            rows: first..first,
            with: rows,
        },
        Change::UpdateLast(row) => Change::Revise {
            rows: first..first + 1,
            with: row,
        },
        Change::Reset(_) | Change::Revise { .. } => change,
    }
}

/// The rows `range` of `dataset`, or an error if `range` is out of bounds, which the callers'
/// arithmetic rules out.
fn rows_of(dataset: &Dataset, range: Range<usize>) -> Result<Dataset, NodeError> {
    let row_count = dataset.row_count();
    dataset.copy_rows(range.clone()).ok_or_else(|| NodeError {
        message: format!("rows {range:?} are out of range of the input's {row_count}"),
    })
}

#[cfg(test)]
mod tests;
