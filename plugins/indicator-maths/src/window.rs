//! The last values of a series, which window kernels read.

use alloc::boxed::Box;
use alloc::vec;

use crate::number::{finite, max, min};

/// The last `length` values pushed, in a ring reserved in full from the start.
///
/// A window kernel has a result only while its window is whole: full, and with no value missing.
/// So the window checks each value once, as it comes in, and hands out plain numbers.
#[derive(Clone, Debug)]
pub(crate) struct Window {
    /// The values, with 0 for a missing one and in a slot no value has reached. Those are never
    /// read, since the window isn't whole then.
    values: Box<[f64]>,
    /// The slot of the oldest value, which the next push overwrites.
    oldest: usize,
    /// How many values came since the last missing one, or since the start.
    since_missing: usize,
}

/// The values of a whole window, oldest first: `older`, then `newer`, then `newest`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Values<'a> {
    older: &'a [f64],
    newer: &'a [f64],
    newest: f64,
}

impl Window {
    /// An empty window of `length` slots, at least 1.
    pub(crate) fn new(length: u32) -> Self {
        Self {
            values: vec![0.0; length as usize].into_boxed_slice(),
            oldest: 0,
            since_missing: 0,
        }
    }

    /// The values the window would hold after a push of `newest`, or `None` if it wouldn't be
    /// whole.
    pub(crate) fn after_push(&self, newest: Option<f64>) -> Option<Values<'_>> {
        let newest = finite(newest)?;
        if self.since_missing.saturating_add(1) < self.values.len() {
            return None;
        }
        // The ring runs from `oldest` to its end, then from its start. The first slot is the one a
        // push overwrites, so skip it.
        let (newer, older) = self.values.split_at_checked(self.oldest)?;
        let (_, older) = older.split_first()?;
        Some(Values {
            older,
            newer,
            newest,
        })
    }

    /// Drops the oldest value and takes `newest`.
    pub(crate) fn push(&mut self, newest: Option<f64>) {
        let newest = finite(newest);
        self.since_missing = match newest {
            Some(_) => self.since_missing.saturating_add(1),
            None => 0,
        };
        if let Some(slot) = self.values.get_mut(self.oldest) {
            *slot = newest.unwrap_or(0.0);
        }
        self.oldest += 1;
        if self.oldest == self.values.len() {
            self.oldest = 0;
        }
    }
}

