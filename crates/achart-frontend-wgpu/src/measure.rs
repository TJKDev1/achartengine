//! Measuring text with the shaper the renderer draws it with (ADR 0063).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use achart_draw::text::{Boundary, Measure, Metrics, Run};
use skrifa::Font;

use crate::RendererError;
use crate::text::{MAX_SIZE, Shaped, inter, shape_run};

/// Measures text with the shaper and font a [`WindowRenderer`](crate::WindowRenderer) draws
/// it with.
///
/// Every run is measured in Inter Regular, the one font the renderer has, whatever its font and
/// weight say, until the renderer takes fonts from the app (#87).
///
/// Its [`generation`](Measure::generation) moves on with each
/// [`next_generation`](Self::next_generation), which the host calls when the fonts or the scale
/// it shapes with change, so a screen built with `achart-ui` measures its text again (ADR 0063).
pub struct TextMeasurer {
    font: Font,
    /// An atomic rather than a `Cell`, so the measurer stays `Sync`.
    generation: AtomicU64,
}

// skrifa's `Font` has no `Debug`.
impl core::fmt::Debug for TextMeasurer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("TextMeasurer").finish_non_exhaustive()
    }
}

impl TextMeasurer {
    /// A measurer with the renderer's built-in font.
    ///
    /// # Errors
    ///
    /// [`RendererError::FontUnreadable`] if the built-in font doesn't load.
    pub fn new() -> Result<Self, RendererError> {
        let font = inter().ok_or(RendererError::FontUnreadable)?;
        Ok(Self {
            font,
            generation: AtomicU64::new(0),
        })
    }

    /// Moves the generation on, after the fonts or the scale the host shapes text with changed,
    /// such as a theme's font tokens or the window moving to a display with another scale
    /// factor. What measured before may measure differently now.
    pub fn next_generation(&self) {
        let _previous = self.generation.fetch_add(1, Ordering::Relaxed);
    }

    /// The font's ascent and descent at `size` pixels per em, both at least 0.
    fn line(&self, size: f32) -> (f32, f32) {
        let metrics = self.font.metrics();
        let scale = size / f32::from(metrics.units_per_em);
        metrics.h_line().map_or((0.0, 0.0), |line| {
            let ascent = line.ascender.to_f32() * scale;
            let descent = -line.descender.to_f32() * scale;
            (ascent.max(0.0), descent.max(0.0))
        })
    }
}

impl Measure for TextMeasurer {
    /// Measures `run` as the renderer would draw it.
    ///
    /// The boundaries are the shaper's clusters, so the caret can't stand inside a ligature
    /// (#362). A run at a size the renderer doesn't draw, outside 0 to 1024 pixels, can't be
    /// measured. Text the shaper rejects measures as empty, with boundaries at its start and end.
    fn measure(&self, run: &Run<'_>) -> Metrics {
        // From the smallest normal `f32` up, as the renderer checks, which also rules out NaN.
        if !(f32::MIN_POSITIVE..=MAX_SIZE).contains(&run.size) {
            return Metrics::default();
        }
        let shaped = shape_run(&self.font, run.content, run.size);
        let advance = shaped.glyphs.iter().map(|glyph| glyph.advance).sum();
        let (ascent, descent) = self.line(run.size);
        let boundaries = boundaries(
            &shaped.glyphs,
            run.content.len(),
            advance,
            shaped.right_to_left,
        );
        Metrics {
            advance,
            ascent,
            descent,
            boundaries,
        }
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }
}

/// The caret positions between the clusters of `glyphs`, laid out left to right, in a text
/// `len` bytes long that is `advance` pixels wide.
///
/// A cluster's caret stands where it starts in reading order: at its left edge in left-to-right
/// text and at its right edge in right-to-left text. The start and the end of the text are
/// always boundaries, at the near and the far side.
fn boundaries(glyphs: &[Shaped], len: usize, advance: f32, right_to_left: bool) -> Vec<Boundary> {
    // Each cluster's left and right edges. A cluster's glyphs are next to each other, but
    // marks may sit before their base, so the edges are the extremes of all of them.
    let mut edges: BTreeMap<usize, (f32, f32)> = BTreeMap::new();
    let mut pen = 0.0;
    for glyph in glyphs {
        let left = pen;
        let right = pen + glyph.advance;
        pen = right;
        let Ok(offset) = usize::try_from(glyph.cluster) else {
            continue;
        };
        edges
            .entry(offset)
            .and_modify(|(left_edge, right_edge)| {
                *left_edge = f32::min(*left_edge, left);
                *right_edge = f32::max(*right_edge, right);
            })
            .or_insert((left, right));
    }
    let (start, end) = if right_to_left {
        (advance, 0.0)
    } else {
        (0.0, advance)
    };
    // Shaping that failed leaves no clusters, and the caret can still stand at the start.
    edges.entry(0).or_insert((start, start));
    let caret = |(left, right): (f32, f32)| if right_to_left { right } else { left };
    let mut boundaries: Vec<Boundary> = edges
        .into_iter()
        .map(|(offset, cluster)| Boundary {
            offset,
            x: caret(cluster),
        })
        .collect();
    if len > 0 {
        boundaries.push(Boundary {
            offset: len,
            x: end,
        });
    }
    boundaries
}

#[cfg(test)]
mod tests {
    #![expect(clippy::float_cmp, reason = "the values compared are exact in f32")]

    use achart_draw::text::{Boundary, Measure, Metrics, Run};
    use achart_draw::theme::{FontToken, WeightToken};
    use achart_draw::{Font, Weight};

