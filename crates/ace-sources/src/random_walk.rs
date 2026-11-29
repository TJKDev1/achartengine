//! A source of made-up bars from the graph's seeded random numbers.

use ace_core::{Change, Context, Dataset, Input, Node, NodeError, Rng, Schema, Timestamp};
use alloc::format;
use alloc::vec;
use alloc::vec::Vec;

use crate::bars::{Bar, Bars, bars_schema};

/// A made-up price series: one new bar each time the node updates, at the step's time.
///
/// Each bar opens at the last close and closes up to `volatility` of its price away. Its high
/// and low reach up to half that again beyond the open and close, and its volume is 500 to
/// 1,500. Every number comes from [`Context::rng`], so a graph with the same seed gives the
/// same bars. The node isn't journaled: a replay runs it again, so the replaying host must
/// wake it in the same steps until the journal records wakes (#77).
///
/// The host [wakes](ace_core::Graph::wake) it for each new bar. Steps must move forward in
/// time; an update at or before the last bar's time fails. When it starts over, it sends every
/// bar so far as a reset.
#[derive(Clone, Debug)]
pub struct RandomWalk {
    volatility: f64,
    last_close: f64,
    history: Bars,
}

impl RandomWalk {
    /// A walk whose first bar opens at `start`.
    ///
    /// `None` unless `start` is positive and finite and `volatility` is at least 0 and below 1,
    /// which keeps every price positive.
    #[must_use]
    pub fn new(start: f64, volatility: f64) -> Option<Self> {
        let valid = start.is_finite() && start > 0.0 && (0.0..1.0).contains(&volatility);
        valid.then(|| Self {
            volatility,
            last_close: start,
            history: Bars::default(),
        })
    }

    fn next_bar(&self, time: Timestamp, rng: &mut Rng) -> Bar {
        let open = self.last_close;
        let close = open * (1.0 + self.volatility * (2.0 * rng.next_f64() - 1.0));
        let high = open.max(close) * (1.0 + self.volatility * rng.next_f64() / 2.0);
        let low = open.min(close) * (1.0 - self.volatility * rng.next_f64() / 2.0);
        let volume = 500.0 + 1000.0 * rng.next_f64();
        Bar {
            time,
            open,
            high,
            low,
            close,
            volume,
        }
    }
}

impl Node for RandomWalk {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let now = context.now();
        if let Some(last) = self.history.last_time().filter(|&last| now <= last) {
            return Err(NodeError {
                message: format!(
                    "a new bar needs a time after the last one ({}), got {}",
                    last.0, now.0
                ),
            });
        }
        let bar = self.next_bar(now, context.rng());
        self.history.push(bar);
        self.last_close = bar.close;
        let change = if context.starting_over() {
            Change::Reset(to_dataset(&self.history)?)
        } else {
            let mut new_bar = Bars::default();
            new_bar.push(bar);
            Change::Append(to_dataset(&new_bar)?)
        };
        Ok(vec![vec![change]])
    }
}

/// Can't fail in practice: `update` only adds bars later than the last.
fn to_dataset(bars: &Bars) -> Result<Dataset, NodeError> {
    bars.to_dataset().map_err(|error| NodeError {
        message: format!("the bars aren't a dataset: {error}"),
    })
}

#[cfg(test)]
#[expect(clippy::float_cmp, reason = "a bar opens at exactly the last close")]
mod tests;
