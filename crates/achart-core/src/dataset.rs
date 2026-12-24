//! Datasets: named columns of equal length, optionally ordered by a key column (DESIGN §5).

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use core::ops::Range;

use crate::blocks::{BlockTable, F64Blocks};
use crate::column::{Column, ColumnType, ColumnValues, StrEdit, Timestamp};
use crate::meta::{Licence, Precision};
use crate::schema::{ColumnSpec, Schema};
use crate::validity::Validity;

/// A set of named columns of equal length, optionally ordered by a key column.
///
/// Bars are a dataset with `t, open, high, low, close, volume` columns keyed by `t`. Nothing here
/// assumes time, though: a volume profile is keyed by price.
///
/// The checks in [`new`](Self::new) hold for the dataset's whole life, so code that reads a
/// dataset can rely on them without checking again.
#[derive(Clone)]
pub struct Dataset {
    columns: Vec<Column>,
    /// Precomputed block summaries for `f64` columns, empty when `row_count < BLOCK_SIZE`.
    blocks: BlockTable,
    key: Option<usize>,
    row_count: usize,
}

impl PartialEq for Dataset {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key && self.columns == other.columns
    }
}

impl fmt::Debug for Dataset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Dataset")
            .field("columns", &self.columns)
            .field("key", &self.key)
            .field("row_count", &self.row_count)
            .finish_non_exhaustive()
    }
}

impl Dataset {
    /// Creates a dataset from `columns`, ordered by the column named `key` if there is one.
    ///
    /// A key must be an `f64`, `i64` or timestamp column, sorted ascending, with a value in
    /// every row. Equal neighbours are allowed, because ticks can share a timestamp. An `f64`
    /// key must not contain NaN.
    ///
    /// A column whose [`validity`](Column::validity) has no missing row gets `None` instead.
    ///
    /// # Errors
    ///
    /// The checks run in this order, and the first failure is returned:
    ///
    /// 1. two columns share a name,
    /// 2. the columns differ in length,
    /// 3. a column's validity bitmap has a different number of rows from its values,
    /// 4. a column's precision doesn't fit its type: a timestamp, string or bool column has a
    ///    precision other than [`Precision::Auto`], a [`Precision::Step`] isn't finite and
    ///    above 0, or an `i64` column's step isn't a whole number,
    /// 5. `key` names no column,
    /// 6. the key is a string or bool column,
    /// 7. the key has a missing value,
    /// 8. an `f64` key contains NaN,
    /// 9. the key is out of order.
    pub fn new(mut columns: Vec<Column>, key: Option<&str>) -> Result<Self, DatasetError> {
        check_unique_names(&columns)?;
        let row_count = check_equal_lengths(&columns)?;
        check_validity_lengths(&columns)?;
        check_precisions(&columns)?;
        for column in &mut columns {
            drop_full_validity(column);
        }
        let key = match key {
            Some(name) => Some(find_sorted_key(&columns, name)?),
            None => None,
        };
        let mut blocks = BlockTable::default();
        blocks.sync(&columns, 0..0, row_count, row_count);
        Ok(Self {
            columns,
            blocks,
            key,
            row_count,
        })
    }

    /// A dataset with `schema`'s columns and no rows, keyed by its first column of the key's
    /// type. A feedback edge's input reads it until its source's first reset (ADR 0042), and an
    /// [optional input](crate::Node::input_is_optional) while nothing is connected to it.
    ///
    /// `None` if the schema can't describe a dataset: two columns share a name, or the key's
    /// type has no column or can't be a key.
    #[must_use]
    pub fn empty(schema: &Schema) -> Option<Self> {
        let mut columns = Vec::with_capacity(schema.columns.len());
        for spec in &schema.columns {
            columns.push(Column::new(
                spec.name.clone(),
                ColumnValues::empty(spec.column_type),
            ));
        }
        let key = match schema.key {
            Some(key_type) => {
                let column = schema
                    .columns
                    .iter()
                    .find(|spec| spec.column_type == key_type)?;
                Some(column.name.as_str())
            }
            None => None,
        };
        Self::new(columns, key).ok()
    }

    /// Number of rows, which every column shares.
    #[must_use]
    pub fn row_count(&self) -> usize {
        self.row_count
    }

    /// All columns, in the order they were given.
    #[must_use]
    pub fn columns(&self) -> &[Column] {
        &self.columns
    }

    /// The column called `name`, if there is one.
    #[must_use]
    pub fn column(&self, name: &str) -> Option<&Column> {
        self.columns.iter().find(|column| column.name == name)
    }

