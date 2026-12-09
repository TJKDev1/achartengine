//! A source of bars read from CSV text.

use achart_core::{
    Change, Context, Dataset, DatasetError, Input, Node, NodeError, Schema, Timestamp,
};
use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use crate::bars::{Bar, Bars, bars_schema};

/// Bars from CSV text, sent once as a reset.
///
/// The first line names the columns. `time` (or `date`), `open`, `high`, `low`, `close` and
/// `volume` must be among them, in any order and any case; other columns are ignored. Fields are
/// split on commas, with no quoting, and blank lines are skipped. A byte order mark before the
/// header is skipped too. Rows must be in time order, and the numbers must be finite.
///
/// A time is a UTC date, `2024-01-02`, optionally followed by `T` or a space and `09:30` or
/// `09:30:15`, and an optional `Z`. The date and time of day must share one field: when the
/// header has both `time` and `date`, only `time` is read.
///
/// The node is [journaled](Node::journaled), because the file it was read from can change
/// between a run and its replay.
#[derive(Clone, Debug)]
pub struct CsvBars {
    bars: Dataset,
}

impl CsvBars {
    /// Reads bars from `text`.
    ///
    /// # Errors
    ///
    /// The first problem found, from the top: a missing header or column, a row with the wrong
    /// number of fields or a field that doesn't parse, or rows out of time order.
    pub fn parse(text: &str) -> Result<Self, CsvError> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut lines = text
            .lines()
            .enumerate()
            .map(|(index, line)| (index + 1, line.trim()))
            .filter(|(_, line)| !line.is_empty());
        let Some((_, header)) = lines.next() else {
            return Err(CsvError::NoHeader);
        };
        let header: Vec<&str> = split(header).collect();
        let fields = FieldIndices::find(&header)?;
        let mut bars = Bars::default();
        for (line, row) in lines {
            let row: Vec<&str> = split(row).collect();
            if row.len() != header.len() {
                return Err(CsvError::WrongFieldCount {
                    line,
                    expected: header.len(),
                    found: row.len(),
                });
            }
            bars.push(fields.read(line, &row)?);
        }
        let bars = bars.into_dataset().map_err(CsvError::Bars)?;
        Ok(Self { bars })
    }

    /// The bars that were read.
    #[must_use]
    pub fn bars(&self) -> &Dataset {
        &self.bars
    }
}

impl Node for CsvBars {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let changes = if context.starting_over() {
            vec![Change::Reset(self.bars.clone())]
        } else {
            Vec::new()
        };
        Ok(vec![changes])
    }

    fn journaled(&self) -> bool {
        true
    }
}

/// Why [`CsvBars::parse`] rejected its text. Lines count from 1, blank ones included.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CsvError {
    /// The text is empty or has only blank lines.
    NoHeader,
    /// The header doesn't name a column the bars need.
    MissingColumn {
        /// The column, as [`bars_schema`] names it.
        column: &'static str,
    },
    /// A row has more or fewer fields than the header.
    WrongFieldCount {
        /// The row's line.
        line: usize,
        /// Number of fields in the header.
        expected: usize,
        /// Number of fields in the row.
        found: usize,
    },
    /// A field isn't a time of the form [`CsvBars`] describes.
    BadTime {
        /// The field's line.
        line: usize,
        /// The field.
        text: String,
    },
    /// A field isn't a finite number.
    BadNumber {
        /// The field's line.
        line: usize,
        /// The field's column, as [`bars_schema`] names it.
        column: &'static str,
        /// The field.
        text: String,
    },
    /// The rows don't form a dataset, because the times go backwards. The error's row numbers
    /// count from 0 after the header and skip blank lines.
    Bars(DatasetError),
}

impl fmt::Display for CsvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoHeader => write!(f, "the CSV has no header line"),
            Self::MissingColumn { column } => write!(f, "the CSV has no `{column}` column"),
            Self::WrongFieldCount {
                line,
                expected,
                found,
            } => write!(
                f,
                "line {line} has {found} fields, but the header has {expected}"
            ),
            Self::BadTime { line, text } => write!(f, "line {line}: `{text}` isn't a time"),
            Self::BadNumber { line, column, text } => {
                write!(
                    f,
                    "line {line}: `{text}` isn't a finite number for `{column}`"
                )
            }
            Self::Bars(error) => write!(f, "the CSV rows aren't valid bars: {error}"),
        }
    }
}

