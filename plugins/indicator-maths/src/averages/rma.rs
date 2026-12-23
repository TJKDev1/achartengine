//! Wilder's moving average.

use crate::number::finite;
use crate::{Indicator, LengthError, length};

/// Wilder's moving average (BUILTINS.md §6).
///
/// A running kernel. Its first average is the mean of the first `length` values, missing ones
/// left out, and each one after is `alpha * value + (1 - alpha) * previous`, with
/// `alpha = 1 / length`.
#[derive(Clone, Debug)]
pub struct Rma {
    length: u32,
    alpha: f64,
    state: State,
}

#[derive(Clone, Copy, Debug)]
enum State {
    /// Adding up the values of the first average.
    Starting { count: u32, sum: f64 },
    /// Carrying on from the last average.
    Running(f64),
}

impl State {
    fn is_finite(self) -> bool {
        match self {
            Self::Starting { sum: number, .. } | Self::Running(number) => number.is_finite(),
        }
    }

    fn average(self) -> Option<f64> {
        match self {
            Self::Starting { .. } => None,
            Self::Running(average) => Some(average),
        }
    }
}

impl Rma {
    /// The average with `alpha = 1 / length`.
    ///
    /// # Errors
    ///
    /// If `length` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(length: u32) -> Result<Self, LengthError> {
        let length = length::check(length)?;
        Ok(Self {
            length,
            alpha: 1.0 / f64::from(length),
            state: State::Starting { count: 0, sum: 0.0 },
        })
    }

    /// The state after a bar with `input`, or `None` if the bar leaves it as it was.
    fn after(&self, input: Option<f64>) -> Option<State> {
        let value = finite(input)?;
        let state = match self.state {
            State::Starting { count, sum } => {
                let (count, sum) = (count + 1, sum + value);
                if count < self.length {
                    State::Starting { count, sum }
                } else {
                    State::Running(sum / f64::from(self.length))
                }
            }
            State::Running(previous) => {
                State::Running(self.alpha * value + (1.0 - self.alpha) * previous)
            }
        };
        state.is_finite().then_some(state)
    }
}

impl Indicator for Rma {
    type Input = Option<f64>;
    type Output = Option<f64>;

    fn peek(&self, input: Option<f64>) -> Option<f64> {
        self.after(input)?.average()
    }

    fn push(&mut self, input: Option<f64>) -> Option<f64> {
        self.state = self.after(input)?;
        self.state.average()
    }
}
