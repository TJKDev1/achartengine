//! The four messages of the update protocol (DESIGN §6.3), which nodes send each other through
//! the graph.

use alloc::borrow::ToOwned;
use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

use crate::column::{ColumnValues, Timestamp};
use crate::dataset::{Dataset, EditError};

/// A change to the dataset on a port.
///
/// The rows a change carries are themselves a [`Dataset`], so they have equal lengths and a
/// sorted key. Every change but `Reset` must have the same columns as the dataset it edits.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// Replaces the whole dataset. A port's first change is always a reset.
    Reset(Dataset),
    /// New rows at the end.
    Append(Dataset),
    /// A new version of the last row, such as a bar that is still forming. Exactly one row.
    UpdateLast(Dataset),
    /// A late correction: `rows` is replaced by `with`, which may have a different number of
    /// rows.
    Revise {
        /// The rows to replace, counted from 0 in the dataset before the change.
        rows: Range<usize>,
        /// The rows that take their place.
        with: Dataset,
    },
}

impl Change {
    /// Applies the change to `dataset`.
    ///
    /// # Errors
    ///
    /// The errors of [`Dataset::append`], [`Dataset::update_last`] and [`Dataset::replace`]. A
    /// reset can't fail, because it replaces the columns too.
    pub fn apply(&self, dataset: &mut Dataset) -> Result<(), EditError> {
        match self {
            Self::Reset(new) => {
                // Reuses `dataset`'s allocations, where `*dataset = new.clone()` would not.
                new.clone_into(dataset);
                Ok(())
            }
            Self::Append(rows) => dataset.append(rows),
            Self::UpdateLast(row) => dataset.update_last(row),
            Self::Revise { rows, with } => dataset.replace(rows.clone(), with),
        }
    }

    /// Whether applying the change can't alter any dataset: an append of no rows, or a revise
    /// that replaces no rows with no rows.
    ///
    /// Such a change can still fail, when its columns don't match.
    pub(crate) fn changes_nothing(&self) -> bool {
        match self {
            Self::Append(rows) => rows.row_count() == 0,
            Self::Revise { rows, with } => rows.is_empty() && with.row_count() == 0,
            Self::Reset(_) | Self::UpdateLast(_) => false,
        }
    }
}

/// The first row that `changes` touched in a dataset of `len_before` rows.
///
/// A node that updates incrementally recomputes from this row on, and keeps what it worked out
/// for the rows before it. Appends alone, or no changes, give `len_before`, because no existing
/// row changed. A reset gives `None`, and the node recomputes everything.
///
/// Each change leaves the rows before its own first row alone, so the earliest first row of any
/// change is where the dataset starts to differ.
#[must_use]
pub fn first_changed_row(len_before: usize, changes: &[Change]) -> Option<usize> {
    // The dataset's length after the changes so far.
    let mut len = len_before;
    // `len_before` until a change touches a row.
    let mut first = len_before;
    for change in changes {
        match change {
            Change::Reset(_) => return None,
            Change::Append(rows) => {
                first = first.min(len);
                len += rows.row_count();
            }
            Change::UpdateLast(_) => first = first.min(len.saturating_sub(1)),
            Change::Revise { rows, with } => {
                first = first.min(rows.start);
                len = len.saturating_sub(rows.len()) + with.row_count();
            }
        }
    }
    Some(first)
}

/// Where the rows an output sent end: the key of its last row, and how many rows at the end
/// have that key. Keys may repeat, so [`changes_from_row`] needs both to tell the rows that are
/// new from the rows that take the place of rows sent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SentEnd {
    key: EndKey,
    rows: usize,
}

/// A key value, of the key column's type.
#[derive(Clone, Copy, Debug, PartialEq)]
enum EndKey {
    F64(f64),
    I64(i64),
    Timestamp(Timestamp),
}

impl SentEnd {
    /// Where `dataset` ends. `None` if it has no key or no rows.
    #[must_use]
    pub fn of(dataset: &Dataset) -> Option<Self> {
        match &dataset.key()?.values {
            ColumnValues::F64(keys) => end_of(keys, EndKey::F64),
            ColumnValues::I64(keys) => end_of(keys, EndKey::I64),
            ColumnValues::Timestamp(keys) => Self::of_times(keys),
            // Keys are never of these types.
            ColumnValues::Str(_) | ColumnValues::Bool(_) => None,
        }
    }

