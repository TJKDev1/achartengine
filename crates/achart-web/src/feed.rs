//! Feeds: the source nodes through which a page's rows reach the graph (ADR 0068).
//!
//! A page hands a feed rows with `setData`, `append`, `updateLast` and `prepend`. The session
//! turns them into a dataset, checks that they keep the feed's rows in time order, and queues
//! the change, which the feed's node sends on its next update. A refused call queues nothing.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, DatasetError,
    Input as NodeInput, Node, NodeError, Schema, Timestamp, Validity,
};

use crate::time::{from_millis, key_times};

/// The kind of a feed's node. Its settings name its [`FeedSchema`] under `schema`.
pub const FEED_KIND: &str = "achart.feed";

/// The settings version of a feed's node, which its description records (ADR 0062).
pub const FEED_SETTINGS_VERSION: u32 = 1;

/// The name of the key column of a feed's rows.
pub const TIME_COLUMN: &str = "time";

/// Which rows a feed takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedSchema {
    /// Bars: `open`, `high`, `low`, `close` and `volume`.
    Bars,
    /// Points: one `value`.
    Points,
}

impl FeedSchema {
    /// The schema's name in a feed's settings, `bars` or `points`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Bars => "bars",
            Self::Points => "points",
        }
    }

    /// The columns of the rows besides [`TIME_COLUMN`], in the order [`Rows::columns`] gives them.
    #[must_use]
    pub const fn columns(self) -> &'static [&'static str] {
        match self {
            Self::Bars => &["open", "high", "low", "close", "volume"],
            Self::Points => &["value"],
        }
    }

    /// The schema of a feed's output: [`TIME_COLUMN`] as the key, then each of the
    /// [`columns`](Self::columns) as `f64`.
    #[must_use]
    pub fn schema(self) -> Schema {
        let names = self.columns();
        let mut columns = Vec::with_capacity(names.len() + 1);
        columns.push(ColumnSpec::new(TIME_COLUMN, ColumnType::Timestamp));
        for &name in names {
            columns.push(ColumnSpec::new(name, ColumnType::F64));
        }
        Schema {
            columns,
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }
    }
}

/// Rows a page hands a feed, one slice per column, as the wrapper packs them (ADR 0068).
///
/// `time` is in milliseconds since the Unix epoch, which the feed rounds to nanoseconds.
/// `columns` holds the values of each of the schema's [`columns`](FeedSchema::columns), in that
/// order; NaN is a missing value (ADR 0015).
#[derive(Clone, Copy, Debug)]
pub struct Rows<'a> {
    /// Each row's time.
    pub time: &'a [f64],
    /// Each column's values, as many as there are times.
    pub columns: &'a [&'a [f64]],
}

/// Why a feed refused rows. The feed keeps the rows it had.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeedError {
    /// The rows don't have one slice for each of the schema's columns.
    Columns {
        /// How many the schema has.
        expected: usize,
        /// How many there were.
        found: usize,
    },
    /// A column has another number of values than there are times.
    Length {
        /// The column.
        column: &'static str,
        /// How many times there are.
        rows: usize,
        /// How many values it has.
        found: usize,
    },
    /// A row's time isn't a finite number of milliseconds in the years 1677 to 2262.
    BadTime {
        /// The row, counted from 0 in the rows given.
        row: usize,
    },
    /// A row is dated before the row before it.
    OutOfOrder {
        /// The row, counted from 0 in the rows given.
        row: usize,
    },
    /// A row is dated before the rows the feed has: its last row for an append, its
    /// second-to-last for an update of the last row.
    BeforeEnd {
        /// The row, counted from 0 in the rows given.
        row: usize,
    },
    /// Updating the last row takes one row.
    NotOneRow {
        /// How many there were.
        found: usize,
    },
    /// The feed has no last row to update.
    NoLastRow,
    /// The rows aren't a dataset for another reason, which the dataset gives.
    Dataset(DatasetError),
}

