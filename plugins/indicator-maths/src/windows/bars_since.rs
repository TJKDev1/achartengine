//! Bars since a condition was true.

use crate::Indicator;

/// Bars since the condition was last `true` (BUILTINS.md §9). It is 0 on a bar where the condition
/// holds, and `None` before the first such bar.
///
/// A running kernel.
#[derive(Clone, Debug, Default)]
pub struct BarsSince {
    /// The count at the last bar.
    count: Option<f64>,
}

impl BarsSince {
    /// A count for a condition that hasn't been true yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl Indicator for BarsSince {
    type Input = bool;
    type Output = Option<f64>;

    fn peek(&self, input: bool) -> Option<f64> {
        if input {
            Some(0.0)
        } else {
            self.count.map(|count| count + 1.0)
        }
    }

    fn push(&mut self, input: bool) -> Option<f64> {
        self.count = self.peek(input);
        self.count
    }
}
