//! Typed columns, the storage unit of a [`Dataset`](crate::Dataset).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

use crate::calendar::{Date, NANOS_PER_DAY, date_from_days, days_from_date};
use crate::hash::StableHasher;
use crate::meta::ColumnMeta;
use crate::validity::Validity;

/// A named column of values, all of one type.
#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    /// Name of the column, unique within its dataset.
    pub name: String,
    /// The values, one per row.
    pub values: ColumnValues,
    /// Which rows hold a value. `None` means every row does.
    ///
    /// A dataset keeps this `None` when no row is missing, so two columns with the same values
    /// and the same missing rows are equal.
    pub validity: Option<Validity>,
    /// How to show the values, and whether they may be exported.
    pub meta: ColumnMeta,
}

impl Column {
    /// Creates a column from a name and its values, with a value in every row.
    #[must_use]
    pub fn new(name: impl Into<String>, values: ColumnValues) -> Self {
        Self {
            name: name.into(),
            values,
            validity: None,
            meta: ColumnMeta::default(),
        }
    }

    /// Creates a column whose rows hold a value where `validity` says so.
    ///
    /// [`Dataset::new`](crate::Dataset::new) checks that `validity` has a bit for every row.
    #[must_use]
    pub fn with_validity(
        name: impl Into<String>,
        values: ColumnValues,
        validity: Validity,
    ) -> Self {
        Self {
            name: name.into(),
            values,
            validity: Some(validity),
            meta: ColumnMeta::default(),
        }
    }

    /// The column with `meta` as its metadata.
    #[must_use]
    pub fn with_meta(self, meta: ColumnMeta) -> Self {
        Self { meta, ..self }
    }

    /// Whether `row` holds a value. `false` if `row` is out of range.
    #[must_use]
    pub fn is_valid(&self, row: usize) -> bool {
        match &self.validity {
            Some(validity) => validity.get(row) == Some(true),
            None => row < self.values.len(),
        }
    }

    /// How many rows at the start `self` and `other` share, or 0 if their types differ. A row
    /// matches when both have its value or both miss it, and the stored values match too, as
    /// for `==`.
    pub(crate) fn common_prefix(&self, other: &Self) -> usize {
        let values = self.values.common_prefix(&other.values);
        let mut validity = (0..values).map(|row| (self.is_valid(row), other.is_valid(row)));
        validity.position(|(a, b)| a != b).unwrap_or(values)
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
    /// No values of type `column_type`.
    pub(crate) fn empty(column_type: ColumnType) -> Self {
        match column_type {
            ColumnType::F64 => Self::F64(Vec::new()),
            ColumnType::I64 => Self::I64(Vec::new()),
            ColumnType::Timestamp => Self::Timestamp(Vec::new()),
            ColumnType::Str => Self::Str(StrValues::default()),
            ColumnType::Bool => Self::Bool(Vec::new()),
        }
    }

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
///
/// Two columns are equal when their rows hold the same strings, whatever their codes.
#[derive(Clone, Debug, Default)]
pub struct StrValues {
    // Invariants:
    // - every code is a valid index into `dictionary`;
    // - `row_counts[i]` is the number of rows whose code is `i`;
    // - the entries that rows use are distinct;
    // - an entry no row uses is empty, and a later new string takes its place. A feed that
    //   sends a new label on every tick would otherwise grow the dictionary forever.
    dictionary: Vec<String>,
    row_counts: Vec<usize>,
    codes: Vec<u32>,
}

impl PartialEq for StrValues {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && (0..self.len()).all(|row| self.get(row) == other.get(row))
    }
}

impl Eq for StrValues {}

impl StrValues {
    /// Encodes `strs`, giving each distinct string a code in order of first appearance.
    ///
    /// Returns `None` if there are more than `u32::MAX` distinct strings.
    #[must_use]
    pub fn from_strs<'a>(strs: impl IntoIterator<Item = &'a str>) -> Option<Self> {
        let mut index = StrIndex::default();
        let mut encoded = Self::default();
        for s in strs {
            encoded.push_str(&mut index, s)?;
        }
        Some(encoded)
    }

