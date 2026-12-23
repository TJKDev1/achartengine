//! Ichimoku.

use crate::number::finite;
use crate::{Bar, Donchian, Indicator, LengthError};

/// Ichimoku: the middles of the price range over three lengths (BUILTINS.md §8).
///
/// A window kernel over a bar's `high`, `low` and `close`. The values are those of the bar itself.
/// Drawing the spans ahead and `lagging` back is left to the chart. It holds
/// `2 * (conversion + base + span_b)` values and reads each once.
#[derive(Clone, Debug)]
pub struct Ichimoku {
    conversion: Donchian,
    base: Donchian,
    span_b: Donchian,
}

/// What an [`Ichimoku`] gives for a bar.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct IchimokuOutput {
    /// The middle of the highest high and lowest low over `conversion` bars.
    pub conversion: Option<f64>,
    /// The same over `base` bars.
    pub base: Option<f64>,
    /// The middle of `conversion` and `base`.
    pub span_a: Option<f64>,
    /// The middle of the highest high and lowest low over `span_b` bars.
    pub span_b: Option<f64>,
    /// The close.
    pub lagging: Option<f64>,
}

impl Ichimoku {
    /// The lines over `conversion`, `base` and `span_b` bars.
    ///
    /// # Errors
    ///
    /// If a length isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(conversion: u32, base: u32, span_b: u32) -> Result<Self, LengthError> {
        Ok(Self {
            conversion: Donchian::new(conversion)?,
            base: Donchian::new(base)?,
            span_b: Donchian::new(span_b)?,
        })
    }
}

impl IchimokuOutput {
    fn new(
        conversion: Option<f64>,
        base: Option<f64>,
        span_b: Option<f64>,
        close: Option<f64>,
    ) -> Self {
        Self {
            conversion,
            base,
            span_a: conversion.zip(base).map(|(a, b)| f64::midpoint(a, b)),
            span_b,
            lagging: finite(close),
        }
    }
}

impl Indicator for Ichimoku {
    type Input = Bar;
    type Output = IchimokuOutput;

    fn peek(&self, input: Bar) -> IchimokuOutput {
        IchimokuOutput::new(
            self.conversion.peek(input).mid,
            self.base.peek(input).mid,
            self.span_b.peek(input).mid,
            input.close,
        )
    }

    fn push(&mut self, input: Bar) -> IchimokuOutput {
        IchimokuOutput::new(
            self.conversion.push(input).mid,
            self.base.push(input).mid,
            self.span_b.push(input).mid,
            input.close,
        )
    }
}