impl fmt::Display for FeedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Columns { expected, found } => {
                write!(f, "the rows have {found} columns of values, not {expected}")
            }
            Self::Length {
                column,
                rows,
                found,
            } => write!(f, "column `{column}` has {found} values for {rows} times"),
            Self::BadTime { row } => write!(
                f,
                "row {row} has no time in the years 1677 to 2262 that the chart can show"
            ),
            Self::OutOfOrder { row } => {
                write!(f, "row {row} is dated before the row before it")
            }
            Self::BeforeEnd { row } => {
                write!(f, "row {row} is dated before the rows the feed has")
            }
            Self::NotOneRow { found } => {
                write!(f, "updating the last row takes one row, not {found}")
            }
            Self::NoLastRow => f.write_str("the feed has no last row to update"),
            Self::Dataset(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for FeedError {}

/// How a page's call changes a feed's rows (ADR 0068).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edit {
    /// `setData`: the rows replace the feed's.
    SetData,
    /// `append`: the rows go after the feed's.
    Append,
    /// `updateLast`: the one row replaces the feed's last.
    UpdateLast,
    /// `prepend`: older rows go before the feed's, as a source sends rows it loads late
    /// (ADR 0036, ADR 0050).
    Prepend,
}

impl Edit {
    /// The change that makes the edit with `rows`.
    fn change(self, rows: Dataset) -> Change {
        match self {
            Self::SetData => Change::Reset(rows),
            Self::Append => Change::Append(rows),
            Self::UpdateLast => Change::UpdateLast(rows),
            Self::Prepend => Change::Revise {
                rows: 0..0,
                with: rows,
            },
        }
    }
}

/// The changes a session queued for a feed's node, which it sends on its next update. The
/// session and the node share it.
pub(crate) type Queue = Rc<RefCell<Vec<Change>>>;

/// A feed's node: a source with one output in its schema, which sends the changes queued for it.
///
/// Its rows come from the page, which knows which of them are live, so the node counts every row
/// as live ([`Node::live_window`]). Its answers come from outside the graph, so it is journaled,
/// though [`Session`](crate::Session) drops the journal after each step.
pub(crate) struct FeedNode {
    schema: FeedSchema,
    queue: Queue,
}

// `Node: Debug` keeps this method in the `dyn Node` vtable even when nothing formats it.
// Deriving `Debug` over `queue`'s `Dataset`s would pull `str`, `i128` and `f64` `Debug`
// formatting and Unicode tables into the lite `.wasm` (#527).
impl fmt::Debug for FeedNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FeedNode")
    }
}

impl FeedNode {
    /// A feed of `schema` that sends what is queued in `queue`.
    pub(crate) fn new(schema: FeedSchema, queue: Queue) -> Self {
        Self { schema, queue }
    }
}

impl Node for FeedNode {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![self.schema.schema()]
    }

    /// Sends the queued changes. When the graph starts the node over, its first change must be a
    /// reset. A new feed's queue already starts with the session's reset; otherwise the node sends
    /// an empty reset first.
    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[NodeInput<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let mut changes = std::mem::take(&mut *self.queue.borrow_mut());
        let starts_with_reset = matches!(changes.first(), Some(Change::Reset(_)));
        if context.starting_over() && !starts_with_reset {
            let empty = no_rows(self.schema).map_err(|error| NodeError {
                message: error.to_string(),
            })?;
            changes.insert(0, Change::Reset(empty));
        }
        Ok(vec![changes])
    }

    fn journaled(&self) -> bool {
        true
    }

    fn live_window(&self) -> u64 {
        u64::MAX
    }
}

/// No rows of `schema`.
fn no_rows(schema: FeedSchema) -> Result<Dataset, FeedError> {
    let columns: Vec<&[f64]> = schema.columns().iter().map(|_| &[][..]).collect();
    let given = Rows {
        time: &[],
        columns: &columns,
    };
    dataset_of(schema, &given)
}