    fn push_str(&mut self, index: &mut StrIndex, s: &str) -> Option<()> {
        let code = if let Some(code) = index.get(&self.dictionary, s) {
            code
        } else {
            let code = u32::try_from(self.dictionary.len()).ok()?;
            self.dictionary.push(String::from(s));
            self.row_counts.push(0);
            index.insert(&self.dictionary, code);
            code
        };
        self.codes.push(code);
        self.count_row(code);
        Some(())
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

    /// The strings, indexed by code.
    ///
    /// An entry that no row uses is `""`, and a later edit may put a new string there. It looks
    /// the same as a real empty string, so to list the strings rows hold, go through
    /// [`codes`](Self::codes) instead.
    #[must_use]
    pub fn dictionary(&self) -> &[String] {
        &self.dictionary
    }

    /// One code per row, each an index into [`dictionary`](Self::dictionary).
    #[must_use]
    pub fn codes(&self) -> &[u32] {
        &self.codes
    }

    /// Works out how `other`'s rows would be coded in this column, without changing it.
    /// [`splice`](Self::splice) then applies the result.
    ///
    /// Strings the dictionary already has keep their codes. A new string takes the first entry
    /// no row uses, or goes at the end if there is none. Entries that only the replaced rows use
    /// still count as used here, so an edit can add one entry that a later edit reuses. Strings
    /// in `other`'s dictionary that none of its rows use are left out.
    ///
    /// Returns `None` if the dictionary would pass `u32::MAX` strings.
    pub(crate) fn encode(&self, other: &Self) -> Option<StrEdit> {
        let mut free = self
            .row_counts
            .iter()
            .enumerate()
            .filter(|&(_, &count)| count == 0)
            .map(|(index, _)| index);
        let mut end = self.dictionary.len();
        let mut new_strings = Vec::new();
        // The code in this column of each of `other`'s dictionary entries. An entry no row of
        // `other` uses gets 0, which no code of `other` looks up.
        let mut translated = Vec::with_capacity(other.dictionary.len());
        for (s, &count) in other.dictionary.iter().zip(&other.row_counts) {
            if count == 0 {
                translated.push(0);
                continue;
            }
            let index = if let Some(index) = self.index_of_used(s) {
                index
            } else {
                let index = free.next().unwrap_or(end);
                end = end.max(index + 1);
                new_strings.push((index, s.clone()));
                index
            };
            translated.push(u32::try_from(index).ok()?);
        }
        let mut codes = Vec::with_capacity(other.codes.len());
        for &code in &other.codes {
            codes.push(*translated.get(usize::try_from(code).ok()?)?);
        }
        Some(StrEdit { codes, new_strings })
    }

    /// The index of `s` among the entries that rows use.
    fn index_of_used(&self, s: &str) -> Option<usize> {
        // An unused entry is `""`, so it's skipped, or a real empty string would match it.
        // Dictionaries hold a few hundred strings, and an edit usually brings one or two, so a
        // linear search beats building a map.
        self.dictionary
            .iter()
            .zip(&self.row_counts)
            .position(|(entry, &count)| count > 0 && entry == s)
    }

    /// The strings in `rows`, encoded afresh so the dictionary holds only the strings they use.
    /// `None` if `rows` is out of range.
    pub(crate) fn copy_rows(&self, rows: Range<usize>) -> Option<Self> {
        let mut strs = Vec::with_capacity(rows.len());
        for row in rows {
            strs.push(self.get(row)?);
        }
        Self::from_strs(strs)
    }

    /// Replaces `rows` with the rows of `edit`, which must come from [`encode`](Self::encode)
    /// on this column as it is now. Does nothing if `rows` is out of range.
    pub(crate) fn splice(&mut self, rows: Range<usize>, edit: StrEdit) {
        let Some(removed) = self.codes.get(rows.clone()) else {
            return;
        };
        let removed = removed.to_vec();
        // Indexes past the end are consecutive from `dictionary.len()`, because `encode` handed
        // them out in order, so each push lands on its index.
        for (index, s) in edit.new_strings {
            if let Some(entry) = self.dictionary.get_mut(index) {
                *entry = s;
            } else {
                self.dictionary.push(s);
                self.row_counts.push(0);
            }
        }
        // Counting the new rows first keeps a string that replaces itself, such as an unchanged
        // label in `update_last`, from being dropped when its old row goes.
        for &code in &edit.codes {
            self.count_row(code);
        }
        for code in removed {
            self.uncount_row(code);
        }
        crate::dataset::splice_copy(&mut self.codes, rows, &edit.codes);
    }

    /// Counts one more row using `code`.
    fn count_row(&mut self, code: u32) {
        if let Some(count) = self.row_count_mut(code) {
            *count += 1;
        }
    }

    /// Counts one less row using `code`, and empties its entry if that was the last.
    fn uncount_row(&mut self, code: u32) {
        let Some(count) = self.row_count_mut(code) else {
            return;
        };
        *count = count.saturating_sub(1);
        if *count > 0 {
            return;
        }
        if let Some(entry) = usize::try_from(code)
            .ok()
            .and_then(|index| self.dictionary.get_mut(index))
        {
            // Frees the string's memory now, instead of when an edit reuses the entry.
            *entry = String::new();
        }
    }

    fn row_count_mut(&mut self, code: u32) -> Option<&mut usize> {
        self.row_counts.get_mut(usize::try_from(code).ok()?)
    }
}

/// What [`StrValues::encode`] worked out for an edit: the new rows' codes in the column's
/// dictionary, and the strings to write into the dictionary first.
#[derive(Debug, Default)]
pub(crate) struct StrEdit {
    /// One code per new row.
    codes: Vec<u32>,
    /// Each new string with the dictionary index it goes at: an emptied entry, or the end.
    new_strings: Vec<(usize, String)>,
}

/// Deterministic open-addressed index from string to dictionary code, used while building a
/// [`StrValues`] without pulling `BTreeMap<&str, u32>` into the lite `.wasm` (#527).
#[derive(Default)]
struct StrIndex {
    /// Power-of-two table of dictionary codes; `None` marks an empty slot.
    slots: Vec<Option<u32>>,
    len: usize,
}

impl StrIndex {
    fn get(&self, dictionary: &[String], target: &str) -> Option<u32> {
        if self.slots.is_empty() {
            return None;
        }
        let mask = self.slots.len() - 1;
        let mut slot = hash_slot(target, mask);
        for _ in 0..self.slots.len() {
            let code = self.slots.get(slot).copied().flatten()?;
            if dictionary
                .get(usize::try_from(code).ok()?)
                .is_some_and(|entry| entry == target)
            {
                return Some(code);
            }
            slot = (slot + 1) & mask;
        }
        None
    }

