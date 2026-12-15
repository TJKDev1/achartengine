//! The kinds the lite build compiles in, and the factory that hands them to `achart-web`
//! (ADR 0068): SMA and EMA nodes, and candles, line, area, baseline and histogram series.
//!
//! Each kind's settings schema is the one its crate declares, `Sma::SETTINGS` or
//! `Candles::SETTINGS`, which the SMA and EMA plugins and the series plugins declare too, so a
//! page's settings are checked as a plugin's are.

use achart_core::settings::StaticSettingsSchema;
use achart_core::{Node, NodeDescription, NodeError, NodeFactory, NodeId};
use achart_indicators::{Ema, Sma};
use achart_market_series::Candles;
use achart_series::{Area, Baseline, Histogram, Line, Series};
use achart_web::{
    NativeSeries, SeriesInstance, SeriesKinds, SettingsSchema, SettingsSchemas, ToSchema,
    decode_settings,
};

/// The SMA's node kind, the SMA plugin's id.
pub(crate) const SMA: &str = "achart.sma";
/// The EMA's node kind, the EMA plugin's id.
pub(crate) const EMA: &str = "achart.ema";

/// The settings version of the SMA and EMA, which their plugins' schemas give too (ADR 0062).
const SETTINGS_VERSION: u32 = 1;

/// Builds the package's nodes, starts its series, and gives their settings, for `achart-web`'s
/// session.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Kinds;

/// The settings `kind`, a node or series kind the package builds, takes, or `None` if the
/// package has no such kind.
pub(crate) fn settings_of(kind: &str) -> Option<StaticSettingsSchema> {
    match kind {
        SMA => Some(Sma::SETTINGS),
        EMA => Some(Ema::SETTINGS),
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
        let node: Result<Box<dyn Node>, String> = match description.kind.as_str() {
            SMA => Sma::from_settings(&settings).map(|sma| -> Box<dyn Node> { Box::new(sma) }),
            EMA => Ema::from_settings(&settings).map(|ema| -> Box<dyn Node> { Box::new(ema) }),
            other => Err(format!("the package builds no node of kind `{other}`")),
        };
        node.map_err(|message| NodeError { message })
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

impl SettingsSchemas for Kinds {
    fn settings_schema(&self, kind: &str) -> Option<SettingsSchema> {
        settings_of(kind).map(ToSchema::to_schema)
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

#[cfg(test)]
mod tests;