    /// Precomputed summaries of consecutive [`BLOCK_SIZE`](crate::BLOCK_SIZE)-row blocks of the
    /// `f64` column called `name`, or `None` if there is no `f64` column with that name.
    ///
    /// Block `i` covers rows `i * BLOCK_SIZE..(i + 1) * BLOCK_SIZE`. Trailing rows past the last
    /// full block aren't included, so a column with fewer than `BLOCK_SIZE` rows returns an empty
    /// view.
    #[must_use]
    pub fn f64_blocks(&self, name: &str) -> Option<F64Blocks<'_>> {
        BlockTable::find(self, name)
    }

    pub(crate) const fn blocks(&self) -> &BlockTable {
        &self.blocks
    }

    /// The key column, if the dataset has one.
    #[must_use]
    pub fn key(&self) -> Option<&Column> {
        self.columns.get(self.key?)
    }

    /// What the licences of the dataset's columns allow: each use is forbidden if any column
    /// forbids it.
    ///
    /// For a graph's output, ask [`Graph::licence`](crate::Graph::licence), which also counts
    /// the datasets that fed it.
    #[must_use]
    pub fn licence(&self) -> Licence {
        self.columns
            .iter()
            .fold(Licence::default(), |licence, column| {
                licence.and(column.meta.licence)
            })
    }

    /// The names and types of the columns, and the type of the key.
    #[must_use]
    pub fn schema(&self) -> Schema {
        let mut columns = Vec::with_capacity(self.columns.len());
        for column in &self.columns {
            columns.push(ColumnSpec::new(
                column.name.clone(),
                column.values.column_type(),
            ));
        }
        Schema {
            columns,
            key: self.key().map(|column| column.values.column_type()),
            tags: Vec::new(),
        }
    }

    /// Adds the rows of `rows` at the end.
    ///
    /// # Errors
    ///
    /// The same as [`replace`](Self::replace).
    pub fn append(&mut self, rows: &Self) -> Result<(), EditError> {
        self.replace(self.row_count..self.row_count, rows)
    }

    /// Replaces the last row with `row`, such as a bar that is still forming.
    ///
    /// # Errors
    ///
    /// [`EditError::NotOneRow`] if `row` doesn't have exactly one row, [`EditError::NoLastRow`] if
    /// there is no last row, and otherwise the same as [`replace`](Self::replace).
    pub fn update_last(&mut self, row: &Self) -> Result<(), EditError> {
        if row.row_count != 1 {
            return Err(EditError::NotOneRow {
                found: row.row_count,
            });
        }
        let Some(last) = self.row_count.checked_sub(1) else {
            return Err(EditError::NoLastRow);
        };
        self.replace(last..self.row_count, row)
    }

    /// Replaces `rows` with the rows of `with`, which may have a different number of rows.
    ///
    /// `with` must have the same columns in the same order, with the same metadata (only a reset
    /// changes it, DESIGN §5), and the same key. The key has to stay in order, so the new rows
    /// must fit between the rows on either side of `rows`. An empty range inserts, and an empty
    /// `with` deletes.
    ///
    /// # Errors
    ///
    /// The checks run in this order, and the first failure is returned:
    ///
    /// 1. `rows` ends before it starts or reaches past the last row,
    /// 2. `with` has different columns, column metadata or a different key,
    /// 3. the key would be out of order,
    /// 4. a string column would pass `u32::MAX` distinct strings.
    ///
    /// On an error the dataset is unchanged.
    pub fn replace(&mut self, rows: Range<usize>, with: &Self) -> Result<(), EditError> {
        if rows.start > rows.end || rows.end > self.row_count {
            return Err(EditError::RowsOutOfRange {
                rows,
                row_count: self.row_count,
            });
        }
        if !self.has_same_columns(with) {
            return Err(EditError::ColumnsDiffer);
        }
        self.check_key_fits(&rows, with)?;
        // Encoding strings is the one step that can fail, so it runs before any column changes.
        // Otherwise a failure could leave the columns at different lengths.
        let mut edits = Vec::with_capacity(self.columns.len());
        for (column, new) in self.columns.iter().zip(&with.columns) {
            edits.push(encode_strings(column, &new.values)?);
        }
        for ((column, new), edit) in self.columns.iter_mut().zip(&with.columns).zip(edits) {
            splice_validity(column, rows.clone(), new);
            splice(&mut column.values, rows.clone(), &new.values, edit);
        }
        self.row_count = self.row_count - rows.len() + with.row_count;
        self.blocks
            .sync(&self.columns, rows, with.row_count, self.row_count);
        Ok(())
    }

    /// The rows in `rows` as a dataset of their own, with the same columns, metadata and key, or
    /// `None` if `rows` is out of range. An empty range gives the columns with no rows.
    #[must_use]
    pub fn copy_rows(&self, rows: Range<usize>) -> Option<Self> {
        if rows.start > rows.end || rows.end > self.row_count {
            return None;
        }
        let mut columns = Vec::with_capacity(self.columns.len());
        for column in &self.columns {
            let mut copy = Column::new(column.name.clone(), column.values.copy_rows(rows.clone())?);
            copy.meta = column.meta.clone();
            if let Some(validity) = &column.validity {
                copy.validity = Some(validity.copy_rows(rows.clone())?);
                drop_full_validity(&mut copy);
            }
            columns.push(copy);
        }
        // A run of rows from a sorted key is still sorted and has no missing value, so the
        // checks of `new` still hold.
        let row_count = rows.len();
        let mut blocks = BlockTable::default();
        blocks.sync(&columns, 0..0, row_count, row_count);
        Some(Self {
            columns,
            blocks,
            key: self.key,
            row_count,
        })
    }

    /// The rows keyed before `first`, as a dataset of their own, or `None` if the dataset isn't
    /// keyed by time.
    ///
    /// A source that loaded older rows ([`Context::load_older`](crate::Context::load_older))
    /// passes them through this with the key of the first row it sent, and sends the result as a
    /// revise of rows `0..0`. A fetch that overlaps the rows already sent then adds none of them
    /// twice, and rows that share `first`'s key, such as ticks of the same nanosecond, stay with
    /// the rows already sent.
    ///
    /// ```
    /// # use achart_core::{Change, Column, ColumnValues, Dataset, Timestamp};
    /// let bars = |times: &[i64]| {
    ///     let times = times.iter().copied().map(Timestamp).collect();
    ///     Dataset::new(vec![Column::new("t", ColumnValues::Timestamp(times))], Some("t"))
    /// };
    /// let mut sent = bars(&[30, 40])?;
    /// let fetched = bars(&[10, 20, 30, 40])?;
    /// let first = Timestamp(30);
    /// let older = fetched.rows_before(first).ok_or("the fetch is keyed by time")?;
    /// Change::Revise { rows: 0..0, with: older }.apply(&mut sent)?;
    /// assert_eq!(sent, bars(&[10, 20, 30, 40])?);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn rows_before(&self, first: Timestamp) -> Option<Self> {
        let ColumnValues::Timestamp(times) = &self.key()?.values else {
            return None;
        };
        let end = times.partition_point(|time| *time < first);
        self.copy_rows(0..end)
    }

    /// How many rows at the start `self` and `other` share, or 0 if their columns or key
    /// differ. Floats match when their bits do, and a missing value only matches a missing
    /// value.
    pub(crate) fn common_prefix(&self, other: &Self) -> usize {
        if !self.has_same_columns(other) {
            return 0;
        }
        self.columns
            .iter()
            .zip(&other.columns)
            .map(|(mine, theirs)| mine.common_prefix(theirs))
            .min()
            .unwrap_or(0)
    }

    /// Whether both have the same column names, types and metadata, in the same order, and the
    /// same key.
    pub(crate) fn has_same_columns(&self, other: &Self) -> bool {
        self.key == other.key
            && self.columns.len() == other.columns.len()
            && self
                .columns
                .iter()
                .zip(&other.columns)
                .all(|(mine, theirs)| {
                    mine.name == theirs.name
                        && mine.values.column_type() == theirs.values.column_type()
                        && mine.meta == theirs.meta
                })
    }

    /// Checks that the key stays in order when `rows` is replaced by `with`, which has the same
    /// columns.
    ///
    /// `with` is a dataset, so its own key is already in order and free of NaN. Only the two
    /// seams, where the new rows meet the old ones, need checking.
    fn check_key_fits(&self, rows: &Range<usize>, with: &Self) -> Result<(), EditError> {
        let (Some(old), Some(new)) = (self.key(), with.key()) else {
            return Ok(());
        };
        let seam = match (&old.values, &new.values) {
            (ColumnValues::F64(old), ColumnValues::F64(new)) => unsorted_seam(old, rows, new),
            (ColumnValues::I64(old), ColumnValues::I64(new)) => unsorted_seam(old, rows, new),
            (ColumnValues::Timestamp(old), ColumnValues::Timestamp(new)) => {
                unsorted_seam(old, rows, new)
            }
            // `new` checked the key's type, and `has_same_columns` that both types match.
            (
                ColumnValues::F64(_)
                | ColumnValues::I64(_)
                | ColumnValues::Timestamp(_)
                | ColumnValues::Str(_)
                | ColumnValues::Bool(_),
                _,
            ) => None,
        };
        match seam {
            Some(row) => Err(EditError::KeyNotSorted { row }),
            None => Ok(()),
        }
    }
}

