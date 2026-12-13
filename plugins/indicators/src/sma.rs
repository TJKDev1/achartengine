//! The simple moving average, written in the [`Recompute`] style.

use achart_core::{Context, Dataset, NodeError, Recompute, Schema};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::line::{input_schema, output, output_schema, time_and_values};

/// Simple moving average of one column: the mean of its last `period` values.
///
/// The input needs a time key and the `f64` column the average was created with. The output
/// has `time` and `sma`, keyed by `time`, where `time` is the time of the window's last row.
/// The first value is for the `period`-th input row, so the output has `period - 1` fewer rows
/// than the input, and is empty while the input has fewer than `period` rows. The `sma` column
/// has the metadata of the input column's [`derived`](achart_core::ColumnMeta::derived) values.
///
/// A window with a missing row has no average, so its output row is missing. The `period` rows
/// from a missing row on are missing, and the average starts again once a window is whole.
/// Averaging the rows that have values instead would give a mean of fewer than `period` rows
/// under the same name.
///
/// It works out every average again on each update. Wrap it in a
/// [`Recomputed`](achart_core::Recomputed) to add it to a graph, which then sends only the
/// averages that changed.
///
/// ```
/// use achart_core::{Graph, NodeDescription, Recomputed};
/// use achart_indicators::Sma;
///
/// let mut graph = Graph::new();
/// let sma = Recomputed::new(Sma::new("close", 20).unwrap());
/// // A host describes its nodes, so a replay or an undo can build them again.
/// let description = NodeDescription {
///     kind: "sma".to_owned(),
///     settings: Vec::new(),
///     settings_version: 1,
/// };
/// graph.add_node(Box::new(sma), description);
/// ```
#[derive(Clone, Debug)]
pub struct Sma {
    column: String,
    period: usize,
    /// `period` as a float, to divide each window's sum by.
    divisor: f64,
}

impl Sma {
    /// The average of the last `period` values of `column`.
    ///
    /// `None` if `period` is 0.
    #[must_use]
    pub fn new(column: impl Into<String>, period: u32) -> Option<Self> {
        if period == 0 {
            return None;
        }
        Some(Self {
            column: column.into(),
            period: usize::try_from(period).ok()?,
            divisor: f64::from(period),
        })
    }
}

impl Recompute for Sma {
    fn inputs(&self) -> Vec<Schema> {
        vec![input_schema(&self.column)]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![output_schema("sma")]
    }

    fn recompute(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[&Dataset],
    ) -> Result<Vec<Dataset>, NodeError> {
        let [input] = inputs else {
            return Err(NodeError {
                message: format!("an SMA has one input, got {}", inputs.len()),
            });
        };
        let (times, values) = time_and_values(input, &self.column)?;
        let meta = values.meta().derived();
        // Summing each window afresh costs `period` additions per row. A running sum would cost
        // two, but its rounding errors would build up over a long series.
        let values: Vec<Option<f64>> = (0..values.len()).map(|row| values.get(row)).collect();
        // Summing `Option`s gives `None` if any of them is `None`.
        let averages: Vec<Option<f64>> = values
            .windows(self.period)
            .map(|window| Some(window.iter().copied().sum::<Option<f64>>()? / self.divisor))
            .collect();
        let window_ends = times.get(self.period - 1..).unwrap_or_default();
        Ok(vec![output("sma", window_ends, &averages, meta)?])
    }
}

#[cfg(test)]
mod tests;
