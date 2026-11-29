//! Typed columns, the storage unit of a [`Dataset`](crate::Dataset).

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

use crate::calendar::{Date, NANOS_PER_DAY, date_from_days, days_from_date};

/// A named column of values, all of one type.
#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    /// Name of the column, unique within its dataset.
    pub name: String,
    /// The values, one per row.
    pub values: ColumnValues,
}

impl Column {
    /// Creates a column from a name and its values.
    #[must_use]
    pub fn new(name: impl Into<String>, values: ColumnValues) -> Self {
        Self {
            name: name.into(),
            values,
        }
    }
}

/// The values of a column, stored as one contiguous array per type.
#[derive(Clone, Debug, PartialEq)]
pub enum ColumnValues {
    /// 64-bit floats, such as prices.
    F64(Vec<f64>),
    /// 64-bit signed integers, such as volumes or counts.
    I64(Vec<i64>),
    /// Points in time.
    Timestamp(Vec<Timestamp>),
    /// Strings, dictionary-encoded.
    Str(StrValues),
    /// Booleans.
    Bool(Vec<bool>),
}

impl ColumnValues {
    /// Number of values (rows) in the column.
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Self::F64(values) => values.len(),
            Self::I64(values) => values.len(),
            Self::Timestamp(values) => values.len(),
            Self::Str(values) => values.len(),
            Self::Bool(values) => values.len(),
        }
    }

    /// Returns `true` if the column has no values.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The type of the values.
    #[must_use]
    pub fn column_type(&self) -> ColumnType {
        match self {
            Self::F64(_) => ColumnType::F64,
            Self::I64(_) => ColumnType::I64,
            Self::Timestamp(_) => ColumnType::Timestamp,
            Self::Str(_) => ColumnType::Str,
            Self::Bool(_) => ColumnType::Bool,
        }
    }

    /// A copy of the values in `rows`, or `None` if `rows` is out of range.
    pub(crate) fn copy_rows(&self, rows: Range<usize>) -> Option<Self> {
        Some(match self {
            Self::F64(values) => Self::F64(values.get(rows)?.to_vec()),
            Self::I64(values) => Self::I64(values.get(rows)?.to_vec()),
            Self::Timestamp(values) => Self::Timestamp(values.get(rows)?.to_vec()),
            Self::Str(values) => Self::Str(values.copy_rows(rows)?),
            Self::Bool(values) => Self::Bool(values.get(rows)?.to_vec()),
        })
    }

    /// How many values at the start `self` and `other` share, or 0 if their types differ.
    ///
    /// Floats are compared by their bits, so a NaN matches the same NaN. With `==` it never
    /// would, and every NaN would look like a change.
    pub(crate) fn common_prefix(&self, other: &Self) -> usize {
        match (self, other) {
            (Self::F64(a), Self::F64(b)) => prefix_len(a, b, |x, y| x.to_bits() == y.to_bits()),
            (Self::I64(a), Self::I64(b)) => prefix_len(a, b, PartialEq::eq),
            (Self::Timestamp(a), Self::Timestamp(b)) => prefix_len(a, b, PartialEq::eq),
            (Self::Str(a), Self::Str(b)) => (0..a.len().min(b.len()))
                .take_while(|&row| a.get(row) == b.get(row))
                .count(),
            (Self::Bool(a), Self::Bool(b)) => prefix_len(a, b, PartialEq::eq),
            (
                Self::F64(_) | Self::I64(_) | Self::Timestamp(_) | Self::Str(_) | Self::Bool(_),
                _,
            ) => 0,
        }
    }
}

/// How many values at the start of `a` and `b` are the `same`.
fn prefix_len<T>(a: &[T], b: &[T], same: impl Fn(&T, &T) -> bool) -> usize {
    a.iter().zip(b).take_while(|&(x, y)| same(x, y)).count()
}