/// Why [`Dataset::new`] rejected its columns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DatasetError {
    /// Two columns have the same name.
    DuplicateName {
        /// The repeated name.
        column: String,
    },
    /// A column's length differs from the first column's.
    LengthMismatch {
        /// The column with the different length.
        column: String,
        /// Length of the first column.
        expected: usize,
        /// Length of this column.
        found: usize,
    },
    /// No column has the name given as the key.
    KeyNotFound {
        /// The name given as the key.
        column: String,
    },
    /// The key column's type has no order to sort by.
    KeyTypeNotSortable {
        /// The key column.
        column: String,
        /// Its type.
        column_type: ColumnType,
    },
    /// A column's validity bitmap has a different number of rows from its values.
    ValidityLengthMismatch {
        /// The column.
        column: String,
        /// Number of values.
        expected: usize,
        /// Number of rows in the bitmap.
        found: usize,
    },
    /// The key column has a row without a value, which has no place in an order.
    KeyHasMissing {
        /// The key column.
        column: String,
        /// The first row without a value.
        row: usize,
    },
    /// The key column is not sorted ascending.
    KeyNotSorted {
        /// The key column.
        column: String,
        /// The first row that is smaller than the row before it.
        row: usize,
    },
    /// A column's [`Precision::Step`] is 0, negative, infinite or NaN.
    InvalidStep {
        /// The column.
        column: String,
    },
    /// An `i64` column's [`Precision::Step`] isn't a whole number.
    FractionalStep {
        /// The column.
        column: String,
    },
    /// A timestamp, string or bool column has a precision other than [`Precision::Auto`].
    PrecisionOnNonNumber {
        /// The column.
        column: String,
        /// Its type.
        column_type: ColumnType,
    },
    /// The `f64` key column contains NaN, which has no place in an order.
    KeyContainsNan {
        /// The key column.
        column: String,
        /// The first row that is NaN.
        row: usize,
    },
}

