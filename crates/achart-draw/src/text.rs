//! Measuring text before drawing it, for layout, carets and hit-testing in text (ADR 0063).
//!
//! A [`Command::Text`](crate::Command::Text) leaves shaping to the frontend, so only the side
//! that draws knows how wide a string is. Code that lays out text asks a [`Measure`]: in a
//! plugin the SDK answers through the host's text-measure call, and a native host uses its
//! frontend's shaper, so a widget measures the same text alike in a plugin and in a native host.

use alloc::vec::Vec;

use crate::{Font, Weight};

/// Measures runs of text as the frontend would draw them.
pub trait Measure {
    /// The size of `run` and where a caret may stand in it.
    fn measure(&self, run: &Run<'_>) -> Metrics;

    /// A number that changes whenever the same run may measure differently, such as after the
    /// theme's fonts or weights or the display's scale changed. Code that keeps measured runs
    /// forgets them when it changes. A measurer whose results never change leaves it at 0.
    ///
    /// In a plugin the SDK changes it on each Theme message; a native host changes it when it
    /// changes the fonts or the scale its frontend shapes with.
    fn generation(&self) -> u64 {
        0
    }
}

/// A run of text in one font, size and weight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Run<'a> {
    /// The text. It is one line, so it must not contain line breaks; how a measurer treats one
    /// is up to it.
    pub content: &'a str,
    /// The font size, in pixels.
    pub size: f32,
    /// The font.
    pub font: Font,
    /// The weight.
    pub weight: Weight,
}

/// How large a run of text is and where a caret may stand in it, in pixels.
///
/// The ascent and descent come from the font's line, whatever letters the run holds, so runs in
/// one font and size line up on a shared baseline.
///
/// A run that can't be measured, such as one at a size the frontend doesn't draw, gives
/// `Metrics::default()`: no advance, no height and no boundaries.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metrics {
    /// How far the pen moves from the start of the run to its end.
    pub advance: f32,
    /// How far the line reaches above the baseline, at least 0.
    pub ascent: f32,
    /// How far the line reaches below the baseline, at least 0.
    pub descent: f32,
    /// Each place a caret may stand: a grapheme boundary, except inside a ligature such as
    /// Inter's arrow for `->`, which the font draws as one glyph.
    ///
    /// They come in the order of the content, from offset 0 to its length, and offset 0 is
    /// always there for a run that was measured. Each x is from the run's left end, its origin,
    /// whatever the direction, so in right-to-left text the x falls as the offset grows.
    pub boundaries: Vec<Boundary>,
}

impl Metrics {
    /// The height of a line: the ascent and the descent.
    #[must_use]
    pub fn height(&self) -> f32 {
        self.ascent + self.descent
    }

    /// The boundary whose x is closest to `x`, where a click at `x` puts the caret. An `x` past
    /// either end of the run gives the boundary at that end, and NaN gives the start of the
    /// text. `None` if there are no boundaries.
    #[must_use]
    pub fn boundary_nearest(&self, x: f32) -> Option<Boundary> {
        let first = self.boundaries.first().copied()?;
        if x.is_nan() {
            return Some(first);
        }
        let xs = self.boundaries.iter().map(|boundary| boundary.x);
        let left = xs.clone().fold(first.x, f32::min);
        let right = xs.fold(first.x, f32::max);
        // Branching instead of `f64::clamp` avoids keeping `f64::Display` (`flt2dec`) in the
        // lite `.wasm` for `clamp`'s panic message (#527).
        let x = if x < left {
            left
        } else if x > right {
            right
        } else {
            x
        };
        self.boundaries
            .iter()
            .copied()
            .min_by(|a, b| (a.x - x).abs().total_cmp(&(b.x - x).abs()))
    }
}

/// A place between two graphemes where a caret may stand.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Boundary {
    /// The byte offset into the run's content.
    pub offset: usize,
    /// The caret's x, in pixels from the run's left end.
    pub x: f32,
}

#[cfg(test)]
mod tests {
    #![expect(clippy::float_cmp, reason = "the values compared are exact in f32")]

    use alloc::vec::Vec;

    use super::{Boundary, Measure, Metrics, Run};
    use crate::theme::{FontToken, WeightToken};
    use crate::{Font, Weight};

    /// Measures every character as half the size wide, as a fixed-width font would.
    struct HalfEm;

    impl Measure for HalfEm {
        fn measure(&self, run: &Run<'_>) -> Metrics {
            let width = run.size / 2.0;
            let mut boundaries: Vec<Boundary> = Vec::new();
            let mut x = 0.0;
            for (offset, _) in run.content.char_indices() {
                boundaries.push(Boundary { offset, x });
                x += width;
            }
            boundaries.push(Boundary {
                offset: run.content.len(),
                x,
            });
            Metrics {
                advance: x,
                ascent: run.size * 0.75,
                descent: run.size * 0.25,
                boundaries,
            }
        }
    }

    fn metrics(content: &str) -> Metrics {
        let run = Run {
            content,
            size: 20.0,
            font: Font::Token(FontToken::Ui),
            weight: Weight::Token(WeightToken::Text),
        };
        HalfEm.measure(&run)
    }

    fn nearest(metrics: &Metrics, x: f32) -> Option<usize> {
        metrics.boundary_nearest(x).map(|boundary| boundary.offset)
    }

    #[test]
    fn a_measurer_whose_results_never_change_stays_at_generation_0() {
        assert_eq!(HalfEm.generation(), 0);
    }

    #[test]
    fn a_line_is_as_tall_as_its_ascent_and_descent() {
        assert_eq!(metrics("ab").height(), 20.0);
    }

    #[test]
    fn a_click_puts_the_caret_at_the_nearest_boundary() {
        // Boundaries at 0, 10, 20 and 30 pixels.
        let abc = metrics("abc");
        let cases = [
            (-5.0, 0, "left of the text"),
            (4.0, 0, "nearer the start"),
            (6.0, 1, "nearer the first boundary"),
            (24.0, 2, "nearer the second"),
            (100.0, 3, "right of the text"),
            (f32::INFINITY, 3, "infinitely far right"),
            (f32::NEG_INFINITY, 0, "infinitely far left"),
            (f32::NAN, 0, "not a number"),
        ];
        for (x, offset, case) in cases {
            assert_eq!(nearest(&abc, x), Some(offset), "{case}");
        }
        assert_eq!(nearest(&Metrics::default(), 0.0), None, "no text");
    }

    #[test]
    fn far_clicks_go_to_the_ends_of_right_to_left_text() {
        let carets = [30.0, 20.0, 10.0, 0.0];
        let rtl = Metrics {
            boundaries: carets
                .iter()
                .enumerate()
                .map(|(offset, &x)| Boundary { offset, x })
                .collect(),
            ..Metrics::default()
        };
        assert_eq!(nearest(&rtl, f32::INFINITY), Some(0), "the start is right");
        assert_eq!(nearest(&rtl, f32::NEG_INFINITY), Some(3), "the end is left");
        assert_eq!(nearest(&rtl, f32::NAN), Some(0), "not a number");
        assert_eq!(nearest(&rtl, 12.0), Some(2), "between");
    }

    #[test]
    fn a_tie_goes_to_the_earlier_boundary() {
        assert_eq!(
            nearest(&metrics("ab"), 5.0),
            Some(0),
            "halfway between 0 and 10"
        );
    }
}
