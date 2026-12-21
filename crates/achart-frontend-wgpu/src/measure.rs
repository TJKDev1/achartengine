//! Measuring text with the shaper the renderer draws it with (ADR 0063).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use achart_draw::text::{Measure, Metrics, Run};
use achart_draw::theme::Theme;
use achart_text::FontRegistry;

use crate::RendererError;
use crate::sanitize_scale;

/// Measures text with the shaper and font a [`WindowRenderer`](crate::WindowRenderer) draws
/// it with.
///
/// The default registry contains bundled Inter Regular. Pass the renderer's registry to
/// [`Self::set_fonts`] and its theme to [`Self::set_theme`]. Each run is shaped at its
/// logical size multiplied by the measurer's scale factor, matching the renderer, and metrics are
/// returned in logical pixels.
///
/// Its [`generation`](Measure::generation) advances when the registry, theme or scale factor
/// changes, or on [`Self::next_generation`], so `achart-ui` measures its text again (ADR 0063).
pub struct TextMeasurer {
    fonts: Arc<FontRegistry>,
    theme: Theme,
    missing: Mutex<Vec<String>>,
    /// Device pixels per logical pixel, stored as `f64::to_bits` so the measurer stays `Sync`.
    scale_factor: AtomicU64,
    /// An atomic rather than a `Cell`, so the measurer stays `Sync`.
    generation: AtomicU64,
}

// A derived `Debug` would print the scale factor as its bits, a meaningless large integer.
impl core::fmt::Debug for TextMeasurer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("TextMeasurer").finish_non_exhaustive()
    }
}

impl TextMeasurer {
    /// A measurer with the renderer's built-in font at scale factor `1.0`.
    ///
    /// # Errors
    ///
    /// [`RendererError::FontUnreadable`] if the built-in font doesn't load.
    pub fn new() -> Result<Self, RendererError> {
        Self::with_scale_factor(1.0)
    }

    /// A measurer with the renderer's built-in font at `scale_factor`. A non-positive, subnormal
    /// or non-finite value falls back to `1.0`.
    ///
    /// # Errors
    ///
    /// [`RendererError::FontUnreadable`] if the built-in font doesn't load.
    pub fn with_scale_factor(scale_factor: f64) -> Result<Self, RendererError> {
        let fonts = FontRegistry::new().ok_or(RendererError::FontUnreadable)?;
        Ok(Self {
            fonts: Arc::new(fonts),
            theme: Theme::default(),
            missing: Mutex::default(),
            scale_factor: AtomicU64::new(sanitize_scale(scale_factor).to_bits()),
            generation: AtomicU64::new(0),
        })
    }

    /// Replaces the registry and advances the generation if the registry changed.
    pub fn set_fonts(&mut self, fonts: Arc<FontRegistry>) {
        if !Arc::ptr_eq(&self.fonts, &fonts) {
            self.fonts = fonts;
            self.invalidate_fonts();
        }
    }

    /// Resolves font and weight tokens against this theme instead of the base theme.
    /// Resolved families and numeric weights keep their values. Changing the theme
    /// advances the generation.
    pub fn set_theme(&mut self, theme: Theme) {
        if self.theme != theme {
            self.theme = theme;
            self.invalidate_fonts();
        }
    }

