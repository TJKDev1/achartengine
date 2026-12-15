//! The lite web build of AChartEngine as one `.wasm` (ADR 0068): `achart-web` with the native
//! series and indicators compiled in, and the `wasm-bindgen` exports over its `Session`.
//!
//! The package compiles in the SMA and EMA nodes and the candles, line, area, baseline and
//! histogram series, and hands `achart-web` their factory and settings in `kinds`. The exported
//! `Engine` class in `exports` takes plain numbers, strings and `Float64Array`s from the
//! TypeScript wrapper and gives back arrays of plain values, and draws on the page's canvas
//! through `canvas`.
//!
//! `exports` and `canvas` hold no logic. They forward to `chart`, plain Rust with native tests,
//! which uses `settings` (a page's settings typed by each kind's schema), `input` (DOM event
//! fields), `locale` (locale and zone) and `value` (what goes back to the page).
//!
//! The feature `full` is reserved for the full build, which adds the plugin host (#227).

mod canvas;
mod chart;
mod exports;
mod input;
mod kinds;
mod locale;
mod settings;
mod value;

pub use exports::Engine;