impl fmt::Display for DatasetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateName { column } => write!(f, "two columns are named `{column}`"),
            Self::LengthMismatch {
                column,
                expected,
                found,
            } => write!(
                f,
                "column `{column}` has {found} rows, but the first column has {expected}"
            ),
            Self::ValidityLengthMismatch {
                column,
                expected,
                found,
            } => write!(
                f,
                "column `{column}` has {expected} values, but its validity bitmap has {found} rows"
            ),
            Self::InvalidStep { column } => {
                write!(
                    f,
                    "column `{column}` has a step that isn't finite and above 0"
                )
            }
            Self::FractionalStep { column } => {
                write!(
                    f,
                    "i64 column `{column}` has a step that isn't a whole number"
                )
            }
            Self::PrecisionOnNonNumber {
                column,
                column_type,
            } => write!(
                f,
                "column `{column}` has type {column_type:?}, which takes no precision"
            ),
            Self::KeyNotFound { column } => write!(f, "no column named `{column}` for the key"),
            Self::KeyTypeNotSortable {
                column,
                column_type,
            } => write!(
                f,
                "key column `{column}` has type {column_type:?}, which can't be sorted"
            ),
            Self::KeyNotSorted { column, row } => {
                write!(f, "key column `{column}` is out of order at row {row}")
            }
            Self::KeyContainsNan { column, row } => {
                write!(f, "key column `{column}` is NaN at row {row}")
            }
            Self::KeyHasMissing { column, row } => {
                write!(f, "key column `{column}` has no value at row {row}")
            }
        }
    }
}

impl core::error::Error for DatasetError {}

/// Why an edit such as [`Dataset::replace`] was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditError {
    /// The rows to replace end before they start, or reach past the last row.
    RowsOutOfRange {
        /// The rows asked for.
        rows: Range<usize>,
        /// Number of rows in the dataset.
        row_count: usize,
    },
    /// The new rows have different columns, column types, column metadata or key from the
    /// dataset.
    ColumnsDiffer,
    /// The new rows don't fit between their neighbours, so the key would be out of order.
    KeyNotSorted {
        /// The first row of the edited dataset that would be smaller than the row before it.
        row: usize,
    },
    /// A string column would pass `u32::MAX` distinct strings.
    TooManyStrings {
        /// The string column.
        column: String,
    },
    /// [`Dataset::update_last`] needs exactly one row.
    NotOneRow {
        /// Number of rows given.
        found: usize,
    },
    /// [`Dataset::update_last`] needs a last row to update.
    NoLastRow,
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RowsOutOfRange { rows, row_count } => write!(
                f,
                "rows {}..{} are out of range for a dataset of {row_count} rows",
                rows.start, rows.end
            ),
            Self::ColumnsDiffer => f.write_str("the new rows have different columns"),
            Self::KeyNotSorted { row } => {
                write!(f, "the key would be out of order at row {row}")
            }
            Self::TooManyStrings { column } => {
                write!(f, "column `{column}` would have too many distinct strings")
            }
            Self::NotOneRow { found } => {
                write!(f, "updating the last row needs one row, but got {found}")
            }
            Self::NoLastRow => f.write_str("the dataset has no last row to update"),
        }
    }
}

impl core::error::Error for EditError {}

/// Where the key would break if `rows` of `old` were replaced by `new`: the first row of the
/// edited key that is smaller than the row before it.
///
/// Only the two seams need checking, because `old` and `new` are each sorted already.
fn unsorted_seam<T: PartialOrd>(old: &[T], rows: &Range<usize>, new: &[T]) -> Option<usize> {
    let before = rows.start.checked_sub(1).and_then(|row| old.get(row));
    let after = old.get(rows.end);
    // The rows that end up next to `before` and next to `after`. With no new rows, `before` and
    // `after` become neighbours.
    let after_before = new.first().or(after);
    let before_after = new.last().or(before);
    let start_breaks = before.zip(after_before).is_some_and(|(b, next)| b > next);
    if start_breaks {
        return Some(rows.start);
    }
    let end_breaks = before_after.zip(after).is_some_and(|(prev, a)| prev > a);
    if end_breaks {
        return Some(rows.start + new.len());
    }
    None
}