    /// Returns each missing family once since the previous call or change of fonts or theme.
    #[must_use]
    pub fn take_missing_families(&self) -> Vec<String> {
        core::mem::take(&mut *self.missing.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn invalidate_fonts(&mut self) {
        self.missing
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.next_generation();
    }

    /// The scale factor this measurer shapes text at.
    #[must_use]
    pub fn scale_factor(&self) -> f64 {
        f64::from_bits(self.scale_factor.load(Ordering::Relaxed))
    }

    /// Sets the scale factor this measurer shapes text at.
    ///
    /// A non-positive, subnormal or non-finite value falls back to `1.0`. Advances
    /// [`Measure::generation`] when the effective scale factor changes.
    pub fn set_scale_factor(&self, scale_factor: f64) {
        let scale = sanitize_scale(scale_factor).to_bits();
        let previous = self.scale_factor.swap(scale, Ordering::Relaxed);
        if previous != scale {
            self.next_generation();
        }
    }

    /// Switches the scale factor this measurer shapes text at without advancing
    /// [`Measure::generation`].
    ///
    /// A multi-window host sharing one measurer across displays with different scale factors
    /// calls this before measuring for each window so alternating between windows does not wipe
    /// cached layouts on every frame, and calls [`next_generation`](Self::next_generation) when
    /// a window's own scale factor changes. A non-positive, subnormal or non-finite value falls
    /// back to `1.0`.
    pub fn use_scale_factor(&self, scale_factor: f64) {
        let scale = sanitize_scale(scale_factor).to_bits();
        self.scale_factor.store(scale, Ordering::Relaxed);
    }

    /// Moves the generation on, after the fonts or the scale the host shapes text with changed,
    /// such as a theme's font tokens or the window moving to a display with another scale
    /// factor. What measured before may measure differently now.
    pub fn next_generation(&self) {
        let _previous = self.generation.fetch_add(1, Ordering::Relaxed);
    }
}

impl Measure for TextMeasurer {
    /// Measures `run` as the renderer would draw it at the measurer's scale factor, returning
    /// metrics in logical pixels, as [`achart_text::FontSelection::measure`] describes.
    fn measure(&self, run: &Run<'_>) -> Metrics {
        let selection = crate::text::select(&self.fonts, &self.theme, run);
        if !selection.missing_families().is_empty() {
            let mut missing = self.missing.lock().unwrap_or_else(PoisonError::into_inner);
            for name in selection.missing_families() {
                if !missing.contains(name) {
                    missing.push(name.clone());
                }
            }
        }
        selection.measure(run, self.scale_factor())
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    #![expect(clippy::float_cmp, reason = "the values compared are exact in f32")]

    use achart_draw::text::{Measure, Metrics, Run};
    use achart_draw::theme::{FontToken, WeightToken};
    use achart_draw::{Font, Weight};

    use super::TextMeasurer;

    #[test]
    fn debug_output_names_the_measurer() {
        let measurer = TextMeasurer::new().unwrap();
        assert_eq!(format!("{measurer:?}"), "TextMeasurer { .. }");
    }

    #[test]
    fn the_generation_moves_on_when_asked() {
        let measurer = TextMeasurer::new().unwrap();
        assert_eq!(measurer.generation(), 0, "a new measurer");
        measurer.next_generation();
        measurer.next_generation();
        assert_eq!(measurer.generation(), 2);
    }

    #[test]
    fn scale_factor_shapes_at_scaled_size_and_returns_logical_metrics() {
        let run = |content: &'static str, size: f32| Run {
            content,
            size,
            font: Font::Token(FontToken::Ui),
            weight: Weight::Token(WeightToken::Text),
        };
        let at_1x = TextMeasurer::new().unwrap().measure(&run("AVa", 20.0));
        for scale in [1.5, 2.0] {
            let measurer = TextMeasurer::with_scale_factor(scale).unwrap();
            assert_eq!(measurer.scale_factor(), scale, "initial scale");
            let scaled = measurer.measure(&run("AVa", 20.0));
            assert!(
                (scaled.advance - at_1x.advance).abs() < 1e-4,
                "logical advance at {scale}: {scaled:?} vs {at_1x:?}"
            );
            assert!(
                (scaled.ascent - at_1x.ascent).abs() < 1e-4,
                "logical ascent at {scale}"
            );
            assert!(
                (scaled.descent - at_1x.descent).abs() < 1e-4,
                "logical descent at {scale}"
            );
            assert_eq!(scaled.boundaries.len(), at_1x.boundaries.len());
            for (a, b) in scaled.boundaries.iter().zip(&at_1x.boundaries) {
                assert_eq!(a.offset, b.offset, "boundary offset at {scale}");
                assert!((a.x - b.x).abs() < 1e-4, "boundary x at {scale}");
            }
        }
        // At scale 2, logical size 600 shapes at 1200 device px (> MAX_SIZE), so it measures
        // empty, matching the renderer; at scale 1 it shapes at 600 device px and measures.
        let at_2x = TextMeasurer::with_scale_factor(2.0).unwrap();
        assert_eq!(
            at_2x.measure(&run("text", 600.0)),
            Metrics::default(),
            "scaled size past MAX_SIZE"
        );
        assert!(
            TextMeasurer::new()
                .unwrap()
                .measure(&run("text", 600.0))
                .advance
                > 0.0,
            "600px at scale 1 measures"
        );
    }

    #[test]
    fn set_scale_factor_sanitizes_and_advances_generation_on_change() {
        let measurer = TextMeasurer::with_scale_factor(2.0).unwrap();
        assert_eq!(measurer.generation(), 0, "starts at generation 0");
        measurer.set_scale_factor(2.0);
        assert_eq!(measurer.generation(), 0, "unchanged scale keeps generation");
        measurer.set_scale_factor(1.5);
        assert_eq!(measurer.scale_factor(), 1.5, "updated to 1.5");
        assert_eq!(measurer.generation(), 1, "generation bumped on change");

        for invalid in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::from_bits(1)] {
            measurer.set_scale_factor(invalid);
            assert_eq!(measurer.scale_factor(), 1.0, "fallback for {invalid}");
            assert_eq!(measurer.generation(), 2, "only the first fallback bumped");
        }
    }

    #[test]
    fn use_scale_factor_switches_without_bumping_generation() {
        let measurer = TextMeasurer::new().unwrap();
        let run_600 = Run {
            content: "text",
            size: 600.0,
            font: Font::Token(FontToken::Ui),
            weight: Weight::Token(WeightToken::Text),
        };
        assert_eq!(measurer.generation(), 0);
        measurer.use_scale_factor(2.0);
        assert_eq!(measurer.scale_factor(), 2.0, "switched to 2x");
        assert_eq!(measurer.generation(), 0, "generation stayed 0");
        assert_eq!(
            measurer.measure(&run_600),
            Metrics::default(),
            "shapes at 2x (1200 device px > MAX_SIZE)"
        );
        measurer.use_scale_factor(0.0);
        assert_eq!(measurer.scale_factor(), 1.0, "invalid falls back to 1.0");
        assert_eq!(measurer.generation(), 0, "still unchanged");
        assert!(measurer.measure(&run_600).advance > 0.0, "back at 1x");
    }

    #[test]
    fn extreme_scale_factors_return_finite_or_default_metrics() {
        let run = |content: &'static str, size: f32| Run {
            content,
            size,
            font: Font::Token(FontToken::Ui),
            weight: Weight::Token(WeightToken::Text),
        };
        // Huge normal scale overflows scaled_size past MAX_SIZE -> default metrics.
        let huge = TextMeasurer::with_scale_factor(f64::MAX).unwrap();
        assert_eq!(huge.measure(&run("text", 16.0)), Metrics::default());

        // Tiny normal scale underflows scaled_size below MIN_POSITIVE -> default metrics.
        let tiny = TextMeasurer::with_scale_factor(f64::MIN_POSITIVE).unwrap();
        assert_eq!(tiny.measure(&run("text", 16.0)), Metrics::default());
        assert_eq!(tiny.measure(&run("text", f32::MAX)), Metrics::default());

        // Tiny normal scale paired with huge run.size yields a valid scaled_size (3.0 device px),
        // but dividing device advance back to logical pixels overflows f32::MAX -> default metrics.
        let overflow = TextMeasurer::with_scale_factor(1e-38).unwrap();
        assert_eq!(
            overflow.measure(&run("MMMMMM", 3e38_f32)),
            Metrics::default(),
            "overflowing logical advance returns default metrics"
        );
    }
}
