//! The band scale, for categories such as the symbols of a bar chart.

use alloc::vec::Vec;

use super::{ScaleError, Span, count_as_f64};

/// Splits a pixel span into equal slots, one per category, in category order.
///
/// A band is the middle of its slot: `padding` is the share of the slot left empty, half on
/// each side, so 0.2 makes bands 80% as wide as their slots. Categories are numbered from 0. The caller keeps their names and labels, so the same
/// scale works for any key column, string or not.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BandScale {
    // Invariant: the pixel span is finite and `0.0 <= padding < 1.0`.
    count: usize,
    pixels: Span,
    padding: f64,
}

impl BandScale {
    /// Creates a scale of `count` bands across `pixels`, with `padding` as described on
    /// [`BandScale`].
    ///
    /// # Errors
    ///
    /// [`ScaleError::NotFinite`] if an end of the pixel span is NaN or infinite, and
    /// [`ScaleError::PaddingOutOfRange`] unless `0.0 <= padding < 1.0`.
    pub fn new(count: usize, pixels: Span, padding: f64) -> Result<Self, ScaleError> {
        pixels.check_finite()?;
        if !(0.0..1.0).contains(&padding) {
            return Err(ScaleError::PaddingOutOfRange);
        }
        Ok(Self {
            count,
            pixels,
            padding,
        })
    }

    /// Number of bands.
    #[must_use]
    pub const fn count(&self) -> usize {
        self.count
    }

    /// The pixels the bands fill.
    #[must_use]
    pub const fn pixels(&self) -> Span {
        self.pixels
    }

    /// Width of each band in pixels, without its padding. Zero when there are no bands.
    #[must_use]
    pub fn bandwidth(&self) -> f64 {
        self.slot().abs() * (1.0 - self.padding)
    }

    /// The pixels band `index` covers, from the side nearer `pixels.start`, or `None` past
    /// the last band.
    #[must_use]
    pub fn band(&self, index: usize) -> Option<Span> {
        if index >= self.count {
            return None;
        }
        let slot = self.slot();
        let slot_start = self.pixels.start + slot * count_as_f64(index);
        let inset = slot * self.padding / 2.0;
        Some(Span::new(slot_start + inset, slot_start + slot - inset))
    }

    /// The pixel at the middle of band `index`, or `None` past the last band.
    #[must_use]
    pub fn center(&self, index: usize) -> Option<f64> {
        self.band(index).map(|band| band.at_fraction(0.5))
    }

    /// The band whose slot holds `pixel`, or `None` outside every slot.
    ///
    /// The slot includes the padding, so a click between two bands picks the nearer one and
    /// no pixel between them is dead.
    #[must_use]
    pub fn index_at(&self, pixel: f64) -> Option<usize> {
        let slot = libm::floor((pixel - self.pixels.start) / self.slot());
        // Also false for NaN, which comes from an empty pixel span or no bands.
        if !(0.0..count_as_f64(self.count)).contains(&slot) {
            return None;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "`slot` is a whole number from 0 to `count - 1`"
        )]
        Some(slot as usize)
    }

    /// Indices of the bands to label so that about `target` labels show: every band, or
    /// every k-th from the first when there are more than `target`.
    #[must_use]
    pub fn tick_indices(&self, target: usize) -> Vec<usize> {
        if target == 0 {
            return Vec::new();
        }
        let every = self.count.div_ceil(target).max(1);
        (0..self.count).step_by(every).collect()
    }

    /// Pixels per band, padding included. Negative when the span runs downward.
    fn slot(&self) -> f64 {
        if self.count == 0 {
            return 0.0;
        }
        (self.pixels.end - self.pixels.start) / count_as_f64(self.count)
    }
}

#[cfg(test)]
#[expect(clippy::float_cmp, reason = "the expected values are exact")]
mod tests {
    use super::BandScale;
    use crate::scale::{ScaleError, Span};

    #[test]
    fn bands_split_the_span_with_padding() {
        let scale = BandScale::new(4, Span::new(0.0, 400.0), 0.5).unwrap();
        assert_eq!(scale.bandwidth(), 50.0, "bandwidth");
        let cases = [
            (0, Some(Span::new(25.0, 75.0)), Some(50.0)),
            (3, Some(Span::new(325.0, 375.0)), Some(350.0)),
            (4, None, None),
        ];
        for (index, band, center) in cases {
            assert_eq!(scale.band(index), band, "band {index}");
            assert_eq!(scale.center(index), center, "center {index}");
        }
        assert_eq!(scale.count(), 4, "count");
        assert_eq!(scale.pixels(), Span::new(0.0, 400.0), "pixels");
    }

    #[test]
    fn a_downward_span_lays_bands_out_from_its_start() {
        let scale = BandScale::new(2, Span::new(100.0, 0.0), 0.0).unwrap();
        assert_eq!(scale.band(0), Some(Span::new(100.0, 50.0)), "first band");
        assert_eq!(scale.bandwidth(), 50.0, "bandwidth is positive");
        assert_eq!(
            [scale.index_at(90.0), scale.index_at(10.0)],
            [Some(0), Some(1)],
            "hits"
        );
    }

    #[test]
    fn pixels_find_their_slot() {
        let scale = BandScale::new(4, Span::new(0.0, 400.0), 0.5).unwrap();
        let cases = [
            (0.0, Some(0)),
            (10.0, Some(0)),
            (99.9, Some(0)),
            (100.0, Some(1)),
            (399.9, Some(3)),
            (400.0, None),
            (-0.1, None),
            (f64::NAN, None),
        ];
        for (pixel, index) in cases {
            assert_eq!(scale.index_at(pixel), index, "slot at {pixel}");
        }
    }

    #[test]
    fn no_bands_and_no_pixels_hit_nothing() {
        let empty = BandScale::new(0, Span::new(0.0, 100.0), 0.0).unwrap();
        assert_eq!(
            (empty.index_at(50.0), empty.bandwidth()),
            (None, 0.0),
            "no bands"
        );
        let flat = BandScale::new(3, Span::new(10.0, 10.0), 0.0).unwrap();
        assert_eq!(flat.index_at(10.0), None, "no pixels");
    }

    #[test]
    fn rejects_bad_padding_and_pixels() {
        let pixels = Span::new(0.0, 1.0);
        let cases = [
            (pixels, 1.0, Err(ScaleError::PaddingOutOfRange)),
            (pixels, -0.1, Err(ScaleError::PaddingOutOfRange)),
            (pixels, f64::NAN, Err(ScaleError::PaddingOutOfRange)),
            (Span::new(0.0, f64::NAN), 0.0, Err(ScaleError::NotFinite)),
        ];
        for (pixels, padding, expected) in cases {
            assert_eq!(
                BandScale::new(2, pixels, padding).map(|scale| scale.count()),
                expected,
                "padding {padding}, pixels {pixels:?}"
            );
        }
    }

    #[test]
    fn tick_indices_thin_out_past_the_target() {
        let cases: [(usize, usize, &[usize]); 4] = [
            (3, 5, &[0, 1, 2]),
            (10, 5, &[0, 2, 4, 6, 8]),
            (10, 4, &[0, 3, 6, 9]),
            (10, 0, &[]),
        ];
        for (count, target, indices) in cases {
            let scale = BandScale::new(count, Span::new(0.0, 1.0), 0.0).unwrap();
            assert_eq!(
                scale.tick_indices(target),
                indices,
                "{count} bands, target {target}"
            );
        }
    }
}