    /// Where an output keyed by `times` ends. `None` if `times` is empty.
    #[must_use]
    pub fn of_times(times: &[Timestamp]) -> Option<Self> {
        end_of(times, EndKey::Timestamp)
    }

    /// How many of `rows`, which take the place of the last `replaced` rows sent, are new: the
    /// rows keyed after the last key sent, and the rows keyed at it beyond those sent with it.
    /// `None` if `rows` has no key of the same type.
    fn new_rows(self, rows: &Dataset, replaced: usize) -> Option<usize> {
        let sent_at_last = self.rows.min(replaced);
        Some(match (&rows.key()?.values, self.key) {
            (ColumnValues::F64(keys), EndKey::F64(last)) => new_rows(keys, last, sent_at_last),
            (ColumnValues::I64(keys), EndKey::I64(last)) => new_rows(keys, last, sent_at_last),
            (ColumnValues::Timestamp(keys), EndKey::Timestamp(last)) => {
                new_rows(keys, last, sent_at_last)
            }
            (
                ColumnValues::F64(_)
                | ColumnValues::I64(_)
                | ColumnValues::Timestamp(_)
                | ColumnValues::Str(_)
                | ColumnValues::Bool(_),
                _,
            ) => return None,
        })
    }
}

/// The end of a key column of `keys`, each made a key value with `key`.
fn end_of<T: Copy + PartialEq>(keys: &[T], key: fn(T) -> EndKey) -> Option<SentEnd> {
    let last = *keys.last()?;
    let rows = keys
        .iter()
        .rev()
        .take_while(|&&other| other == last)
        .count();
    Some(SentEnd {
        key: key(last),
        rows,
    })
}

/// How many of the sorted `keys` are after `last`, or at it beyond the first `sent_at_last`.
fn new_rows<T: Copy + PartialOrd>(keys: &[T], last: T, sent_at_last: usize) -> usize {
    let before = keys.partition_point(|&key| key < last);
    let through = keys.partition_point(|&key| key <= last);
    let after = keys.len().saturating_sub(through);
    after.saturating_add(through.saturating_sub(before).saturating_sub(sent_at_last))
}

/// The changes that bring an output of `sent` rows up to date, for a node that worked out its
/// rows again from row `first` on. `rows` are the output's rows from `first` to its end, and
/// `end` is where the rows sent ended, `None` if none were sent or the output has no key.
///
/// The rows that are new go out as an [`Append`](Change::Append) of their own, after the
/// change that replaces the others, because an alert and a live broker's order gate act only
/// on appends (DESIGN §6.3). One revise of the last row and a new one would hide the new bar
/// from them, as when a forming bar is finished and the next one starts in the same step.
///
/// A row is new if it comes after every row sent: by key, the rows keyed after `end`'s key,
/// and the rows keyed at it beyond as many as were sent at it from `first` on. Without a key,
/// the rows past the old end are new. All rows from `first == sent` on are new.
///
/// The rest replace rows `first..sent`: one row in the place of the last goes out as an
/// [`UpdateLast`](Change::UpdateLast), and anything else as a [`Revise`](Change::Revise). When
/// only the last row is replaced and no row takes its place, as when its key moves later, the
/// first new row takes its place as an update of the last row. A revise that removed it would
/// count as history and turn the rows after it into history too (ADR 0044).
#[must_use]
pub fn changes_from_row(
    first: usize,
    sent: usize,
    rows: Dataset,
    end: Option<SentEnd>,
) -> Vec<Change> {
    let count = rows.row_count();
    if first == sent {
        return if count == 0 {
            Vec::new()
        } else {
            vec![Change::Append(rows)]
        };
    }
    let replaced = sent.saturating_sub(first);
    let new = end
        .and_then(|end| end.new_rows(&rows, replaced))
        .unwrap_or_else(|| count.saturating_sub(replaced));
    let mut kept = count.saturating_sub(new);
    if kept == 0 && replaced == 1 {
        kept = count.min(1);
    }
    if kept == count {
        return vec![replacing(first, sent, rows)];
    }
    let (Some(head), Some(tail)) = (rows.copy_rows(0..kept), rows.copy_rows(kept..count)) else {
        // Both ranges are in bounds, so this doesn't happen, and one revise is right too.
        return vec![replacing(first, sent, rows)];
    };
    vec![replacing(first, sent, head), Change::Append(tail)]
}

