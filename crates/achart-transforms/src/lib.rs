//! First-party transforms of AChartEngine (DESIGN §10, T2).
//!
//! [`Resample`] turns bars into bars of a longer period, such as 1-minute bars into 5-minute
//! ones. It reads the changes on its input and sends the bars they touch, so the bar still
//! forming arrives as an update of the last row.
//!
//! Like `achart-sources` and `achart-indicators`, the transforms are native nodes until the
//! plugin SDK can build them as plugins. The crate is `no_std` + `alloc` under the same rules as
//! `achart-core` (ADR 0002).

#![no_std]

extern crate alloc;

mod resample;

pub use resample::Resample;

#[cfg(test)]
mod test_support;
