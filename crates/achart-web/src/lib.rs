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
//!
//! The session lives in `session`, with what the page adds and removes in `session/nodes.rs` and
//! the user's input in `session/input.rs`. `feed` holds the feed's node and the checks on the rows
//! it takes, `theme` the stack of theme layers, `event` what the calls return, and `time` the
//! conversion between a page's milliseconds and the engine's nanoseconds.

mod error;
mod event;
mod feed;
mod session;
mod theme;
mod time;

pub use error::WebError;
pub use event::{Click, CrosshairAt, Event, Reaction, Redraw, ShownRange, TimeRange};
pub use feed::{FEED_KIND, FEED_SETTINGS_VERSION, FeedError, FeedSchema, Rows, TIME_COLUMN};
pub use session::{Session, SettingsSchemas};
pub use theme::{ThemeError, ThemeText, ThemeWarning};
pub use time::from_millis;

// The engine's types that the session's calls take and give, so the package crate builds them
// from this crate alone, as ADR 0068 lists its dependencies.
pub use achart_abi::settings_schema::{SettingsSchema, ToSchema};
pub use achart_chart::{NativeSeries, SeriesInstance, SeriesKinds};
pub use achart_draw::Point;
pub use achart_draw::input;
pub use achart_draw::theme::Mode;
pub use achart_frontend_canvas::{Canvas2d, LineCap, TextSize};
pub use achart_view::{
    Clock, DateOrder, Grouping, Latest, LatestError, Locale, OffsetChange, ZoneError, ZoneOffsets,
};

use achart_abi::SettingsCodec as _;
use achart_core::Settings;

/// Decodes settings the graph holds as a MessagePack map. It has the signature
/// `NativeSeries::new` takes, so a package passes it as is.
///
/// # Errors
///
/// The codec's message when the bytes aren't a settings map.
pub fn decode_settings(bytes: &[u8]) -> Result<Settings, String> {
    Settings::decode(bytes).map_err(|error| error.to_string())
}