    use super::{TextMeasurer, boundaries};
    use crate::text::{inter, shape_run};

    fn measure(content: &str, size: f32) -> Metrics {
        let run = Run {
            content,
            size,
            font: Font::Token(FontToken::Ui),
            weight: Weight::Token(WeightToken::Text),
        };
        TextMeasurer::new().unwrap().measure(&run)
    }

    fn offsets(metrics: &Metrics) -> Vec<usize> {
        metrics
            .boundaries
            .iter()
            .map(|boundary| boundary.offset)
            .collect()
    }

    #[test]
    fn the_advance_is_the_shapers_pen_after_the_last_glyph() {
        let font = inter().unwrap();
        // "AV" kerns, so a sum of the letters' own widths would be wrong.
        let glyphs = shape_run(&font, "AVa", 20.0).glyphs;
        let last = glyphs.last().unwrap();
        let metrics = measure("AVa", 20.0);
        assert_eq!(
            metrics.advance,
            last.x + last.advance,
            "the pen after the a"
        );
        let apart = measure("A", 20.0).advance + measure("V", 20.0).advance;
        assert!(measure("AV", 20.0).advance < apart, "kerned");
    }

    #[test]
    fn ascent_and_descent_are_the_fonts_lines_at_the_size() {
        // Inter's hhea line is 1984 units up and 494 down, of 2048 to the em.
        let metrics = measure("x", 2048.0 / 2.0);
        assert_eq!(metrics.ascent, 1984.0 / 2.0, "ascent");
        assert_eq!(metrics.descent, 494.0 / 2.0, "descent");
        assert_eq!(measure("", 1024.0).ascent, metrics.ascent, "not the ink's");
    }

    #[test]
    fn a_boundary_falls_before_each_grapheme_and_at_the_end() {
        let metrics = measure("ab", 20.0);
        let a = measure("a", 20.0).advance;
        assert_eq!(
            metrics.boundaries,
            [
                Boundary { offset: 0, x: 0.0 },
                Boundary { offset: 1, x: a },
                Boundary {
                    offset: 2,
                    x: metrics.advance
                },
            ],
        );
    }

    #[test]
    fn an_accent_stays_with_its_letter() {
        // e and a combining acute (two bytes), then b.
        let metrics = measure("e\u{301}b", 20.0);
        assert_eq!(
            offsets(&metrics),
            [0, 3, 4],
            "no caret between e and its accent"
        );
        let e = measure("e", 20.0).advance;
        assert_eq!(metrics.boundaries[0].x, 0.0, "the start");
        assert_eq!(metrics.boundaries[1].x, e, "the accent takes no room");
    }

    #[test]
    fn right_to_left_text_starts_on_the_right() {
        // Two alefs, two bytes each. Inter has no Hebrew, so they're the missing glyph, but
        // they run right to left all the same.
        let metrics = measure("\u{5d0}\u{5d0}", 20.0);
        let width = metrics.advance;
        assert!(width > 0.0, "the missing glyphs have width");
        let carets: Vec<f32> = metrics
            .boundaries
            .iter()
            .map(|boundary| boundary.x)
            .collect();
        assert_eq!(offsets(&metrics), [0, 2, 4], "in reading order");
        assert_eq!(carets, [width, width / 2.0, 0.0], "from the right");
    }

    #[test]
    fn a_mark_in_right_to_left_text_stays_with_its_letter() {
        // An alef with a combining acute, then a bet: two bytes each.
        let metrics = measure("\u{5d0}\u{301}\u{5d1}", 20.0);
        let width = metrics.advance;
        let carets: Vec<f32> = metrics
            .boundaries
            .iter()
            .map(|boundary| boundary.x)
            .collect();
        assert_eq!(offsets(&metrics), [0, 4, 6], "no caret before the mark");
        assert_eq!(carets, [width, width / 2.0, 0.0], "from the right");
    }

    #[test]
    fn a_ligature_has_no_caret_inside() {
        // Inter draws "->" as one arrow.
        let font = inter().unwrap();
        assert_eq!(shape_run(&font, "->", 20.0).glyphs.len(), 1, "one glyph");
        assert_eq!(offsets(&measure("a->", 20.0)), [0, 1, 3]);
    }

    #[test]
    fn text_with_no_glyphs_has_its_start_and_end() {
        let ltr = boundaries(&[], 5, 0.0, false);
        let expected = [
            Boundary { offset: 0, x: 0.0 },
            Boundary { offset: 5, x: 0.0 },
        ];
        assert_eq!(ltr, expected, "left to right");
        assert_eq!(boundaries(&[], 5, 0.0, true), expected, "right to left");
        let empty = boundaries(&[], 0, 0.0, false);
        assert_eq!(empty, [Boundary { offset: 0, x: 0.0 }], "no text");
    }

    #[test]
    fn a_size_the_renderer_wouldnt_draw_measures_as_nothing() {
        for size in [0.0, -12.0, f32::NAN, 2000.0] {
            assert_eq!(measure("text", size), Metrics::default(), "{size}");
        }
        assert!(
            measure("text", 1024.0).advance > 0.0,
            "the largest size draws"
        );
    }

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
    fn empty_text_has_one_boundary() {
        let metrics = measure("", 12.0);
        assert_eq!(metrics.advance, 0.0);
        assert_eq!(metrics.boundaries, [Boundary { offset: 0, x: 0.0 }]);
    }
}