/// For a string column, `new`'s rows coded for `column`. `None` for other columns.
fn encode_strings(column: &Column, new: &ColumnValues) -> Result<Option<StrEdit>, EditError> {
    if let (ColumnValues::Str(old), ColumnValues::Str(new_strs)) = (&column.values, new) {
        let edit = old
            .encode(new_strs)
            .ok_or_else(|| EditError::TooManyStrings {
                column: column.name.clone(),
            })?;
        Ok(Some(edit))
    } else {
        Ok(None)
    }
}

/// Replaces `rows` of `values` with `new`. A string column takes its rows from `str_edit`,
/// which [`encode_strings`] made, instead of from `new`.
///
/// Does nothing if the types differ or `rows` is out of range; `Dataset::replace` checks both.
fn splice(
    values: &mut ColumnValues,
    rows: Range<usize>,
    new: &ColumnValues,
    str_edit: Option<StrEdit>,
) {
    match (values, new) {
        (ColumnValues::F64(old), ColumnValues::F64(new)) => splice_vec(old, rows, new),
        (ColumnValues::I64(old), ColumnValues::I64(new)) => splice_vec(old, rows, new),
        (ColumnValues::Timestamp(old), ColumnValues::Timestamp(new)) => splice_vec(old, rows, new),
        (ColumnValues::Bool(old), ColumnValues::Bool(new)) => splice_vec(old, rows, new),
        (ColumnValues::Str(old), ColumnValues::Str(_)) => {
            // `encode_strings` makes an edit for every string column, so the default, which
            // would delete the rows, is never used.
            old.splice(rows, str_edit.unwrap_or_default());
        }
        (
            ColumnValues::F64(_)
            | ColumnValues::I64(_)
            | ColumnValues::Timestamp(_)
            | ColumnValues::Str(_)
            | ColumnValues::Bool(_),
            _,
        ) => {}
    }
}

/// Replaces the validity of `rows` of `column` with `new`'s. Runs before the values are
/// spliced, while `column.values` still has its old length.
///
/// Does nothing if `rows` is out of range; `Dataset::replace` checks that.
fn splice_validity(column: &mut Column, rows: Range<usize>, new: &Column) {
    if column.validity.is_none() && new.validity.is_none() {
        return;
    }
    let mut validity = column
        .validity
        .take()
        .unwrap_or_else(|| Validity::all_valid(column.values.len()));
    validity.splice(rows, (0..new.values.len()).map(|row| new.is_valid(row)));
    column.validity = Some(validity);
    drop_full_validity(column);
}

/// Sets `column`'s validity to `None` if no row is missing, so equal columns compare and hash
/// the same.
fn drop_full_validity(column: &mut Column) {
    if column
        .validity
        .as_ref()
        .is_some_and(|validity| validity.first_missing().is_none())
    {
        column.validity = None;
    }
}

// Out-of-line so each `ColumnValues` variant shares one copy in `.wasm` builds.
#[inline(never)]
pub(crate) fn splice_copy<T: Copy>(old: &mut Vec<T>, rows: Range<usize>, new: &[T]) {
    let old_len = old.len();
    if rows.start > rows.end || rows.end > old_len {
        return;
    }
    let removed = rows.len();
    let tail_len = old_len - rows.end;
    if new.len() >= removed {
        let extra = new.len() - removed;
        if let Some(&fill) = new.first() {
            old.resize(old_len + extra, fill);
        }
        old.copy_within(rows.end..old_len, rows.start + new.len());
    } else {
        old.copy_within(rows.end..old_len, rows.start + new.len());
        old.truncate(rows.start + new.len() + tail_len);
    }
    if let Some(dst) = old.get_mut(rows.start..rows.start + new.len()) {
        dst.copy_from_slice(new);
    }
}

fn splice_vec<T: Copy>(old: &mut Vec<T>, rows: Range<usize>, new: &[T]) {
    splice_copy(old, rows, new);
}

fn check_unique_names(columns: &[Column]) -> Result<(), DatasetError> {
    // Datasets have a handful of columns, so comparing every pair is cheaper than a set.
    for (i, column) in columns.iter().enumerate() {
        if columns
            .iter()
            .skip(i + 1)
            .any(|other| other.name == column.name)
        {
            return Err(DatasetError::DuplicateName {
                column: column.name.clone(),
            });
        }
    }
    Ok(())
}

/// Returns the shared row count.
fn check_equal_lengths(columns: &[Column]) -> Result<usize, DatasetError> {
    let Some(first) = columns.first() else {
        return Ok(0);
    };
    let expected = first.values.len();
    match columns
        .iter()
        .find(|column| column.values.len() != expected)
    {
        Some(column) => Err(DatasetError::LengthMismatch {
            column: column.name.clone(),
            expected,
            found: column.values.len(),
        }),
        None => Ok(expected),
    }
}

fn check_validity_lengths(columns: &[Column]) -> Result<(), DatasetError> {
    for column in columns {
        let Some(validity) = &column.validity else {
            continue;
        };
        if validity.len() != column.values.len() {
            return Err(DatasetError::ValidityLengthMismatch {
                column: column.name.clone(),
                expected: column.values.len(),
                found: validity.len(),
            });
        }
    }
    Ok(())
}