    fn insert(&mut self, dictionary: &[String], code: u32) {
        if self.len * 2 >= self.slots.len() {
            self.grow(dictionary);
        }
        self.place(dictionary, code);
        self.len += 1;
    }

    fn grow(&mut self, dictionary: &[String]) {
        let next_cap = (self.slots.len() * 2).max(16);
        let old = core::mem::replace(&mut self.slots, vec![None; next_cap]);
        for code in old.into_iter().flatten() {
            self.place(dictionary, code);
        }
    }

    fn place(&mut self, dictionary: &[String], code: u32) {
        let Some(text) = usize::try_from(code)
            .ok()
            .and_then(|index| dictionary.get(index))
        else {
            return;
        };
        let mask = self.slots.len() - 1;
        let mut slot = hash_slot(text, mask);
        for _ in 0..self.slots.len() {
            let Some(cell) = self.slots.get_mut(slot) else {
                return;
            };
            if cell.is_none() {
                *cell = Some(code);
                return;
            }
            slot = (slot + 1) & mask;
        }
    }
}

fn hash_slot(text: &str, mask: usize) -> usize {
    let mut hasher = StableHasher::new();
    hasher.write_bytes(text.as_bytes());
    #[expect(
        clippy::cast_possible_truncation,
        reason = "only the low bits masked to a power-of-two table size are kept"
    )]
    {
        (hasher.finish() as usize) & mask
    }
}

#[cfg(test)]
mod tests {
    use super::{ColumnType, ColumnValues, StrValues, Timestamp};
    use alloc::borrow::ToOwned;
    use alloc::format;
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;
    use core::ops::Range;

    #[test]
    fn many_distinct_strings_keep_first_appearance_codes() {
        let labels: Vec<String> = (0..40).map(|i| format!("sym-{i}")).collect();
        let repeated: Vec<&str> = labels
            .iter()
            .chain(labels.iter().rev())
            .map(String::as_str)
            .collect();
        let values = StrValues::from_strs(repeated).unwrap();
        assert_eq!(
            values.dictionary().len(),
            40,
            "one entry per distinct label"
        );
        for (i, label) in labels.iter().enumerate() {
            assert_eq!(values.get(i), Some(label.as_str()), "first pass at row {i}");
            assert_eq!(
                values.get(79 - i),
                Some(label.as_str()),
                "second pass at row {}",
                79 - i
            );
        }
    }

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

    /// Replaces `rows` of `values` with `strs`, the way `Dataset::replace` does.
    fn replace(values: &mut StrValues, rows: Range<usize>, strs: &StrValues) {
        let edit = values.encode(strs).unwrap();
        values.splice(rows, edit);
    }

    fn strs(list: &[&str]) -> StrValues {
        StrValues::from_strs(list.iter().copied()).unwrap()
    }

