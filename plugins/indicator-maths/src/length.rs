//! The range a kernel's lengths must be in.

use core::error::Error;
use core::fmt;

/// The largest length a kernel takes, in bars.
///
/// It bounds a kernel's memory: a window of this many values takes 160 kB.
pub const MAX_LENGTH: u32 = 10_000;

/// A length outside the range its kernel takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LengthError {
    /// The smallest length the kernel takes.
    pub min: u32,
    /// The largest length it takes.
    pub max: u32,
    /// The length it got.
    pub got: u32,
}

impl fmt::Display for LengthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { min, max, got } = self;
        write!(f, "the length must be from {min} to {max}, got {got}")
    }
}

impl Error for LengthError {}

/// `length`, if it is from 1 to [`MAX_LENGTH`].
pub(crate) fn check(length: u32) -> Result<u32, LengthError> {
    check_from(1, length)
}

/// `length`, if it is from `min` to [`MAX_LENGTH`]. A Hull average needs a `min` of 2.
pub(crate) fn check_from(min: u32, length: u32) -> Result<u32, LengthError> {
    if (min..=MAX_LENGTH).contains(&length) {
        Ok(length)
    } else {
        Err(LengthError {
            min,
            max: MAX_LENGTH,
            got: length,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{LengthError, MAX_LENGTH, check, check_from};
    use alloc::string::ToString;

    #[test]
    fn lengths_run_from_the_minimum_to_the_cap() {
        let refused = |min, got| {
            Err(LengthError {
                min,
                max: 10_000,
                got,
            })
        };
        assert_eq!(MAX_LENGTH, 10_000, "the cap ChartScript's checker copies");
        assert_eq!(check(0), refused(1, 0), "0");
        assert_eq!(check(1), Ok(1), "1");
        assert_eq!(check(10_000), Ok(10_000), "the cap");
        assert_eq!(check(10_001), refused(1, 10_001), "past the cap");
        assert_eq!(check_from(2, 1), refused(2, 1), "1 where the minimum is 2");
    }

    #[test]
    fn the_error_says_the_range() {
        let error = check(0).unwrap_err();
        assert_eq!(
            error.to_string(),
            "the length must be from 1 to 10000, got 0",
            "the message"
        );
    }
}