impl Values<'_> {
    /// The sum, added from the oldest value to the newest, or `None` if it is too large for an
    /// `f64`.
    ///
    /// Window kernels sum afresh on each bar. A running sum costs one addition and one subtraction
    /// instead, but its rounding errors build up, so a value would depend on where the data
    /// started and not only on the window.
    pub(crate) fn sum(self) -> Option<f64> {
        self.sum_of(|value| value)
    }

    /// The sum of what `term` gives for each value, added in the same order, or `None` if it is too
    /// large for an `f64`.
    pub(crate) fn sum_of(self, term: impl Fn(f64) -> f64) -> Option<f64> {
        let mut sum = 0.0;
        self.for_each(|value| sum += term(value));
        finite(Some(sum))
    }

    /// `(mean, centre)`: the rounded mean, and that mean clamped to the smallest and largest value.
    /// `length` is how many values there are.
    ///
    /// The rounded mean of equal values can differ from them slightly. The clamped one can't, so
    /// distances from `centre` are exactly 0 in a flat window.
    pub(crate) fn mean_and_centre(self, length: f64) -> (f64, f64) {
        let mut sum = 0.0;
        let mut smallest = f64::INFINITY;
        let mut largest = f64::NEG_INFINITY;
        self.for_each(|value| {
            sum += value;
            smallest = min(smallest, value);
            largest = max(largest, value);
        });
        let mean = sum / length;
        (mean, min(max(mean, smallest), largest))
    }

    /// The largest value, the oldest of equal ones.
    pub(crate) fn largest(self) -> f64 {
        let mut largest = f64::NEG_INFINITY;
        self.for_each(|value| largest = max(largest, value));
        largest
    }

    /// The smallest value, the oldest of equal ones.
    pub(crate) fn smallest(self) -> f64 {
        let mut smallest = f64::INFINITY;
        self.for_each(|value| smallest = min(smallest, value));
        smallest
    }

    /// The oldest and the newest value, which are the same one in a window of length 1.
    pub(crate) fn oldest_and_newest(self) -> (f64, f64) {
        let oldest = self.older.first().or(self.newer.first());
        (oldest.copied().unwrap_or(self.newest), self.newest)
    }

    /// The value after the first `index`, counted from the oldest.
    pub(crate) fn get(self, index: usize) -> Option<f64> {
        let values = self.older.iter().chain(self.newer).chain([&self.newest]);
        values.copied().nth(index)
    }

    /// Whether `test` holds for every value, asked from the oldest on until one fails.
    pub(crate) fn all(self, mut test: impl FnMut(f64) -> bool) -> bool {
        self.all_before_newest(&mut test) && test(self.newest)
    }

    /// Like [`all`](Self::all), but leaves out the newest value.
    pub(crate) fn all_before_newest(self, mut test: impl FnMut(f64) -> bool) -> bool {
        self.older.iter().all(|&value| test(value)) && self.newer.iter().all(|&value| test(value))
    }

    /// Calls `visit` with each value, from the oldest to the newest.
    pub(crate) fn for_each(self, mut visit: impl FnMut(f64)) {
        // Two plain loops, because an iterator chained over both parts costs a plugin several
        // times the fuel for each value.
        for &value in self.older {
            visit(value);
        }
        for &value in self.newer {
            visit(value);
        }
        visit(self.newest);
    }
}

#[cfg(test)]
mod tests {
    use super::{Values, Window};
    use alloc::vec::Vec;

    fn list(values: Values<'_>) -> Vec<f64> {
        let mut list = [values.older, values.newer].concat();
        list.push(values.newest);
        list
    }

    /// The window over 3 values after each push of `values`, or `None` while it isn't whole.
    fn windows_over_3(values: &[Option<f64>]) -> Vec<Option<Vec<f64>>> {
        let mut window = Window::new(3);
        values
            .iter()
            .map(|&value| {
                let window_at_bar = window.after_push(value).map(list);
                window.push(value);
                window_at_bar
            })
            .collect()
    }

    #[test]
    fn a_window_holds_the_last_values_oldest_first() {
        assert_eq!(
            windows_over_3(&[1.0, 2.0, 3.0, 4.0, 5.0].map(Some)),
            [
                None,
                None,
                Some([1.0, 2.0, 3.0].to_vec()),
                Some([2.0, 3.0, 4.0].to_vec()),
                Some([3.0, 4.0, 5.0].to_vec()),
            ],
            "the window at each bar"
        );
    }

    #[test]
    fn a_window_is_whole_once_a_missing_value_has_left_it() {
        for missing in [None, Some(f64::NAN), Some(f64::INFINITY)] {
            assert_eq!(
                windows_over_3(&[
                    Some(1.0),
                    Some(2.0),
                    Some(3.0),
                    missing,
                    Some(5.0),
                    Some(6.0),
                    Some(7.0),
                ]),
                [
                    None,
                    None,
                    Some([1.0, 2.0, 3.0].to_vec()),
                    None,
                    None,
                    None,
                    Some([5.0, 6.0, 7.0].to_vec()),
                ],
                "with {missing:?} as the fourth value"
            );
        }
    }

    #[test]
    fn a_sum_needs_room_for_the_total() {
        let sum_of = |values: [f64; 2]| {
            let mut window = Window::new(2);
            window.push(Some(values[0]));
            window.after_push(Some(values[1])).unwrap().sum()
        };
        assert_eq!(sum_of([1.0, 2.5]), Some(3.5), "two values");
        assert_eq!(sum_of([f64::MAX; 2]), None, "past the largest number");
    }
}
