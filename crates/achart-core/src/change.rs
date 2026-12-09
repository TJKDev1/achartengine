//! The four messages of the update protocol (DESIGN §6.3), which nodes send each other through
//! the graph.

use alloc::borrow::ToOwned;
use core::ops::Range;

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

#[cfg(test)]
mod tests {
    use super::{Change, first_changed_row};
    use crate::column::{Column, ColumnValues, Timestamp};
    use crate::dataset::{Dataset, EditError};
    use alloc::vec;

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
}
