//! Aligning one dataset onto another's times (an as-of join), written as a [`Node`] that updates
//! incrementally.

use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, NodeError,
    Schema, StrValues, Timestamp, Validity, first_changed_row,
};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

/// Columns of one dataset placed on the times of another: for each row of input 0, the last row
/// of input 1 at or before its time.
///
/// Input 0 gives the times and needs only a time key. Input 1 gives the values: it needs a time
/// key and the columns passed to [`Align::new`]. The output has a row for each row of input 0,
/// with the key called `time` and those columns, which keep their metadata. Of several input-1
/// rows with the same time, the last one counts.
///
/// A row of input 0 earlier than every row of input 1 has nothing to take, so its columns are
/// missing (ADR 0015), with 0, `false` or `""` as the placeholder. A value that is missing in the
/// input-1 row a row takes is missing in the output too.
///
/// Resampled bars are keyed by the start of their bucket, so with [`Align::new`] the minutes of
/// an hour take that hour's bar, which holds the close at the end of the hour once the hour is
/// over. A backtest that must not see ahead uses [`Align::completed`] with the hourly period:
/// each minute then takes the last hour that had ended by its time.
///
/// Each update rebuilds the output from the first row the changes on either input could reach:
/// the first row of input 0 that changed, the first row that took an input-1 row that changed,
/// and the first row that could take the first input-1 row that changed. The output depends
/// only on the two inputs, whichever update their changes arrived in.
#[derive(Clone, Debug)]
pub struct Align {
    /// The columns taken from input 1, in output order. Their names are unique and none is
    /// `time`.
    columns: Vec<ColumnSpec>,
    /// How many nanoseconds before an output row's time an input-1 row must be for the row to
    /// take it: 0 for [`Align::new`], the period for [`Align::completed`]. Not negative.
    lag: i64,
    /// For each output row sent so far, the input-1 row it took its values from, or `None` if
    /// there was none. In ascending order, because both inputs' times are.
    matches: Vec<Option<usize>>,
    /// How many rows input 1 had after the last update.
    other_rows: usize,
}

impl Align {
    /// An alignment that takes `columns` from input 1.
    ///
    /// # Errors
    ///
    /// When two columns have the same name, or one is called `time`, the name of the output's
    /// key.
    pub fn new(columns: Vec<ColumnSpec>) -> Result<Self, AlignError> {
        Self::with_lag(columns, 0)
    }

    /// An alignment that takes `columns` from input 1 bars of `period` nanoseconds, keyed by
    /// when they start, as [`Resample`](crate::Resample) keys them. Each row takes the last
    /// bar complete by its time: the last row of input 1 at least `period` earlier.
    ///
    /// # Errors
    ///
    /// When `period` isn't positive, and in the cases of [`Align::new`].
    pub fn completed(columns: Vec<ColumnSpec>, period: i64) -> Result<Self, AlignError> {
        if period <= 0 {
            return Err(AlignError::Period { period });
        }
        Self::with_lag(columns, period)
    }

    /// An alignment whose rows take input-1 rows at least `lag` nanoseconds earlier.
    fn with_lag(columns: Vec<ColumnSpec>, lag: i64) -> Result<Self, AlignError> {
        for (index, column) in columns.iter().enumerate() {
            if column.name == KEY {
                return Err(AlignError::KeyName);
            }
            if columns
                .iter()
                .take(index)
                .any(|earlier| earlier.name == column.name)
            {
                return Err(AlignError::DuplicateColumn {
                    column: column.name.clone(),
                });
            }
        }
        Ok(Self {
            columns,
            lag,
            matches: Vec::new(),
            other_rows: 0,
        })
    }

