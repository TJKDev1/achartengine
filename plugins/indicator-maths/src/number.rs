//! Numbers that may be missing.

/// `value` if it is finite, else `None`.
///
/// Kernels pass every input and every result through this. A NaN kept in a running average would
/// make every later average NaN.
pub(crate) fn finite(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite())
}

#[cfg(test)]
mod tests {
    use super::finite;

    #[test]
    fn nan_and_infinities_are_missing() {
        assert_eq!(finite(Some(1.5)), Some(1.5), "a finite value");
        assert_eq!(finite(None), None, "a missing value");
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(finite(Some(value)), None, "{value}");
        }
    }
}
