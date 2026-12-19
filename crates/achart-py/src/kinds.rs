//! The kinds of node and series a chart is built from, with the names the web build gives them.

use achart_abi::SettingsCodec as _;
use achart_chart::{NativeSeries, SeriesInstance, SeriesKinds};
use achart_core::Settings;
use achart_market_series::Candles;
use achart_series::{Line, Series};

/// The CSV reader's node kind.
pub(crate) const CSV: &str = "achart.csv";
/// The SMA's node kind, which is the SMA plugin's id.
pub(crate) const SMA: &str = "achart.sma";
/// The candle series' kind.
pub(crate) const CANDLES: &str = "chart.candles";
/// The line series' kind.
pub(crate) const LINE: &str = "chart.line";

/// Starts the native series a chart's kinds name.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Kinds;

impl SeriesKinds for Kinds {
    fn start(&mut self, kind: &str) -> Option<Result<Box<dyn SeriesInstance>, String>> {
        let series: Box<dyn Series> = match kind {
            CANDLES => Box::new(Candles),
            LINE => Box::new(Line),
            _ => return None,
        };
        Some(Ok(Box::new(NativeSeries::new(series, decode_settings))))
    }
}

/// Decodes settings the graph holds as a MessagePack map, as `NativeSeries::new` takes them.
fn decode_settings(bytes: &[u8]) -> Result<Settings, String> {
    Settings::decode(bytes).map_err(|error| error.to_string())
}
