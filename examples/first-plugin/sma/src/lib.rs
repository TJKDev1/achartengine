//! A simple moving average as an AChartEngine plugin.

use achart_sdk::Settings;
use achart_sdk::core::{
    Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, DatasetError, NodeError,
    Recompute, Recomputed, Schema, Timestamp, Validity,
};
use achart_sdk::settings_schema::{Field, Group, SettingsSchema};

/// The settings the plugin takes: the column to average and the period.
const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
    "Inputs",
    &[
        Field::column("column", "Source", "close", &[ColumnType::F64]),
        Field::int("period", "Period", 20, 1..=500, 1)
            .primary()
            .with_unit("bars"),
    ],
)]);

achart_sdk::compute_plugin!(moving_average, id = "example.sma", settings = SETTINGS);

/// Builds the plugin's node from its settings. An error refuses the settings.
fn moving_average(settings: &Settings) -> Result<Recomputed<MovingAverage>, String> {
    let column = settings.str("column")?.to_owned();
    // The host checks `period` against `SETTINGS`, but don't rely on it: `windows(0)` panics.
    let period = u16::try_from(settings.int("period")?)
        .ok()
        .filter(|period| (1..=500).contains(period))
        .ok_or("the period must be from 1 to 500")?;
    Ok(Recomputed::new(MovingAverage { column, period }))
}

/// The mean of the last `period` values of `column`, at the time of each window's last row.
#[derive(Debug)]
struct MovingAverage {
    column: String,
    period: u16,
}

impl Recompute for MovingAverage {
    fn inputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: vec![ColumnSpec::new(self.column.as_str(), ColumnType::F64)],
            key: Some(ColumnType::Timestamp),
            tags: vec![],
        }]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: vec![
                ColumnSpec::new("time", ColumnType::Timestamp),
                ColumnSpec::new("sma", ColumnType::F64),
            ],
            key: Some(ColumnType::Timestamp),
            tags: vec![],
        }]
    }

    fn recompute(
        &mut self,
        _context: &mut Context<'_>,
        inputs: &[&Dataset],
    ) -> Result<Vec<Dataset>, NodeError> {
        let (times, values) = inputs
            .first()
            .and_then(|input| times_and_values(input, &self.column))
            .ok_or_else(|| NodeError {
                message: format!(
                    "the input has no time key or no f64 column `{}`",
                    self.column
                ),
            })?;
        let window = usize::from(self.period);
        let divisor = f64::from(self.period);
        // Summing `Option`s gives `None` if any is `None`, so a window with a gap has no average.
        let averages: Vec<Option<f64>> = values
            .windows(window)
            .map(|window| {
                window
                    .iter()
                    .copied()
                    .sum::<Option<f64>>()
                    .map(|sum| sum / divisor)
            })
            .collect();
        // `moving_average` refuses a period of 0, so `window - 1` can't underflow.
        let window_ends = times.get(window - 1..).unwrap_or_default();
        let dataset = averages_dataset(window_ends, &averages).map_err(|error| NodeError {
            message: error.to_string(),
        })?;
        Ok(vec![dataset])
    }
}

/// The time key of `input`, and the values of its `column`, with `None` for a missing value.
fn times_and_values<'a>(
    input: &'a Dataset,
    column: &str,
) -> Option<(&'a [Timestamp], Vec<Option<f64>>)> {
    let ColumnValues::Timestamp(times) = &input.key()?.values else {
        return None;
    };
    let column = input.column(column)?;
    let ColumnValues::F64(values) = &column.values else {
        return None;
    };
    let values = values
        .iter()
        .enumerate()
        .map(|(row, &value)| column.is_valid(row).then_some(value))
        .collect();
    Some((times, values))
}

/// The output dataset: `time` and `sma`, keyed by `time`. A missing average stores 0, which
/// the column marks as missing.
fn averages_dataset(
    times: &[Timestamp],
    averages: &[Option<f64>],
) -> Result<Dataset, DatasetError> {
    let values = averages.iter().map(|average| average.unwrap_or(0.0));
    let validity = Validity::from_bools(averages.iter().map(Option::is_some));
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times.to_vec())),
            Column::with_validity("sma", ColumnValues::F64(values.collect()), validity),
        ],
        Some("time"),
    )
}

#[cfg(test)]
mod tests;