/// Checks that each column's precision fits its type: numbers only, a step finite and above 0,
/// and a whole step for `i64` values, which can't fall between whole numbers.
fn check_precisions(columns: &[Column]) -> Result<(), DatasetError> {
    for column in columns {
        let column_type = column.values.column_type();
        let is_number = match column_type {
            ColumnType::F64 | ColumnType::I64 => true,
            ColumnType::Timestamp | ColumnType::Str | ColumnType::Bool => false,
        };
        let step = match column.meta.precision {
            Precision::Decimals(_) | Precision::Step(_) if !is_number => {
                return Err(DatasetError::PrecisionOnNonNumber {
                    column: column.name.clone(),
                    column_type,
                });
            }
            Precision::Auto | Precision::Decimals(_) => continue,
            Precision::Step(step) => step,
        };
        if !(step.is_finite() && step > 0.0) {
            return Err(DatasetError::InvalidStep {
                column: column.name.clone(),
            });
        }
        if column_type == ColumnType::I64 && step % 1.0 != 0.0 {
            return Err(DatasetError::FractionalStep {
                column: column.name.clone(),
            });
        }
    }
    Ok(())
}

/// Finds the key column by name, checks that its type has an order, every row has a value and
/// the values ascend, and returns its index.
fn find_sorted_key(columns: &[Column], name: &str) -> Result<usize, DatasetError> {
    let Some((index, column)) = columns.iter().enumerate().find(|(_, c)| c.name == name) else {
        return Err(DatasetError::KeyNotFound {
            column: String::from(name),
        });
    };
    match &column.values {
        ColumnValues::F64(_) | ColumnValues::I64(_) | ColumnValues::Timestamp(_) => {}
        ColumnValues::Str(_) | ColumnValues::Bool(_) => {
            return Err(DatasetError::KeyTypeNotSortable {
                column: column.name.clone(),
                column_type: column.values.column_type(),
            });
        }
    }
    if let Some(row) = column.validity.as_ref().and_then(Validity::first_missing) {
        return Err(DatasetError::KeyHasMissing {
            column: column.name.clone(),
            row,
        });
    }
    match &column.values {
        ColumnValues::F64(values) => {
            check_no_nan(column, values)?;
            check_sorted(column, values)?;
        }
        ColumnValues::I64(values) => check_sorted(column, values)?,
        ColumnValues::Timestamp(values) => check_sorted(column, values)?,
        // Rejected above.
        ColumnValues::Str(_) | ColumnValues::Bool(_) => {}
    }
    Ok(index)
}

fn check_no_nan(column: &Column, values: &[f64]) -> Result<(), DatasetError> {
    match values.iter().position(|value| value.is_nan()) {
        Some(row) => Err(DatasetError::KeyContainsNan {
            column: column.name.clone(),
            row,
        }),
        None => Ok(()),
    }
}