impl core::error::Error for CsvError {}

/// The columns of [`bars_schema`] that hold numbers.
const NUMBER_COLUMNS: [&str; 5] = ["open", "high", "low", "close", "volume"];

/// Where each column of [`bars_schema`] is in a row.
struct FieldIndices {
    time: usize,
    /// In the order of [`NUMBER_COLUMNS`].
    numbers: [usize; NUMBER_COLUMNS.len()],
}

impl FieldIndices {
    fn find(header: &[&str]) -> Result<Self, CsvError> {
        let position = |name: &str| {
            header
                .iter()
                .position(|field| field.eq_ignore_ascii_case(name))
        };
        let time = position("time")
            .or_else(|| position("date"))
            .ok_or(CsvError::MissingColumn { column: "time" })?;
        let mut numbers = [0; NUMBER_COLUMNS.len()];
        for (index, column) in numbers.iter_mut().zip(NUMBER_COLUMNS) {
            *index = position(column).ok_or(CsvError::MissingColumn { column })?;
        }
        Ok(Self { time, numbers })
    }

    /// Reads the bar on line `line`, which has as many fields as the header.
    fn read(&self, line: usize, row: &[&str]) -> Result<Bar, CsvError> {
        // `parse` checked the field count, so every index is in the row.
        let field = |index: usize| row.get(index).copied().unwrap_or_default();
        let time_text = field(self.time);
        let time = parse_time(time_text).ok_or_else(|| CsvError::BadTime {
            line,
            text: time_text.to_owned(),
        })?;
        let mut numbers = [0.0; NUMBER_COLUMNS.len()];
        for ((number, &index), column) in numbers.iter_mut().zip(&self.numbers).zip(NUMBER_COLUMNS)
        {
            let text = field(index);
            let Some(parsed) = text.parse().ok().filter(|number: &f64| number.is_finite()) else {
                return Err(CsvError::BadNumber {
                    line,
                    column,
                    text: text.to_owned(),
                });
            };
            *number = parsed;
        }
        let [open, high, low, close, volume] = numbers;
        Ok(Bar {
            time,
            open,
            high,
            low,
            close,
            volume,
        })
    }
}

fn split(line: &str) -> impl Iterator<Item = &str> {
    line.split(',').map(str::trim)
}

/// Parses a time of the form [`CsvBars`] describes.
fn parse_time(text: &str) -> Option<Timestamp> {
    let text = text.strip_suffix('Z').unwrap_or(text);
    let (date, time_of_day) = match text.split_once(['T', ' ']) {
        Some((date, time_of_day)) => (date, Some(time_of_day)),
        None => (text, None),
    };
    let Timestamp(midnight) = parse_date(date)?;
    let seconds = match time_of_day {
        Some(text) => parse_seconds_of_day(text)?,
        None => 0,
    };
    midnight
        .checked_add(seconds * NANOS_PER_SECOND)
        .map(Timestamp)
}

const NANOS_PER_SECOND: i64 = 1_000_000_000;

/// `2024-01-02` as midnight UTC.
fn parse_date(text: &str) -> Option<Timestamp> {
    let mut parts = text.split('-');
    let year = parse_digits(parts.next()?, 4)?;
    let month = parse_digits(parts.next()?, 2)?;
    let day = parse_digits(parts.next()?, 2)?;
    if parts.next().is_some() {
        return None;
    }
    Timestamp::from_date(year, u8::try_from(month).ok()?, u8::try_from(day).ok()?)
}

/// `09:30` or `09:30:15` as seconds after midnight.
fn parse_seconds_of_day(text: &str) -> Option<i64> {
    let mut parts = text.split(':');
    let hour = parse_digits(parts.next()?, 2)?;
    let minute = parse_digits(parts.next()?, 2)?;
    let second = match parts.next() {
        Some(part) => parse_digits(part, 2)?,
        None => 0,
    };
    if parts.next().is_some() || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    Some(hour * 3600 + minute * 60 + second)
}

/// Exactly `count` ASCII digits as a number. `str::parse` would also take a sign.
fn parse_digits(text: &str, count: usize) -> Option<i64> {
    if text.len() != count || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

#[cfg(test)]
mod tests;
