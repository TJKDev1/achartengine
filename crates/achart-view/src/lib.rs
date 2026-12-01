//! View layer of AChartEngine: what places data on screen (ADR 0013).
//!
//! Today that is the scales, which map data values to pixels and back and choose the ticks an
//! axis shows. The viewport, layout, hit-testing, and number and date formatting join them as
//! they are built (DESIGN §13).
//!
//! It is `no_std` + `alloc` under the same rules as `achart-core` (ADR 0002).

#![no_std]

extern crate alloc;

mod scale;

pub use scale::{BandScale, LinearScale, LogScale, ScaleError, Span, Tick, TimeScale};

/// Version of this crate, as set in `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