/// Checks that `values` never decrease. NaN must already be ruled out, because `NaN > x` is
/// false and would pass as sorted.
fn check_sorted<T: PartialOrd>(column: &Column, values: &[T]) -> Result<(), DatasetError> {
    let mut pairs = values.iter().zip(values.iter().skip(1));
    match pairs.position(|(previous, next)| previous > next) {
        // Pair `n` is rows `n` and `n + 1`; the later row is the one out of order.
        Some(pair) => Err(DatasetError::KeyNotSorted {
            column: column.name.clone(),
            row: pair + 1,
        }),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::{Dataset, DatasetError};
    use crate::column::{Column, ColumnType, ColumnValues, StrValues, Timestamp};
    use crate::schema::{ColumnSpec, Schema};
    use alloc::borrow::ToOwned;
    use alloc::string::ToString;
    use alloc::vec;
    use alloc::vec::Vec;

    fn times(nanos: &[i64]) -> Column {
        Column::new(
            "t",
            ColumnValues::Timestamp(nanos.iter().copied().map(Timestamp).collect()),
        )
    }

    fn prices(name: &str, values: &[f64]) -> Column {
        Column::new(name, ColumnValues::F64(values.to_vec()))
    }

    #[test]
    fn bars_keyed_by_time() {
        let bars = Dataset::new(
            vec![times(&[1, 2, 3]), prices("close", &[10.0, 11.0, 10.5])],
            Some("t"),
        )
        .unwrap();
        assert_eq!(bars.row_count(), 3, "three bars");
        assert_eq!(bars.columns().len(), 2, "column count");
        assert_eq!(bars.key().map(|c| c.name.as_str()), Some("t"), "key");
        assert_eq!(
            bars.column("close").map(|c| &c.values),
            Some(&ColumnValues::F64(vec![10.0, 11.0, 10.5])),
            "close column"
        );
        assert_eq!(bars.column("open"), None, "missing column");
    }

    #[test]
    fn key_can_be_a_later_column() {
        let profile = Dataset::new(
            vec![
                Column::new("volume", ColumnValues::I64(vec![5, 9])),
                prices("price", &[99.5, 100.0]),
            ],
            Some("price"),
        )
        .unwrap();
        assert_eq!(
            profile.key().map(|c| c.name.as_str()),
            Some("price"),
            "key is the second column"
        );
    }

    #[test]
    fn dataset_without_key() {
        let dataset = Dataset::new(vec![prices("close", &[2.0, 1.0])], None).unwrap();
        assert_eq!(dataset.key(), None, "no key");
        assert_eq!(
            dataset.row_count(),
            2,
            "unsorted values are fine without a key"
        );
    }

    #[test]
    fn schema_lists_columns_and_key_type() {
        let volume = Column::new("volume", ColumnValues::I64(vec![5]));
        let bars = Dataset::new(vec![times(&[1]), volume.clone()], Some("t")).unwrap();
        assert_eq!(
            bars.schema(),
            Schema {
                columns: vec![
                    ColumnSpec::new("t", ColumnType::Timestamp),
                    ColumnSpec::new("volume", ColumnType::I64),
                ],
                key: Some(ColumnType::Timestamp),
                tags: Vec::new(),
            },
            "keyed bars"
        );
        let unkeyed = Dataset::new(vec![volume], None).unwrap();
        assert_eq!(unkeyed.schema().key, None, "no key");
    }

    #[test]
    fn dataset_without_columns_has_no_rows() {
        let dataset = Dataset::new(Vec::new(), None).unwrap();
        assert_eq!(dataset.row_count(), 0, "no columns means no rows");
    }

    #[test]
    fn rows_must_be_in_range_even_without_columns() {
        let dataset = Dataset::new(Vec::new(), None).unwrap();
        assert_eq!(dataset.copy_rows(0..0), Some(dataset.clone()), "no rows");
        assert_eq!(dataset.copy_rows(0..1), None, "past the end");
        let bars = Dataset::new(vec![times(&[1, 2, 3])], Some("t")).unwrap();
        assert_eq!(
            bars.copy_rows(1..3),
            Some(Dataset::new(vec![times(&[2, 3])], Some("t")).unwrap()),
            "the last two rows"
        );
    }

    #[test]
    fn equal_keys_are_sorted() {
        let ticks = Dataset::new(vec![times(&[1, 1, 2])], Some("t"));
        assert!(ticks.is_ok(), "ticks may share a timestamp: {ticks:?}");
    }

    #[test]
    fn duplicate_names_are_rejected() {
        let result = Dataset::new(vec![prices("close", &[1.0]), prices("close", &[2.0])], None);
        assert_eq!(
            result,
            Err(DatasetError::DuplicateName {
                column: "close".to_owned()
            }),
            "the second `close` is the duplicate"
        );
    }

    #[test]
    fn different_lengths_are_rejected() {
        let result = Dataset::new(vec![times(&[1, 2]), prices("close", &[1.0])], None);
        assert_eq!(
            result,
            Err(DatasetError::LengthMismatch {
                column: "close".to_owned(),
                expected: 2,
                found: 1
            }),
            "`close` is shorter than `t`"
        );
    }

    #[test]
    fn missing_key_is_rejected() {
        let result = Dataset::new(vec![times(&[1])], Some("time"));
        assert_eq!(
            result,
            Err(DatasetError::KeyNotFound {
                column: "time".to_owned()
            }),
            "no column is named `time`"
        );
    }

    #[test]
    fn string_and_bool_keys_are_rejected() {
        let symbols = StrValues::from_strs(["A", "B"]).unwrap();
        let cases = [
            (ColumnValues::Str(symbols), ColumnType::Str),
            (ColumnValues::Bool(vec![false, true]), ColumnType::Bool),
        ];
        for (values, column_type) in cases {
            let result = Dataset::new(vec![Column::new("k", values)], Some("k"));
            assert_eq!(
                result,
                Err(DatasetError::KeyTypeNotSortable {
                    column: "k".to_owned(),
                    column_type
                }),
                "{column_type:?} key"
            );
        }
    }

    #[test]
    fn unsorted_key_reports_the_first_row_out_of_order() {
        let result = Dataset::new(vec![times(&[1, 3, 2, 0])], Some("t"));
        assert_eq!(
            result,
            Err(DatasetError::KeyNotSorted {
                column: "t".to_owned(),
                row: 2
            }),
            "row 2 is smaller than row 1"
        );
    }

    #[test]
    fn unsorted_integer_key_is_rejected() {
        let column = Column::new("n", ColumnValues::I64(vec![2, 1]));
        let result = Dataset::new(vec![column], Some("n"));
        assert_eq!(
            result,
            Err(DatasetError::KeyNotSorted {
                column: "n".to_owned(),
                row: 1
            }),
            "i64 keys are checked too"
        );
    }

    #[test]
    fn nan_in_a_float_key_is_rejected() {
        let cases: [(&[f64], usize); 5] = [
            (&[f64::NAN, 1.0], 0),
            (&[1.0, f64::NAN], 1),
            (&[1.0, 2.0, f64::NAN], 2),
            (&[f64::NAN], 0),
            // NaN is reported even when an earlier row is out of order.
            (&[3.0, 1.0, f64::NAN], 2),
        ];
        for (values, row) in cases {
            let result = Dataset::new(vec![prices("price", values)], Some("price"));
            assert_eq!(
                result,
                Err(DatasetError::KeyContainsNan {
                    column: "price".to_owned(),
                    row
                }),
                "NaN in {values:?}"
            );
        }
    }

    #[test]
    fn the_first_failed_check_is_reported() {
        // Duplicate names, unequal lengths and an unsorted key at once.
        let columns = vec![times(&[2, 1]), times(&[1]), prices("close", &[1.0, 2.0])];
        assert!(
            matches!(
                Dataset::new(columns, Some("t")),
                Err(DatasetError::DuplicateName { .. })
            ),
            "names before lengths"
        );
        // Unequal lengths and an unsorted key.
        let columns = vec![times(&[2, 1]), prices("close", &[1.0])];
        assert!(
            matches!(
                Dataset::new(columns, Some("t")),
                Err(DatasetError::LengthMismatch { .. })
            ),
            "lengths before the key"
        );
    }

    #[test]
    fn error_messages() {
        let cases = [
            (
                DatasetError::DuplicateName {
                    column: "close".to_owned(),
                },
                "two columns are named `close`",
            ),
            (
                DatasetError::LengthMismatch {
                    column: "close".to_owned(),
                    expected: 3,
                    found: 2,
                },
                "column `close` has 2 rows, but the first column has 3",
            ),
            (
                DatasetError::KeyNotFound {
                    column: "t".to_owned(),
                },
                "no column named `t` for the key",
            ),
            (
                DatasetError::KeyTypeNotSortable {
                    column: "t".to_owned(),
                    column_type: ColumnType::Bool,
                },
                "key column `t` has type Bool, which can't be sorted",
            ),
            (
                DatasetError::KeyNotSorted {
                    column: "t".to_owned(),
                    row: 4,
                },
                "key column `t` is out of order at row 4",
            ),
            (
                DatasetError::KeyContainsNan {
                    column: "p".to_owned(),
                    row: 1,
                },
                "key column `p` is NaN at row 1",
            ),
        ];
        for (error, message) in cases {
            assert_eq!(error.to_string(), message, "message for {error:?}");
        }
    }

    #[test]
    fn an_empty_dataset_has_a_schemas_columns_keyed_by_the_first_of_the_keys_type() {
        let spec = |name: &str, column_type| ColumnSpec::new(name, column_type);
        let schema = Schema {
            columns: vec![
                spec("symbol", ColumnType::Str),
                spec("time", ColumnType::Timestamp),
                spec("order", ColumnType::Timestamp),
                spec("size", ColumnType::I64),
                spec("live", ColumnType::Bool),
            ],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        };
        let expected = Dataset::new(
            vec![
                Column::new("symbol", ColumnValues::Str(StrValues::default())),
                Column::new("time", ColumnValues::Timestamp(Vec::new())),
                Column::new("order", ColumnValues::Timestamp(Vec::new())),
                Column::new("size", ColumnValues::I64(Vec::new())),
                Column::new("live", ColumnValues::Bool(Vec::new())),
            ],
            Some("time"),
        )
        .unwrap();
        assert_eq!(Dataset::empty(&schema), Some(expected));
        let unkeyed = Schema {
            key: None,
            ..schema.clone()
        };
        assert_eq!(Dataset::empty(&unkeyed).unwrap().key(), None, "no key");
        for (columns, key, case) in [
            (
                vec![spec("p", ColumnType::F64)],
                ColumnType::Timestamp,
                "no column of the key's type",
            ),
            (
                vec![spec("s", ColumnType::Str)],
                ColumnType::Str,
                "a key type that can't be a key",
            ),
            (
                vec![
                    spec("t", ColumnType::Timestamp),
                    spec("t", ColumnType::Timestamp),
                ],
                ColumnType::Timestamp,
                "two columns with one name",
            ),
        ] {
            let schema = Schema {
                columns,
                key: Some(key),
                tags: Vec::new(),
            };
            assert_eq!(Dataset::empty(&schema), None, "{case}");
        }
    }

    #[test]
    fn splice_copy_ignores_invalid_ranges() {
        let mut inverted = vec![1_u32, 2, 3];
        #[expect(
            clippy::reversed_empty_ranges,
            reason = "testing the inverted-range guard"
        )]
        super::splice_copy(&mut inverted, 2..1, &[9]);
        assert_eq!(inverted, [1, 2, 3], "inverted range is a no-op");

        let mut past_end = vec![1_u32, 2, 3];
        super::splice_copy(&mut past_end, 1..5, &[9]);
        assert_eq!(past_end, [1, 2, 3], "range past end is a no-op");
    }
}

// The tests of `append`, `update_last` and `replace` live in their own file, to keep this one
// short.
#[cfg(test)]
mod edit_tests;

#[cfg(test)]
mod validity_tests;

#[cfg(test)]
mod meta_tests;