    /// The first output row the changes on the inputs could have changed, or `None` after a
    /// reset of either input.
    ///
    /// Every output row before it took an input-1 row that didn't change, and no changed input-1
    /// row is at or before its time less the lag.
    fn first_row_to_resend(
        &self,
        primary: &Input<'_>,
        other: &Input<'_>,
        times: &Times<'_>,
    ) -> Option<usize> {
        let first_primary = first_changed_row(self.matches.len(), primary.changes)?;
        let first_other = first_changed_row(self.other_rows, other.changes)?;
        let took_changed_row = self
            .matches
            .partition_point(|&matched| matched < Some(first_other));
        let at_or_after_new_row =
            times
                .other
                .get(first_other)
                .map_or(times.primary.len(), |&time| {
                    times
                        .primary
                        .partition_point(|&primary| as_of(primary, self.lag) < Some(time))
                });
        Some(first_primary.min(took_changed_row).min(at_or_after_new_row))
    }

    /// Works out the output rows from `first` on, keeping the rows before it.
    fn rebuild_from(
        &mut self,
        first: usize,
        times: &Times<'_>,
        other: &Dataset,
    ) -> Result<Dataset, NodeError> {
        self.matches.truncate(first);
        let lag = self.lag;
        let new_matches =
            times.primary.iter().skip(first).map(|&time| {
                as_of(time, lag).and_then(|as_of| last_at_or_before(times.other, as_of))
            });
        self.matches.extend(new_matches);
        let new_rows = self.matches.get(first..).unwrap_or_default();
        let mut columns = vec![Column::new(
            KEY,
            ColumnValues::Timestamp(times.primary.iter().skip(first).copied().collect()),
        )];
        for spec in &self.columns {
            columns.push(take_rows(other, spec, new_rows)?);
        }
        Dataset::new(columns, Some(KEY)).map_err(|error| NodeError {
            message: format!("couldn't build the aligned rows: {error}"),
        })
    }
}

impl Node for Align {
    fn inputs(&self) -> Vec<Schema> {
        vec![
            Schema {
                columns: Vec::new(),
                key: Some(ColumnType::Timestamp),
            },
            Schema {
                columns: self.columns.clone(),
                key: Some(ColumnType::Timestamp),
            },
        ]
    }

    fn outputs(&self) -> Vec<Schema> {
        let mut columns = vec![ColumnSpec::new(KEY, ColumnType::Timestamp)];
        columns.extend(self.columns.iter().cloned());
        vec![Schema {
            columns,
            key: Some(ColumnType::Timestamp),
        }]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [primary, other] = inputs else {
            return Err(NodeError {
                message: format!("an alignment has two inputs, got {}", inputs.len()),
            });
        };
        let times = Times {
            primary: time_key(primary.dataset, "input 0")?,
            other: time_key(other.dataset, "input 1")?,
        };
        let changed = if context.starting_over() {
            None
        } else {
            self.first_row_to_resend(primary, other, &times)
        };
        let sent = self.matches.len();
        self.other_rows = times.other.len();
        let rows = self.rebuild_from(changed.unwrap_or(0), &times, other.dataset)?;
        let change = match changed {
            None => Some(Change::Reset(rows)),
            Some(first) => change_for(first, sent, self.matches.len(), rows),
        };
        Ok(vec![change.into_iter().collect()])
    }
}

/// Why [`Align::new`] refused its columns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AlignError {
    /// Two columns have the same name.
    DuplicateColumn {
        /// The name they share.
        column: String,
    },
    /// A column is called `time`, which is the name of the output's key.
    KeyName,
    /// The period given to [`Align::completed`] isn't positive.
    Period {
        /// The period, in nanoseconds.
        period: i64,
    },
}

impl fmt::Display for AlignError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateColumn { column } => {
                write!(f, "two columns to align are named `{column}`")
            }
            Self::KeyName => write!(
                f,
                "a column to align is named `{KEY}`, like the output's key"
            ),
            Self::Period { period } => {
                write!(
                    f,
                    "the period of completed bars must be positive, got {period}"
                )
            }
        }
    }
}

impl core::error::Error for AlignError {}

/// The name of the output's key.
const KEY: &str = "time";