/// The change that puts `with` in the place of rows `first..sent`.
fn replacing(first: usize, sent: usize, with: Dataset) -> Change {
    if first + 1 == sent && with.row_count() == 1 {
        Change::UpdateLast(with)
    } else {
        Change::Revise {
            rows: first..sent,
            with,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Change, SentEnd, changes_from_row, first_changed_row};
    use crate::column::{Column, ColumnValues, Timestamp};
    use crate::dataset::{Dataset, EditError};
    use alloc::vec;
    use alloc::vec::Vec;

    /// Bars keyed by `t`, one per `(t, close)` pair.
    fn bars(pairs: &[(i64, f64)]) -> Dataset {
        let times = pairs.iter().map(|&(t, _)| Timestamp(t)).collect();
        let closes = pairs.iter().map(|&(_, close)| close).collect();
        Dataset::new(
            vec![
                Column::new("t", ColumnValues::Timestamp(times)),
                Column::new("close", ColumnValues::F64(closes)),
            ],
            Some("t"),
        )
        .unwrap()
    }

    #[test]
    fn each_change_edits_the_dataset() {
        let other_columns = Dataset::new(
            vec![Column::new("open", ColumnValues::F64(vec![9.0]))],
            None,
        )
        .unwrap();
        let cases = [
            (Change::Reset(other_columns.clone()), other_columns),
            (
                Change::Append(bars(&[(3, 3.0)])),
                bars(&[(1, 1.0), (2, 2.0), (3, 3.0)]),
            ),
            (
                Change::UpdateLast(bars(&[(2, 5.0)])),
                bars(&[(1, 1.0), (2, 5.0)]),
            ),
            (
                Change::Revise {
                    rows: 0..1,
                    with: bars(&[(0, 7.0), (1, 8.0)]),
                },
                bars(&[(0, 7.0), (1, 8.0), (2, 2.0)]),
            ),
            (
                Change::Revise {
                    rows: 0..0,
                    with: bars(&[(-1, 6.0), (0, 7.0)]),
                },
                bars(&[(-1, 6.0), (0, 7.0), (1, 1.0), (2, 2.0)]),
            ),
        ];
        for (change, expected) in cases {
            let mut dataset = bars(&[(1, 1.0), (2, 2.0)]);
            change.apply(&mut dataset).unwrap();
            assert_eq!(dataset, expected, "{change:?}");
        }
    }

    #[test]
    fn only_empty_appends_and_revises_change_nothing() {
        let cases = [
            (Change::Append(bars(&[])), true),
            (Change::Append(bars(&[(3, 3.0)])), false),
            (
                Change::Revise {
                    rows: 1..1,
                    with: bars(&[]),
                },
                true,
            ),
            (
                Change::Revise {
                    rows: 1..2,
                    with: bars(&[]),
                },
                false,
            ),
            (
                Change::Revise {
                    rows: 1..1,
                    with: bars(&[(1, 1.0)]),
                },
                false,
            ),
            (Change::Reset(bars(&[])), false),
            (Change::UpdateLast(bars(&[(2, 2.0)])), false),
        ];
        for (change, expected) in cases {
            assert_eq!(change.changes_nothing(), expected, "{change:?}");
        }
    }

    #[test]
    fn a_change_that_does_not_fit_leaves_the_dataset_alone() {
        let cases = [
            (
                Change::Append(bars(&[(0, 3.0)])),
                EditError::KeyNotSorted { row: 2 },
            ),
            (
                Change::UpdateLast(bars(&[])),
                EditError::NotOneRow { found: 0 },
            ),
            (
                Change::Revise {
                    rows: 1..3,
                    with: bars(&[]),
                },
                EditError::RowsOutOfRange {
                    rows: 1..3,
                    row_count: 2,
                },
            ),
        ];
        for (change, error) in cases {
            let mut dataset = bars(&[(1, 1.0), (2, 2.0)]);
            assert_eq!(change.apply(&mut dataset), Err(error), "{change:?}");
            assert_eq!(
                dataset,
                bars(&[(1, 1.0), (2, 2.0)]),
                "{change:?}: unchanged"
            );
        }
    }

    #[test]
    fn first_changed_row_is_the_earliest_any_change_touches() {
        let one = bars(&[(1, 1.0)]);
        let cases = [
            ("no changes", vec![], Some(5)),
            ("an append", vec![Change::Append(one.clone())], Some(5)),
            (
                "an update of the last row",
                vec![Change::UpdateLast(one.clone())],
                Some(4),
            ),
            (
                "a revise",
                vec![Change::Revise {
                    rows: 2..3,
                    with: one.clone(),
                }],
                Some(2),
            ),
            (
                "two appends and an update",
                vec![
                    Change::Append(one.clone()),
                    Change::Append(one.clone()),
                    Change::UpdateLast(one.clone()),
                ],
                Some(5),
            ),
            (
                "a revise that removes rows, then an append",
                vec![
                    Change::Revise {
                        rows: 3..5,
                        with: bars(&[]),
                    },
                    Change::Append(one.clone()),
                ],
                Some(3),
            ),
            (
                "a revise that adds rows, then an update",
                vec![
                    Change::Revise {
                        rows: 5..5,
                        with: bars(&[(1, 1.0), (2, 2.0)]),
                    },
                    Change::UpdateLast(one.clone()),
                ],
                Some(5),
            ),
            (
                "a reset among other changes",
                vec![Change::Append(one.clone()), Change::Reset(one)],
                None,
            ),
        ];
        for (case, changes, expected) in cases {
            assert_eq!(first_changed_row(5, &changes), expected, "{case}");
        }
    }

    /// Where bars at `times` end.
    fn end(times: &[i64]) -> Option<SentEnd> {
        let pairs: Vec<(i64, f64)> = times.iter().map(|&t| (t, 0.0)).collect();
        SentEnd::of(&bars(&pairs))
    }

    fn check(
        cases: impl IntoIterator<
            Item = (
                &'static str,
                usize,
                usize,
                Dataset,
                Option<SentEnd>,
                Vec<Change>,
            ),
        >,
    ) {
        for (case, first, sent, rows, end, expected) in cases {
            assert_eq!(changes_from_row(first, sent, rows, end), expected, "{case}");
        }
    }

    #[test]
    fn changes_from_row_appends_the_new_rows_on_their_own() {
        let cases = [
            ("nothing", 2, 2, bars(&[]), end(&[1, 2]), vec![]),
            (
                "new rows",
                2,
                2,
                bars(&[(3, 3.0), (4, 4.0)]),
                end(&[1, 2]),
                vec![Change::Append(bars(&[(3, 3.0), (4, 4.0)]))],
            ),
            (
                "another row at the last key",
                2,
                2,
                bars(&[(2, 3.0)]),
                end(&[1, 2]),
                vec![Change::Append(bars(&[(2, 3.0)]))],
            ),
            (
                "a new last row and a new row",
                1,
                2,
                bars(&[(2, 5.0), (3, 3.0)]),
                end(&[1, 2]),
                vec![
                    Change::UpdateLast(bars(&[(2, 5.0)])),
                    Change::Append(bars(&[(3, 3.0)])),
                ],
            ),
        ];
        check(cases);
    }

    #[test]
    fn changes_from_row_tells_new_rows_by_their_key() {
        let cases = [
            (
                "a new last row and another at its key",
                1,
                2,
                bars(&[(2, 5.0), (2, 6.0)]),
                end(&[1, 2]),
                vec![
                    Change::UpdateLast(bars(&[(2, 5.0)])),
                    Change::Append(bars(&[(2, 6.0)])),
                ],
            ),
            (
                "rows at a repeated last key and one more",
                1,
                3,
                bars(&[(2, 4.0), (2, 5.0), (2, 6.0)]),
                end(&[1, 2, 2]),
                vec![
                    Change::Revise {
                        rows: 1..3,
                        with: bars(&[(2, 4.0), (2, 5.0)]),
                    },
                    Change::Append(bars(&[(2, 6.0)])),
                ],
            ),
            (
                "a removed middle row and new rows",
                1,
                3,
                bars(&[(3, 3.0), (4, 4.0), (5, 5.0)]),
                end(&[1, 2, 3]),
                vec![
                    Change::Revise {
                        rows: 1..3,
                        with: bars(&[(3, 3.0)]),
                    },
                    Change::Append(bars(&[(4, 4.0), (5, 5.0)])),
                ],
            ),
            (
                "an older row in front and a new row",
                0,
                3,
                bars(&[(0, 0.0), (1, 1.0), (2, 2.0), (3, 3.0), (4, 4.0)]),
                end(&[1, 2, 3]),
                vec![
                    Change::Revise {
                        rows: 0..3,
                        with: bars(&[(0, 0.0), (1, 1.0), (2, 2.0), (3, 3.0)]),
                    },
                    Change::Append(bars(&[(4, 4.0)])),
                ],
            ),
        ];
        check(cases);
    }

    #[test]
    fn changes_from_row_replaces_the_rows_that_are_not_new() {
        let cases = [
            (
                "a new last row",
                1,
                2,
                bars(&[(2, 5.0)]),
                end(&[1, 2]),
                vec![Change::UpdateLast(bars(&[(2, 5.0)]))],
            ),
            (
                "a removed last row",
                1,
                2,
                bars(&[]),
                end(&[1, 2]),
                vec![Change::Revise {
                    rows: 1..2,
                    with: bars(&[]),
                }],
            ),
            (
                "removed rows",
                1,
                3,
                bars(&[]),
                end(&[1, 2, 3]),
                vec![Change::Revise {
                    rows: 1..3,
                    with: bars(&[]),
                }],
            ),
            (
                "a row put in before the last",
                1,
                2,
                bars(&[(2, 2.0), (3, 3.0)]),
                end(&[1, 3]),
                vec![Change::Revise {
                    rows: 1..2,
                    with: bars(&[(2, 2.0), (3, 3.0)]),
                }],
            ),
        ];
        check(cases);
    }

    #[test]
    fn changes_from_row_updates_a_last_row_that_moved_later() {
        let cases = [
            (
                "a last row moved later",
                1,
                2,
                bars(&[(3, 2.0)]),
                end(&[1, 2]),
                vec![Change::UpdateLast(bars(&[(3, 2.0)]))],
            ),
            (
                "a last row moved later and a new row",
                1,
                2,
                bars(&[(3, 2.0), (4, 4.0)]),
                end(&[1, 2]),
                vec![
                    Change::UpdateLast(bars(&[(3, 2.0)])),
                    Change::Append(bars(&[(4, 4.0)])),
                ],
            ),
            (
                "two rows moved later",
                0,
                2,
                bars(&[(3, 1.0), (4, 2.0)]),
                end(&[1, 2]),
                vec![
                    Change::Revise {
                        rows: 0..2,
                        with: bars(&[]),
                    },
                    Change::Append(bars(&[(3, 1.0), (4, 2.0)])),
                ],
            ),
        ];
        check(cases);
    }

    #[test]
    fn without_a_key_of_its_type_the_rows_past_the_old_end_are_new() {
        let keyless = |values: &[f64]| {
            Dataset::new(
                vec![Column::new("close", ColumnValues::F64(values.to_vec()))],
                None,
            )
            .unwrap()
        };
        let by_count = vec![
            Change::UpdateLast(keyless(&[5.0])),
            Change::Append(keyless(&[6.0])),
        ];
        assert_eq!(
            changes_from_row(1, 2, keyless(&[5.0, 6.0]), None),
            by_count,
            "no key"
        );
        let integer_end = SentEnd::of(
            &Dataset::new(
                vec![Column::new("n", ColumnValues::I64(vec![1, 2]))],
                Some("n"),
            )
            .unwrap(),
        );
        assert_eq!(
            changes_from_row(0, 2, bars(&[(5, 1.0), (6, 2.0), (7, 3.0)]), integer_end),
            vec![
                Change::Revise {
                    rows: 0..2,
                    with: bars(&[(5, 1.0), (6, 2.0)]),
                },
                Change::Append(bars(&[(7, 3.0)])),
            ],
            "a key of another type"
        );
    }

    #[test]
    fn sent_end_counts_the_rows_at_the_last_key() {
        assert_eq!(end(&[]), None, "no rows");
        assert_eq!(end(&[1, 2, 2]), end(&[2, 2]), "two rows at 2");
        assert_ne!(end(&[1, 2, 2]), end(&[1, 2]), "two rows at 2, not one");
        assert_ne!(end(&[1, 2]), end(&[1, 3]), "other keys");
        let keyless = Dataset::new(
            vec![Column::new("close", ColumnValues::F64(vec![1.0]))],
            None,
        )
        .unwrap();
        assert_eq!(SentEnd::of(&keyless), None, "no key");
        let integers = |values: &[i32], floats: bool| {
            let values = if floats {
                ColumnValues::F64(values.iter().map(|&v| f64::from(v)).collect())
            } else {
                ColumnValues::I64(values.iter().map(|&v| i64::from(v)).collect())
            };
            SentEnd::of(&Dataset::new(vec![Column::new("k", values)], Some("k")).unwrap())
        };
        assert_ne!(integers(&[1, 1], false), integers(&[1], false), "i64 keys");
        assert_ne!(integers(&[1, 1], true), integers(&[1], true), "f64 keys");
        assert_ne!(integers(&[1], true), integers(&[1], false), "key types");
    }
}
