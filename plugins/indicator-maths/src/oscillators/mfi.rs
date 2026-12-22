//! The money flow index.

use crate::number::finite;
use crate::window::Window;
use crate::{Bar, Indicator, LengthError, length};

/// Money flow index, from 0 to 100: the volume traded at rising prices against that at falling
/// ones over the last `length` bars (BUILTINS.md §7).
///
/// A window kernel over a bar's `high`, `low`, `close` and `volume`. A bar's money flow is its
/// typical price `(high + low + close) / 3` times its volume, and counts as rising or falling
/// against the typical price of the bar just before. The first bar and a bar after a gap have none
/// to compare with, so their flow is missing. The index is 100 when no flow is falling, and 50 when
/// there is no flow at all. It holds `2 * length` values and reads each once.
#[derive(Clone, Debug)]
pub struct Mfi {
    /// The typical price of the bar just before.
    previous: Option<f64>,
    /// Each bar's flow if its price rose, else 0.
    rising: Window,
    /// Each bar's flow if its price fell, else 0.
    falling: Window,
}

/// A bar's money flow, split by the way its price went.
#[derive(Clone, Copy, Debug)]
struct Flow {
    rising: f64,
    falling: f64,
}

impl Mfi {
    /// The index over the last `length` bars.
    ///
    /// # Errors
    ///
    /// If `length` isn't from 1 to [`MAX_LENGTH`](crate::MAX_LENGTH).
    pub fn new(length: u32) -> Result<Self, LengthError> {
        let length = length::check(length)?;
        Ok(Self {
            previous: None,
            rising: Window::new(length),
            falling: Window::new(length),
        })
    }

    /// `bar`'s money flow, or `None` if a price or the volume it needs is missing.
    fn flow(&self, bar: Bar) -> Option<Flow> {
        let previous = self.previous?;
        let price = typical_price(bar)?;
        let flow = price * bar.volume?;
        Some(Flow {
            rising: if price > previous { flow } else { 0.0 },
            falling: if price < previous { flow } else { 0.0 },
        })
    }
}

impl Indicator for Mfi {
    type Input = Bar;
    type Output = Option<f64>;

    fn peek(&self, input: Bar) -> Option<f64> {
        let flow = self.flow(input)?;
        let rising = self.rising.after_push(Some(flow.rising))?.sum()?;
        let falling = self.falling.after_push(Some(flow.falling))?.sum()?;
        if falling == 0.0 {
            return Some(if rising == 0.0 { 50.0 } else { 100.0 });
        }
        finite(Some(100.0 - 100.0 / (1.0 + rising / falling)))
    }

    fn push(&mut self, input: Bar) -> Option<f64> {
        let index = self.peek(input);
        let flow = self.flow(input);
        self.rising.push(flow.map(|flow| flow.rising));
        self.falling.push(flow.map(|flow| flow.falling));
        self.previous = typical_price(input);
        index
    }
}

/// `(high + low + close) / 3`.
fn typical_price(bar: Bar) -> Option<f64> {
    finite(Some((bar.high? + bar.low? + bar.close?) / 3.0))
}
