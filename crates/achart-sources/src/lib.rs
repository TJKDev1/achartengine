//! First-party data sources of AChartEngine (DESIGN §10, T1).
//!
//! [`CsvBars`] serves bars read from CSV text, and [`RandomWalk`] makes up a price series from
//! the graph's seeded random numbers. Both produce datasets of [`bars_schema`].
//!
//! Until the plugin SDK exists they are ordinary [`achart_core::Node`]s, which lets the engine's
//! sources, datasets and journal be tried out now. They will become plugins once the SDK can
//! build them. The crate is
//! `no_std` + `alloc` under the same rules as `achart-core` (ADR 0002). It does no I/O: the host
//! reads the file and hands over its text.

#![no_std]

extern crate alloc;

mod bars;
mod csv;
mod random_walk;

pub use bars::bars_schema;
pub use csv::{CsvBars, CsvError};
pub use random_walk::RandomWalk;