/// The time keys of both inputs.
struct Times<'a> {
    primary: &'a [Timestamp],
    other: &'a [Timestamp],
}

/// The time key of `input`, called `name` in the error.
///
/// # Errors
///
/// When `input` has no time key. It doesn't happen in practice, because the graph checks the
/// inputs against [`Align::inputs`] when they are connected.
fn time_key<'a>(input: &'a Dataset, name: &str) -> Result<&'a [Timestamp], NodeError> {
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

/// The latest input-1 time an output row at `time` can take, `lag` nanoseconds before it,
/// or `None` if that is before every timestamp.
fn as_of(time: Timestamp, lag: i64) -> Option<Timestamp> {
    time.0.checked_sub(lag).map(Timestamp)
}

/// The last row of `times` at or before `time`, or `None` if every row is later.
fn last_at_or_before(times: &[Timestamp], time: Timestamp) -> Option<usize> {
    times.partition_point(|&other| other <= time).checked_sub(1)
}

/// The column `spec` of `other`, with row `n` taken from row `matches[n]` of `other`. It is
/// missing where that is `None` or that row of `other` is missing, and keeps the column's
/// metadata.
///
/// # Errors
///
/// When `other` lacks the column, which the graph's checks rule out in practice.
fn take_rows(
    other: &Dataset,
    spec: &ColumnSpec,
    matches: &[Option<usize>],
) -> Result<Column, NodeError> {
    let no_column = || NodeError {
        message: format!(
            "input 1 has no {:?} column `{}`",
            spec.column_type, spec.name
        ),
    };
    let column = other
        .column(&spec.name)
        .filter(|column| column.values.column_type() == spec.column_type)
        .ok_or_else(no_column)?;
    let matches: Vec<Option<usize>> = matches
        .iter()
        .map(|matched| matched.filter(|&row| column.is_valid(row)))
        .collect();
    let matches = matches.as_slice();
    let values = match &column.values {
        ColumnValues::F64(values) => ColumnValues::F64(pick(values, matches, 0.0)),
        ColumnValues::I64(values) => ColumnValues::I64(pick(values, matches, 0)),
        ColumnValues::Timestamp(values) => {
            ColumnValues::Timestamp(pick(values, matches, Timestamp(0)))
        }
        ColumnValues::Bool(values) => ColumnValues::Bool(pick(values, matches, false)),
        ColumnValues::Str(values) => {
            let strs = matches
                .iter()
                .map(|matched| matched.and_then(|row| values.get(row)).unwrap_or(""));
            let too_many = || NodeError {
                message: format!("column `{}` has too many distinct strings", spec.name),
            };
            ColumnValues::Str(StrValues::from_strs(strs).ok_or_else(too_many)?)
        }
    };
    let validity = matches.iter().map(Option::is_some);
    Ok(
        Column::with_validity(spec.name.clone(), values, Validity::from_bools(validity))
            .with_meta(column.meta.clone()),
    )
}

/// Row `n` of the result is `values[matches[n]]`, or `placeholder` where that is `None`.
fn pick<T: Copy>(values: &[T], matches: &[Option<usize>], placeholder: T) -> Vec<T> {
    matches
        .iter()
        .map(|matched| {
            matched
                .and_then(|row| values.get(row))
                .copied()
                .unwrap_or(placeholder)
        })
        .collect()
}

/// The change that replaces the output rows from `first` on with `rows`, when `sent` rows were
/// sent before and there are `now` rows after. `None` if nothing changed.
fn change_for(first: usize, sent: usize, now: usize, rows: Dataset) -> Option<Change> {
    if first == sent && now == sent {
        None
    } else if first == sent {
        Some(Change::Append(rows))
    } else if first + 1 == sent && now == sent {
        Some(Change::UpdateLast(rows))
    } else {
        Some(Change::Revise {
            rows: first..sent,
            with: rows,
        })
    }
}

#[cfg(test)]
mod tests;
