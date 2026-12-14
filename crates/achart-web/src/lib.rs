//! The browser host of AChartEngine, the web counterpart of `achart-desktop` (ADR 0068).
//!
//! A [`Session`] is a chart on a web page: a graph whose rows come from feeds, the indicators and
//! series the page adds by kind, the chart that shows them in panes, and the theme it is drawn
//! in. The page hands it rows, input, a size, a locale and a time zone, and gets back draw lists
//! in CSS pixels and [`Event`]s. Feeds are native source nodes of the kind [`FEED_KIND`], which
//! send a page's `setData`, `append`, `updateLast` and `prepend` on as the graph's changes.
//!
//! The crate depends on no market crate and no plugin: the package crate that becomes the
//! `.wasm` compiles in the series and indicators it wants and hands the session their kinds.
//! Everything here is plain Rust that runs natively; the `wasm-bindgen` exports come on top of
//! it.

mod error;
mod event;
mod feed;
mod session;
mod theme;
mod time;

pub use error::WebError;
pub use event::{Click, CrosshairAt, Event, Reaction, Redraw, TimeRange};
pub use feed::{FEED_KIND, FeedError, FeedSchema, Rows, TIME};
pub use session::Session;
pub use theme::{ThemeError, ThemeText, ThemeWarning};

use achart_abi::SettingsCodec as _;
use achart_core::Settings;

/// Reads a series' settings as the graph holds them, a MessagePack map, for the package's
/// native series (`achart_chart::NativeSeries`).
///
/// # Errors
///
/// Why the bytes aren't a map of settings.
pub fn decode_settings(bytes: &[u8]) -> Result<Settings, String> {
    Settings::decode(bytes).map_err(|error| error.to_string())
}