/// The type of a column's values, without the values themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ColumnType {
    /// See [`ColumnValues::F64`].
    F64,
    /// See [`ColumnValues::I64`].
    I64,
    /// See [`ColumnValues::Timestamp`].
    Timestamp,
    /// See [`ColumnValues::Str`].
    Str,
    /// See [`ColumnValues::Bool`].
    Bool,
}

/// A point in time, in nanoseconds since the Unix epoch (UTC).
///
/// An `i64` of nanoseconds covers the years 1677 to 2262. Timestamps carry no time zone; a
/// frontend or calendar plugin converts them for display.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(pub i64);

impl Timestamp {
    /// Midnight UTC at the start of a date in the proleptic Gregorian calendar.
    ///
    /// `None` if there is no such date, such as February 30, or if it is outside the years a
    /// timestamp covers.
    #[must_use]
    pub fn from_date(year: i64, month: u8, day: u8) -> Option<Self> {
        // Far beyond the years a timestamp covers, and small enough that counting days can't
        // overflow.
        if !(-1_000_000..=1_000_000).contains(&year) || !(1..=12).contains(&month) {
            return None;
        }
        let date = Date {
            year,
            month: i64::from(month),
            day: i64::from(day),
        };
        let days = days_from_date(date);
        // `days_from_date` rolls a day past the end of its month, such as February 30, into the
        // next month. Converting back gives a different date, which rejects it.
        if date_from_days(days) != date {
            return None;
        }
        days.checked_mul(NANOS_PER_DAY).map(Self)
    }
}

/// Dictionary-encoded strings: each distinct string is stored once, and each row holds the
/// index of its string.
///
/// Symbols, exchange names and categories repeat on most rows, so a 1M-row column of a few
/// hundred symbols costs 4 MB of codes plus the dictionary, instead of a `String` per row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StrValues {
    // Invariant: every code is a valid index into `dictionary`.
    dictionary: Vec<String>,
    codes: Vec<u32>,
}

