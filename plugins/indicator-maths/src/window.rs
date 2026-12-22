//! The last values of a series, which window kernels read.

use alloc::boxed::Box;
use alloc::vec;
use core::iter;

use crate::number::finite;

/// The last `length` values pushed, in a ring reserved in full from the start.
///
/// Slots no value has reached yet hold `None`, so a window that isn't full reads as one with
/// missing values, and a kernel needs no count of the bars it has seen.
#[derive(Clone, Debug)]
pub(crate) struct Window {
    values: Box<[Option<f64>]>,
    /// The slot of the oldest value, which the next push overwrites.
    oldest: usize,
}

impl Window {
    /// An empty window of `length` slots, at least 1.
    pub(crate) fn new(length: u32) -> Self {
        Self {
            values: vec![None; length as usize].into_boxed_slice(),
            oldest: 0,
        }
    }

    /// The values the window would hold after a push of `newest`, oldest first.
    pub(crate) fn after_push(&self, newest: Option<f64>) -> impl Iterator<Item = Option<f64>> {
        // The ring runs from `oldest` to its end, then from its start. The first slot is the one a
        // push overwrites, so skip it.
        let (newer, older) = self
            .values
            .split_at_checked(self.oldest)
            .unwrap_or_default();
        older
            .iter()
            .skip(1)
            .chain(newer)
            .copied()
            .chain(iter::once(finite(newest)))
    }

    /// Drops the oldest value and takes `newest`.
    pub(crate) fn push(&mut self, newest: Option<f64>) {
        if let Some(slot) = self.values.get_mut(self.oldest) {
            *slot = finite(newest);
        }
        self.oldest += 1;
        if self.oldest == self.values.len() {
            self.oldest = 0;
        }
    }
}

/// The sum of `values`, added in order, or `None` if one is missing or the sum is too large for an
/// `f64`.
///
/// Window kernels sum afresh on each bar. A running sum costs one addition and one subtraction
/// instead, but its rounding errors build up, so a value would depend on where the data started
/// and not only on the window.
pub(crate) fn sum(values: impl IntoIterator<Item = Option<f64>>) -> Option<f64> {
    finite(
        values
            .into_iter()
            .try_fold(0.0, |sum, value| Some(sum + value?)),
    )
}

#[cfg(test)]
mod tests {
    use super::{Window, sum};
    use alloc::vec::Vec;

    #[test]
    fn a_window_holds_the_last_values_oldest_first() {
        let mut window = Window::new(3);
        let mut windows = Vec::new();
        for value in 1..=5 {
            let value = Some(f64::from(value));
            let window_at_bar: Vec<_> = window.after_push(value).collect();
            window.push(value);
            windows.push(window_at_bar);
        }
        assert_eq!(
            windows,
            [
                [None, None, Some(1.0)],
                [None, Some(1.0), Some(2.0)],
                [Some(1.0), Some(2.0), Some(3.0)],
                [Some(2.0), Some(3.0), Some(4.0)],
                [Some(3.0), Some(4.0), Some(5.0)],
            ],
            "the window at each bar"
        );
    }

    #[test]
    fn a_nan_is_held_as_missing() {
        let mut window = Window::new(2);
        let with_nan: Vec<_> = window.after_push(Some(f64::NAN)).collect();
        assert_eq!(with_nan, [None, None], "as the newest value");
        window.push(Some(f64::NAN));
        let after: Vec<_> = window.after_push(Some(1.0)).collect();
        assert_eq!(after, [None, Some(1.0)], "after a push");
    }

    #[test]
    fn a_sum_needs_every_value_and_room_for_the_total() {
        assert_eq!(sum([Some(1.0), Some(2.5)]), Some(3.5), "two values");
        assert_eq!(sum([Some(1.0), None]), None, "a missing one");
        assert_eq!(sum([Some(f64::MAX); 2]), None, "past the largest number");
    }
}
