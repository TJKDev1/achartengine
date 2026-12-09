//! First-party transforms of AChartEngine (DESIGN §10, T2, T5 and T12).
//!
//! [`Resample`] turns bars into bars of a longer period, such as 1-minute bars into 5-minute
//! ones. [`VolumeProfile`] adds up how much volume traded at each price, giving a dataset keyed
//! by price instead of time. [`Align`] places one dataset on another's times, taking for each
//! row the last value at or before it, so an indicator can read bars of another period or
//! symbol. [`BarReplay`] passes on a dataset's rows as the logical clock reaches their times,
//! for bar replay (T12).
//!
//! Like `achart-sources` and `achart-indicators`, the transforms are native nodes until the
//! plugin SDK can build them as plugins. The crate is `no_std` + `alloc` under the same rules as
//! `achart-core` (ADR 0002).

#![no_std]

extern crate alloc;

mod align;
mod bar_replay;
mod f64_column;
mod resample;
mod rows;
mod volume_profile;

pub use align::{Align, AlignError};
pub use bar_replay::BarReplay;
pub use resample::Resample;
pub use volume_profile::VolumeProfile;

#[cfg(test)]
mod test_support;
