//! The kinds the lite build compiles in, and the factory that hands them to `achart-web`
//! (ADR 0068): SMA and EMA nodes, and candles, line, area, baseline and histogram series.

use achart_core::settings::{StaticField, StaticGroup, StaticSettingsSchema};
use achart_core::{ColumnType, Node, NodeDescription, NodeError, NodeFactory, NodeId, Settings};
use achart_indicators::{Ema, Sma};
use achart_market_series::Candles;
use achart_series::{Area, Baseline, Histogram, Line, Series};
use achart_web::{NativeSeries, SeriesInstance, SeriesKinds, decode_settings};

/// The SMA's node kind, the SMA plugin's id.
pub(crate) const SMA: &str = "achart.sma";
/// The EMA's node kind, the EMA plugin's id.
pub(crate) const EMA: &str = "achart.ema";

/// The settings version of the SMA and EMA, which their plugins' schemas give too (ADR 0062).
const SETTINGS_VERSION: u32 = 1;

/// The settings of an SMA or an EMA, as `plugins/sma` and `plugins/ema` declare them, so a page's
/// settings reach the native node as they would reach the plugin (ADR 0068).
const AVERAGE_SETTINGS: StaticSettingsSchema = StaticSettingsSchema {
    groups: &[StaticGroup {
        label: "Inputs",
        fields: &[
            StaticField::column("column", "Source", "close", &[ColumnType::F64]),
            StaticField::int("period", "Period", 20, 1..=u32::MAX as i64, 1),
        ],
    }],
};

/// Builds the package's nodes and starts its series for `achart-web`'s session.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Kinds;

/// The settings `kind`, a node or series kind the package builds, takes, or `None` if the
/// package has no such kind.
pub(crate) fn settings_of(kind: &str) -> Option<StaticSettingsSchema> {
    match kind {
        SMA | EMA => Some(AVERAGE_SETTINGS),
        _ => series(kind).map(|series| series.settings()),
    }
}

impl NodeFactory for Kinds {
    fn build(
        &mut self,
        _node: NodeId,
        description: &NodeDescription,
    ) -> Result<Box<dyn Node>, NodeError> {
        let settings =
            decode_settings(&description.settings).map_err(|message| NodeError { message })?;
        let node: Box<dyn Node> = match description.kind.as_str() {
            SMA => Box::new(average(&settings, Sma::new)?),
            EMA => Box::new(average(&settings, Ema::new)?),
            other => {
                return Err(NodeError {
                    message: format!("the package builds no node of kind `{other}`"),
                });
            }
        };
        Ok(node)
    }

    fn settings_version(&self, kind: &str) -> Option<u32> {
        matches!(kind, SMA | EMA).then_some(SETTINGS_VERSION)
    }
}

impl SeriesKinds for Kinds {
    fn start(&mut self, kind: &str) -> Option<Result<Box<dyn SeriesInstance>, String>> {
        let series = series(kind)?;
        Some(Ok(Box::new(NativeSeries::new(series, decode_settings))))
    }
}

/// A series of `kind`, or `None` if the package has no such kind.
fn series(kind: &str) -> Option<Box<dyn Series>> {
    let series: Box<dyn Series> = match kind {
        "chart.candles" => Box::new(Candles),
        "chart.line" => Box::new(Line),
        "chart.area" => Box::new(Area),
        "chart.baseline" => Box::new(Baseline),
        "chart.histogram" => Box::new(Histogram),
        _ => return None,
    };
    Some(series)
}

/// The SMA or EMA that `new` builds from `settings`, read as its plugin reads them.
fn average<T>(settings: &Settings, new: fn(String, u32) -> Option<T>) -> Result<T, NodeError> {
    let refused = |message: String| NodeError { message };
    let column = settings.str("column").map_err(|e| refused(e.to_string()))?;
    let period = settings.int("period").map_err(|e| refused(e.to_string()))?;
    // `new` refuses 0, so a period outside `u32` becomes 0 and gets the same error, as in the
    // plugins.
    let period = u32::try_from(period).unwrap_or(0);
    new(column.to_owned(), period)
        .ok_or_else(|| refused("the period must be from 1 to u32::MAX".into()))
}

#[cfg(test)]
mod tests;
