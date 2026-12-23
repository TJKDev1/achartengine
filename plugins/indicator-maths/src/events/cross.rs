//! One series crossing another.

use crate::Indicator;
use crate::number::finite;

/// Whether `a` crossed above `b`: `a > b` now and `a <= b` on the bar before (BUILTINS.md §10).
#[derive(Clone, Debug, Default)]
pub struct Crossover {
    /// The bar before.
    previous: CrossInput,
}

/// Whether `a` crossed below `b`: `a < b` now and `a >= b` on the bar before (BUILTINS.md §10).
#[derive(Clone, Debug, Default)]
pub struct Crossunder {
    /// The bar before.
    previous: CrossInput,
}

/// Whether `a` crossed `b` either way (BUILTINS.md §10).
#[derive(Clone, Debug, Default)]
pub struct Cross {
    /// The bar before.
    previous: CrossInput,
}

/// A bar's inputs to a [`Crossover`], [`Crossunder`] or [`Cross`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CrossInput {
    /// The series that crosses.
    pub a: Option<f64>,
    /// The series it crosses.
    pub b: Option<f64>,
}

impl CrossInput {
    /// Whether `a` crossed above `b` since `previous`.
    fn crossed_over(self, previous: Self) -> bool {
        match (self.values(), previous.values()) {
            (Some((a, b)), Some((previous_a, previous_b))) => a > b && previous_a <= previous_b,
            (None, _) | (_, None) => false,
        }
    }

    /// Whether `a` crossed below `b` since `previous`.
    fn crossed_under(self, previous: Self) -> bool {
        self.swapped().crossed_over(previous.swapped())
    }

    fn values(self) -> Option<(f64, f64)> {
        finite(self.a).zip(finite(self.b))
    }

    fn swapped(self) -> Self {
        Self {
            a: self.b,
            b: self.a,
        }
    }
}

impl Crossover {
    /// A comparison with no bar before.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl Crossunder {
    /// A comparison with no bar before.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl Cross {
    /// A comparison with no bar before.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl Indicator for Crossover {
    type Input = CrossInput;
    type Output = bool;

    fn peek(&self, input: CrossInput) -> bool {
        input.crossed_over(self.previous)
    }

    fn push(&mut self, input: CrossInput) -> bool {
        let crossed = self.peek(input);
        self.previous = input;
        crossed
    }
}

impl Indicator for Crossunder {
    type Input = CrossInput;
    type Output = bool;

    fn peek(&self, input: CrossInput) -> bool {
        input.crossed_under(self.previous)
    }

    fn push(&mut self, input: CrossInput) -> bool {
        let crossed = self.peek(input);
        self.previous = input;
        crossed
    }
}

impl Indicator for Cross {
    type Input = CrossInput;
    type Output = bool;

    fn peek(&self, input: CrossInput) -> bool {
        input.crossed_over(self.previous) || input.crossed_under(self.previous)
    }

    fn push(&mut self, input: CrossInput) -> bool {
        let crossed = self.peek(input);
        self.previous = input;
        crossed
    }
}