    #[test]
    fn a_string_no_row_uses_is_emptied_and_its_entry_reused() {
        let mut values = strs(&["A", "B", "C"]);
        replace(&mut values, 1..2, &strs(&[]));
        assert_eq!(values.dictionary(), ["A", "", "C"], "B is gone");
        assert_eq!(values.codes(), [0, 2], "codes after the delete");
        replace(&mut values, 2..2, &strs(&["D"]));
        assert_eq!(values.dictionary(), ["A", "D", "C"], "D takes B's entry");
        assert_eq!(values.codes(), [0, 2, 1], "codes after the append");
    }

    #[test]
    fn new_strings_go_at_the_end_when_no_entry_is_free() {
        let mut values = strs(&["A"]);
        replace(&mut values, 1..1, &strs(&["X", "Y", "X"]));
        assert_eq!(values.dictionary(), ["A", "X", "Y"], "dictionary");
        assert_eq!(values.codes(), [0, 1, 2, 1], "codes");
    }

    #[test]
    fn a_label_that_changes_on_every_edit_keeps_the_dictionary_small() {
        let mut values = strs(&["start"]);
        for tick in 0..1000 {
            replace(&mut values, 0..1, &strs(&[&format!("tick {tick}")]));
        }
        assert_eq!(values.get(0), Some("tick 999"), "the last label");
        assert_eq!(
            values.dictionary().len(),
            2,
            "the old label and the new one"
        );
    }

    #[test]
    fn a_string_that_replaces_itself_stays() {
        let mut values = strs(&["A", "B"]);
        replace(&mut values, 0..1, &strs(&["A"]));
        assert_eq!(values.dictionary(), ["A", "B"], "dictionary");
        assert_eq!(values.get(0), Some("A"), "row 0");
    }

    #[test]
    fn strings_the_new_rows_dont_use_are_left_out() {
        let mut new = strs(&["X", "Y"]);
        replace(&mut new, 1..2, &strs(&[]));
        let mut values = strs(&["A"]);
        replace(&mut values, 1..1, &new);
        assert_eq!(
            values.dictionary(),
            ["A", "X"],
            "Y's empty entry stays behind"
        );
        assert_eq!(values.codes(), [0, 1], "codes");
    }

    #[test]
    fn an_empty_entry_is_not_mistaken_for_an_empty_string() {
        // Entry 0 is empty because no row uses it; entry 1 holds a real empty string.
        let mut values = strs(&["X", ""]);
        replace(&mut values, 0..1, &strs(&[]));
        replace(&mut values, 1..1, &strs(&[""]));
        assert_eq!(
            values.codes(),
            [1, 1],
            "both rows use the real empty string"
        );
    }

    #[test]
    fn columns_are_equal_when_their_rows_are() {
        let ab = strs(&["A", "B"]);
        // The same rows as `ab`, but B has code 0 and entry 1 is emptied.
        let mut recoded = strs(&["B", "C"]);
        replace(&mut recoded, 0..2, &strs(&["A", "B"]));
        assert_ne!(recoded.codes(), ab.codes(), "the codes differ");
        assert_eq!(recoded, ab, "the rows don't");
        assert_ne!(strs(&["A", "C"]), ab, "a row differs");
        assert_ne!(strs(&["A"]), ab, "a row is missing");
        assert_ne!(ab, strs(&["A"]), "a row is missing on the other side");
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
            row_counts: vec![1, 1],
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

    #[test]
    fn str_index_spreads_hashes_and_grows_at_half_load() {
        let dictionary: Vec<String> = (0..10).map(|i| format!("sym-{i}")).collect();
        let slots: Vec<usize> = dictionary
            .iter()
            .map(|name| super::hash_slot(name, 15))
            .collect();
        assert!(
            slots.iter().any(|&slot| slot != 0) && slots.iter().any(|&slot| slot != 1),
            "hash_slot spreads across buckets: {slots:?}"
        );
        let mut index = super::StrIndex::default();
        for code in 0..8_u32 {
            index.insert(&dictionary, code);
        }
        assert_eq!(index.slots.len(), 16, "8 entries fit in 16 slots");
        index.insert(&dictionary, 8);
        assert_eq!(
            index.slots.len(),
            32,
            "9th entry doubles table at half load"
        );
        for (code, name) in dictionary.iter().take(9).enumerate() {
            assert_eq!(
                index.get(&dictionary, name),
                u32::try_from(code).ok(),
                "lookup {name}"
            );
        }
    }
}