/// `given` as a dataset of `schema`, keyed by [`TIME_COLUMN`].
///
/// # Errors
///
/// A [`FeedError`] if the rows don't have the schema's columns, a column's length differs from
/// the times', a time isn't one the chart can show, or the times aren't in order.
pub(crate) fn dataset_of(schema: FeedSchema, given: &Rows<'_>) -> Result<Dataset, FeedError> {
    let names = schema.columns();
    if given.columns.len() != names.len() {
        return Err(FeedError::Columns {
            expected: names.len(),
            found: given.columns.len(),
        });
    }
    let mut times = Vec::with_capacity(given.time.len());
    for (row, &millis) in given.time.iter().enumerate() {
        let Some(time) = from_millis(millis) else {
            return Err(FeedError::BadTime { row });
        };
        times.push(time);
    }
    let mut columns = vec![Column::new(TIME_COLUMN, ColumnValues::Timestamp(times))];
    for (&name, &values) in names.iter().zip(given.columns) {
        if values.len() != given.time.len() {
            return Err(FeedError::Length {
                column: name,
                rows: given.time.len(),
                found: values.len(),
            });
        }
        columns.push(column(name, values));
    }
    Dataset::new(columns, Some(TIME_COLUMN)).map_err(|error| {
        if let DatasetError::KeyNotSorted { row, .. } = error {
            FeedError::OutOfOrder { row }
        } else {
            FeedError::Dataset(error)
        }
    })
}

/// A column of `values`, missing where a value is NaN.
fn column(name: &str, values: &[f64]) -> Column {
    let f64s = ColumnValues::F64(values.to_vec());
    if values.iter().any(|value| value.is_nan()) {
        let validity = Validity::from_bools(values.iter().map(|value| !value.is_nan()));
        Column::with_validity(name, f64s, validity)
    } else {
        Column::new(name, f64s)
    }
}

/// Checks that `edit` with `given` keeps the rows of `current`, the feed's output, in time order,
/// and returns the change that makes it.
///
/// Older rows keep only those dated before the feed's first row, as a source that loads older
/// rows does with [`Dataset::rows_before`] (ADR 0036, ADR 0050): a fetch that overlaps the rows
/// the feed has adds none of them twice, and rows at the first row's time stay with the rows
/// the feed has.
///
/// # Errors
///
/// [`FeedError::BeforeEnd`] for an append dated before the feed's last row or an update dated
/// before its second-to-last, and [`FeedError::NotOneRow`] or [`FeedError::NoLastRow`] for an
/// update of the last row.
pub(crate) fn checked_change(
    edit: Edit,
    current: Option<&Dataset>,
    given: Dataset,
) -> Result<Change, FeedError> {
    let have = current.map(key_times).unwrap_or_default();
    let new = key_times(&given);
    match edit {
        Edit::SetData => Ok(edit.change(given)),
        Edit::Append => {
            check_after(have.last(), new)?;
            Ok(edit.change(given))
        }
        Edit::UpdateLast => {
            check_update_last(have, new)?;
            Ok(edit.change(given))
        }
        Edit::Prepend => {
            let older = match have.first() {
                Some(&first) => given.rows_before(first).unwrap_or(given),
                None => given,
            };
            Ok(edit.change(older))
        }
    }
}

/// Fails unless `new` is one row dated at or after `have`'s second-to-last row, which it goes
/// after once it replaces the last.
fn check_update_last(have: &[Timestamp], new: &[Timestamp]) -> Result<(), FeedError> {
    if new.len() != 1 {
        return Err(FeedError::NotOneRow { found: new.len() });
    }
    let Some(last) = have.len().checked_sub(1) else {
        return Err(FeedError::NoLastRow);
    };
    let second_to_last = last.checked_sub(1).and_then(|row| have.get(row));
    check_after(second_to_last, new)
}

/// Fails if the first of `new`, which are in order, is dated before `end`.
fn check_after(end: Option<&Timestamp>, new: &[Timestamp]) -> Result<(), FeedError> {
    match (end, new.first()) {
        (Some(end), Some(first)) if first < end => Err(FeedError::BeforeEnd { row: 0 }),
        (Some(_) | None, Some(_) | None) => Ok(()),
    }
}

#[cfg(test)]
mod tests;
