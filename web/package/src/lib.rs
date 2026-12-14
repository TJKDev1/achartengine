//! The lite web build of AChartEngine as one `.wasm` (ADR 0068): `achart-web` with the native
//! series and indicators compiled in, and the `wasm-bindgen` exports over its `Session`.
//!
//! The package compiles in the SMA and EMA nodes and the candles, line, area, baseline and
//! histogram series, and hands `achart-web` their factory in `kinds`. The exported `Engine`
//! class in `exports` takes plain numbers, strings and `Float64Array`s from the TypeScript
//! wrapper and gives back arrays of plain values, and draws on the page's canvas through the
//! `Canvas2d` forwarding in `canvas`. Both only forward: what they forward to is plain Rust that
//! runs natively, in `chart`, with the page's settings typed in `settings`, its input in
//! `input`, its locale and zone in `locale`, and what crosses back in `value`.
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