impl StrValues {
    /// Encodes `strs`, giving each distinct string a code in order of first appearance.
    ///
    /// Returns `None` if there are more than `u32::MAX` distinct strings.
    #[must_use]
    pub fn from_strs<'a>(strs: impl IntoIterator<Item = &'a str>) -> Option<Self> {
        let mut code_of: BTreeMap<&str, u32> = BTreeMap::new();
        let mut encoded = Self::default();
        for s in strs {
            let code = if let Some(&code) = code_of.get(s) {
                code
            } else {
                let code = u32::try_from(encoded.dictionary.len()).ok()?;
                code_of.insert(s, code);
                encoded.dictionary.push(String::from(s));
                code
            };
            encoded.codes.push(code);
        }
        Some(encoded)
    }

    /// The string in `row`, or `None` if `row` is out of range.
    #[must_use]
    pub fn get(&self, row: usize) -> Option<&str> {
        let code = *self.codes.get(row)?;
        self.dictionary
            .get(usize::try_from(code).ok()?)
            .map(String::as_str)
    }

    /// Number of rows.
    #[must_use]
    pub fn len(&self) -> usize {
        self.codes.len()
    }

    /// Returns `true` if there are no rows.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.codes.is_empty()
    }

    /// The distinct strings, indexed by code.
    #[must_use]
    pub fn dictionary(&self) -> &[String] {
        &self.dictionary
    }

    /// One code per row, each an index into [`dictionary`](Self::dictionary).
    #[must_use]
    pub fn codes(&self) -> &[u32] {
        &self.codes
    }

    /// `other`'s row codes, translated into this column's dictionary. Strings the dictionary
    /// lacks are added to it.
    ///
    /// Returns `None` if the dictionary would pass `u32::MAX` strings. The strings added before
    /// that stay in the dictionary, which is harmless because no row uses them.
    pub(crate) fn adopt_codes(&mut self, other: &Self) -> Option<Vec<u32>> {
        // Dictionaries hold a few hundred strings, and an edit usually brings one or two, so a
        // linear search beats building a map.
        let mut translated = Vec::with_capacity(other.dictionary.len());
        for s in &other.dictionary {
            let index = self
                .dictionary
                .iter()
                .position(|d| d == s)
                .unwrap_or_else(|| {
                    self.dictionary.push(s.clone());
                    self.dictionary.len() - 1
                });
            translated.push(u32::try_from(index).ok()?);
        }
        other
            .codes
            .iter()
            .map(|&code| translated.get(usize::try_from(code).ok()?).copied())
            .collect()
    }

    /// The strings in `rows`, encoded afresh so the dictionary holds only the strings they use.
    /// `None` if `rows` is out of range.
    pub(crate) fn copy_rows(&self, rows: Range<usize>) -> Option<Self> {
        let strs: Option<Vec<&str>> = rows.map(|row| self.get(row)).collect();
        Self::from_strs(strs?)
    }

    /// Replaces the codes in `rows` with `codes`, which must come from
    /// [`adopt_codes`](Self::adopt_codes) on this column. Does nothing if `rows` is out of range.
    pub(crate) fn splice_codes(&mut self, rows: Range<usize>, codes: Vec<u32>) {
        if self.codes.get(rows.clone()).is_some() {
            self.codes.splice(rows, codes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ColumnType, ColumnValues, StrValues, Timestamp};
    use alloc::borrow::ToOwned;
    use alloc::vec;

    #[test]
    fn len_and_type_match_each_variant() {
        let symbols = StrValues::from_strs(["BTC", "ETH"]).unwrap();
        let cases = [
            (ColumnValues::F64(vec![1.0, 2.0]), ColumnType::F64),
            (ColumnValues::I64(vec![1, 2]), ColumnType::I64),
            (
                ColumnValues::Timestamp(vec![Timestamp(1), Timestamp(2)]),
                ColumnType::Timestamp,
            ),
            (ColumnValues::Str(symbols), ColumnType::Str),
            (ColumnValues::Bool(vec![true, false]), ColumnType::Bool),
        ];
        for (values, column_type) in cases {
            assert_eq!(values.len(), 2, "{column_type:?} column has two rows");
            assert!(!values.is_empty(), "{column_type:?} column is not empty");
            assert_eq!(values.column_type(), column_type, "type of {values:?}");
        }
    }

    #[test]
    fn empty_column_is_empty() {
        let values = ColumnValues::F64(vec![]);
        assert!(values.is_empty(), "a column with no values is empty");
    }

    #[test]
    fn strings_are_encoded_once_in_order_of_first_appearance() {
        let symbols = StrValues::from_strs(["ETH", "BTC", "ETH", "ETH", "BTC"]).unwrap();
        assert_eq!(symbols.dictionary(), ["ETH", "BTC"], "dictionary");
        assert_eq!(symbols.codes(), [0, 1, 0, 0, 1], "codes");
        assert_eq!(symbols.len(), 5, "one code per row");
        assert!(!symbols.is_empty(), "five rows is not empty");
    }

    #[test]
    fn get_decodes_each_row() {
        let symbols = StrValues::from_strs(["ETH", "BTC", "ETH"]).unwrap();
        assert_eq!(symbols.get(0), Some("ETH"), "row 0");
        assert_eq!(symbols.get(1), Some("BTC"), "row 1");
        assert_eq!(symbols.get(2), Some("ETH"), "row 2");
        assert_eq!(symbols.get(3), None, "past the last row");
    }

    #[test]
    fn no_strings_give_an_empty_column() {
        let symbols = StrValues::from_strs([]).unwrap();
        assert!(symbols.is_empty(), "no rows");
        assert!(symbols.dictionary().is_empty(), "no dictionary entries");
    }

    #[test]
    fn dates_give_midnight_utc() {
        const DAY: i64 = 86_400 * 1_000_000_000;
        let cases = [
            ((1970, 1, 1), Some(0)),
            ((1969, 12, 31), Some(-DAY)),
            ((2000, 2, 29), Some(11_016 * DAY)),
            // The last and first days a timestamp holds.
            ((2262, 4, 11), Some(106_751 * DAY)),
            ((1677, 9, 22), Some(-106_751 * DAY)),
            ((2001, 2, 29), None),
            ((2024, 4, 31), None),
            ((2024, 1, 0), None),
            ((2024, 0, 1), None),
            ((2024, 13, 1), None),
            ((2262, 4, 12), None),
            ((1_000_000, 1, 1), None),
            ((1_000_001, 1, 1), None),
            ((-1_000_001, 1, 1), None),
            ((i64::MAX, 1, 1), None),
        ];
        for ((year, month, day), nanos) in cases {
            assert_eq!(
                Timestamp::from_date(year, month, day),
                nanos.map(Timestamp),
                "{year}-{month}-{day}"
            );
        }
    }

    /// One column of each type, holding `a, b, c` for that type.
    fn one_of_each_type() -> [ColumnValues; 5] {
        [
            ColumnValues::F64(vec![1.0, 2.0, 3.0]),
            ColumnValues::I64(vec![1, 2, 3]),
            ColumnValues::Timestamp(vec![Timestamp(1), Timestamp(2), Timestamp(3)]),
            ColumnValues::Str(StrValues::from_strs(["a", "b", "c"]).unwrap()),
            ColumnValues::Bool(vec![true, false, true]),
        ]
    }

    #[test]
    fn rows_copies_a_range_of_any_type() {
        let expected = [
            ColumnValues::F64(vec![2.0, 3.0]),
            ColumnValues::I64(vec![2, 3]),
            ColumnValues::Timestamp(vec![Timestamp(2), Timestamp(3)]),
            ColumnValues::Str(StrValues::from_strs(["b", "c"]).unwrap()),
            ColumnValues::Bool(vec![false, true]),
        ];
        for (values, expected) in one_of_each_type().into_iter().zip(expected) {
            let column_type = values.column_type();
            assert_eq!(
                values.copy_rows(1..3),
                Some(expected),
                "{column_type:?}: rows 1..3"
            );
            assert_eq!(
                values.copy_rows(2..4),
                None,
                "{column_type:?}: past the end"
            );
        }
    }

    #[test]
    fn common_prefix_counts_the_values_both_start_with() {
        let shorter_and_different = [
            ColumnValues::F64(vec![1.0, 2.0, 9.0]),
            ColumnValues::I64(vec![1, 2, 9]),
            ColumnValues::Timestamp(vec![Timestamp(1), Timestamp(2), Timestamp(9)]),
            ColumnValues::Str(StrValues::from_strs(["a", "b", "z"]).unwrap()),
            ColumnValues::Bool(vec![true, false, false]),
        ];
        for (values, other) in one_of_each_type().into_iter().zip(shorter_and_different) {
            let column_type = values.column_type();
            assert_eq!(
                values.common_prefix(&values),
                3,
                "{column_type:?}: with itself"
            );
            assert_eq!(
                values.common_prefix(&other),
                2,
                "{column_type:?}: third differs"
            );
        }
        let [floats, integers, ..] = one_of_each_type();
        assert_eq!(
            floats.common_prefix(&integers),
            0,
            "different types share nothing"
        );
    }

    #[test]
    fn common_prefix_matches_strings_whatever_their_codes() {
        // The same strings, coded 0, 1 in one column and 1, 0 in the other.
        let ab = ColumnValues::Str(StrValues::from_strs(["a", "b"]).unwrap());
        let reversed = StrValues {
            dictionary: vec!["b".to_owned(), "a".to_owned()],
            codes: vec![1, 0],
        };
        assert_eq!(
            ab.common_prefix(&ColumnValues::Str(reversed)),
            2,
            "a, b in both"
        );
    }

    #[test]
    fn common_prefix_matches_nan_with_itself() {
        let nan = ColumnValues::F64(vec![f64::NAN, 1.0]);
        assert_eq!(nan.common_prefix(&nan.clone()), 2, "the same NaN");
    }
}
