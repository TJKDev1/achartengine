//! The steps a settings schema declares to migrate settings written for an older settings
//! version (ADR 0062). The host applies them without running the plugin; `achart-host` holds
//! the code that does (#295).

use alloc::string::String;
use alloc::vec::Vec;

use crate::Setting;

/// What changed from the settings version before [`to`](Step::to). The renames apply first,
/// then the transforms in order, then the resets.
///
/// A step with no resets is a carry-over: the plugin promises every value means what it meant.
/// A step with resets is a break.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// The settings version the step leads to, from 2.
    pub to: u32,
    /// The settings that changed name.
    pub renames: Vec<Rename>,
    /// The values to change, in the order they apply, after the renames.
    pub transforms: Vec<Transform>,
    /// The settings whose meaning changed, dropped even when they still fit.
    pub resets: Vec<String>,
}

/// A setting that changed name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rename {
    /// The name before the step.
    pub old: String,
    /// The name after it.
    pub new: String,
}

/// A change to one setting's value.
#[derive(Clone, Debug, PartialEq)]
pub enum Transform {
    /// Each value a pair [`matches`](ValuePair::matches) becomes its `new`, which may be of
    /// another type, as when a bool becomes a choice. A value no pair matches goes through
    /// unchanged.
    ValueMap {
        /// The setting's name.
        field: String,
        /// The values to replace. No value matches two pairs, so their order doesn't matter.
        pairs: Vec<ValuePair>,
    },
    /// A number multiplied by `multiply`, then `offset` added. An integer field rounds the
    /// result to the nearest whole number, halves up.
    LinearMap {
        /// The setting's name.
        field: String,
        /// The factor. Finite.
        multiply: f64,
        /// What is added after multiplying. Finite.
        offset: f64,
        /// What happens to a result outside the field's new limits.
        out_of_range: OutOfRange,
    },
    /// The value of another setting, as when one period becomes a fast and a slow one.
    Copy {
        /// The setting that gets the value.
        field: String,
        /// The setting whose value it gets.
        from: String,
    },
}

/// One replacement of a [`Transform::ValueMap`].
#[derive(Clone, Debug, PartialEq)]
pub struct ValuePair {
    /// The value before the step.
    pub old: Setting,
    /// The value after it.
    pub new: Setting,
}

impl ValuePair {
    /// Whether the pair replaces `value`: whether `value` is the same as [`old`](Self::old).
    ///
    /// The decoder refuses a value map with two pairs that match the same value, and a
    /// migration applies a pair to each value it matches, so both use this one test.
    #[must_use]
    pub fn matches(&self, value: &Setting) -> bool {
        same_setting(&self.old, value)
    }
}

/// Whether two values are the same, for a list that holds each once, for the value a
/// [`ValuePair`] replaces and for the values a [`When`](super::When) lists. `f64`s compare as `==` does, so `0.0` and `-0.0` are the same, except
/// that a NaN is the same as any other NaN, which `==` never says.
#[must_use]
pub fn same_setting(a: &Setting, b: &Setting) -> bool {
    match (a, b) {
        (Setting::F64(a), Setting::F64(b)) => number_bits(*a) == number_bits(*b),
        (a, b) => a == b,
    }
}

/// The bits of `value` with `-0.0` as `0.0` and every NaN as the same NaN.
fn number_bits(value: f64) -> u64 {
    if value.is_nan() {
        f64::NAN.to_bits()
    } else {
        // `-0.0 + 0.0` is `0.0`, and adding zero leaves every other value as it was.
        (value + 0.0).to_bits()
    }
}

/// What a [`Transform::LinearMap`] does with a result outside the field's limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutOfRange {
    /// Moves it to the nearest limit.
    Clamp,
    /// Drops it, so the field takes its next value down the stack.
    Reset,
}
