//! Measuring text with the shaper the frontends draw it with (ADR 0063).

use std::collections::BTreeMap;

use achart_draw::text::{Boundary, Metrics, Run};
use skrifa::Font;

use crate::shape::{Shaped, shape_run};
use crate::{MAX_SIZE, PreparedFont};

/// Measures `run` in `fonts` as it is drawn at `scale` device pixels per logical pixel, as
/// [`PreparedFont::measure`](crate::PreparedFont::measure) describes.
pub(crate) fn measure(fonts: &[PreparedFont], run: &Run<'_>, scale: f64) -> Metrics {
    let scaled_size = to_f32(f64::from(run.size) * scale);
    // From the smallest normal `f32` up, as the frontends check, which also rules out NaN.
    if !(f32::MIN_POSITIVE..=MAX_SIZE).contains(&scaled_size) {
        return Metrics::default();
    }
    let shaped = shape_run(fonts, run.content, scaled_size);
    let device_advance: f32 = shaped.glyphs.iter().map(|glyph| glyph.advance).sum();
    let (device_ascent, device_descent) = lines(fonts, &shaped.glyphs, scaled_size);
    let advance = to_f32(f64::from(device_advance) / scale);
    let ascent = to_f32(f64::from(device_ascent) / scale);
    let descent = to_f32(f64::from(device_descent) / scale);
    let mut boundaries = boundaries(
        &shaped.glyphs,
        run.content.len(),
        device_advance,
        shaped.right_to_left,
    );
    for boundary in &mut boundaries {
        boundary.x = to_f32(f64::from(boundary.x) / scale);
    }
    if ![advance, ascent, descent]
        .into_iter()
        .chain(boundaries.iter().map(|boundary| boundary.x))
        .all(f32::is_finite)
    {
        return Metrics::default();
    }
    Metrics {
        advance,
        ascent,
        descent,
        boundaries,
    }
}

/// Fits the faces used on this line. Empty text uses the primary face's metrics.
fn lines(fonts: &[PreparedFont], glyphs: &[Shaped<'_>], size: f32) -> (f32, f32) {
    if fonts.len() == 1 || glyphs.is_empty() {
        return fonts
            .first()
            .map_or((0.0, 0.0), |font| line(font.face.font(), size));
    }
    let mut ascent = 0.0_f32;
    let mut descent = 0.0_f32;
    for group in glyphs.chunk_by(|a, b| a.font.id() == b.font.id()) {
        if let Some(glyph) = group.first() {
            let (up, down) = line(glyph.font.face.font(), size);
            ascent = ascent.max(up);
            descent = descent.max(down);
        }
    }
    (ascent, descent)
}

/// The font's ascent and descent at `size` pixels per em, both at least 0.
fn line(font: &Font, size: f32) -> (f32, f32) {
    let metrics = font.metrics();
    let scale = size / f32::from(metrics.units_per_em);
    metrics.h_line().map_or((0.0, 0.0), |line| {
        let ascent = line.ascender.to_f32() * scale;
        let descent = -line.descender.to_f32() * scale;
        (ascent.max(0.0), descent.max(0.0))
    })
}

/// The caret positions between the clusters of `glyphs`, laid out left to right, in a text
/// `len` bytes long that is `advance` pixels wide.
///
/// A cluster's caret stands where it starts in reading order: at its left edge in left-to-right
/// text and at its right edge in right-to-left text. The start and the end of the text are
/// always boundaries, at the near and the far side.
fn boundaries(
    glyphs: &[Shaped<'_>],
    len: usize,
    advance: f32,
    right_to_left: bool,
) -> Vec<Boundary> {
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

/// Converts a scaled size or metric to `f32`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "text metrics are a few hundred pixels, which an f32 holds"
)]
const fn to_f32(value: f64) -> f32 {
    value as f32
}

#[cfg(test)]
mod tests {
    #![expect(clippy::float_cmp, reason = "the values compared are exact in f32")]

    use achart_draw::text::{Boundary, Metrics, Run};
    use achart_draw::theme::{FontToken, WeightToken};
    use achart_draw::{Font, Weight};

    use super::{boundaries, measure};
    use crate::Inter;
    use crate::PreparedFont;
    use crate::shape::shape_run;

    fn fonts() -> &'static [PreparedFont] {
        std::slice::from_ref(Inter::new().unwrap().prepared())
    }

    fn run(content: &str, size: f32) -> Run<'_> {
        Run {
            content,
            size,
            font: Font::Token(FontToken::Ui),
            weight: Weight::Token(WeightToken::Text),
        }
    }

    fn measure_at(content: &str, size: f32, scale: f64) -> Metrics {
        measure(fonts(), &run(content, size), scale)
    }

    fn metrics(content: &str, size: f32) -> Metrics {
        measure_at(content, size, 1.0)
    }

    fn offsets(metrics: &Metrics) -> Vec<usize> {
        metrics
            .boundaries
            .iter()
            .map(|boundary| boundary.offset)
            .collect()
    }

    fn carets(metrics: &Metrics) -> Vec<f32> {
        metrics
            .boundaries
            .iter()
            .map(|boundary| boundary.x)
            .collect()
    }

    #[test]
    fn the_advance_is_the_shapers_pen_after_the_last_glyph() {
        // "AV" kerns, so a sum of the letters' own widths would be wrong.
        let glyphs = shape_run(fonts(), "AVa", 20.0).glyphs;
        let last = glyphs.last().unwrap();
        assert_eq!(
            metrics("AVa", 20.0).advance,
            last.x + last.advance,
            "the pen after the a"
        );
        let apart = metrics("A", 20.0).advance + metrics("V", 20.0).advance;
        assert!(metrics("AV", 20.0).advance < apart, "kerned");
    }

    #[test]
    fn ascent_and_descent_are_the_fonts_lines_at_the_size() {
        // Inter's hhea line is 1984 units up and 494 down, of 2048 to the em.
        let x = metrics("x", 2048.0 / 2.0);
        assert_eq!(x.ascent, 1984.0 / 2.0, "ascent");
        assert_eq!(x.descent, 494.0 / 2.0, "descent");
        assert_eq!(metrics("", 1024.0).ascent, x.ascent, "not the ink's");
    }

    #[test]
    fn a_boundary_falls_before_each_grapheme_and_at_the_end() {
        let ab = metrics("ab", 20.0);
        let a = metrics("a", 20.0).advance;
        assert_eq!(
            ab.boundaries,
            [
                Boundary { offset: 0, x: 0.0 },
                Boundary { offset: 1, x: a },
                Boundary {
                    offset: 2,
                    x: ab.advance
                },
            ],
        );
    }

    #[test]
    fn an_accent_stays_with_its_letter() {
        // e and a combining acute (two bytes), then b.
        let accented = metrics("e\u{301}b", 20.0);
        assert_eq!(
            offsets(&accented),
            [0, 3, 4],
            "no caret between e and its accent"
        );
        let e = metrics("e", 20.0).advance;
        assert_eq!(accented.boundaries[0].x, 0.0, "the start");
        assert_eq!(accented.boundaries[1].x, e, "the accent takes no room");
    }

    #[test]
    fn right_to_left_text_starts_on_the_right() {
        // Two alefs, two bytes each. Inter has no Hebrew, so they're the missing glyph, but
        // they run right to left all the same.
        let alefs = metrics("\u{5d0}\u{5d0}", 20.0);
        let width = alefs.advance;
        assert!(width > 0.0, "the missing glyphs have width");
        assert_eq!(offsets(&alefs), [0, 2, 4], "in reading order");
        assert_eq!(carets(&alefs), [width, width / 2.0, 0.0], "from the right");
    }

    #[test]
    fn a_mark_in_right_to_left_text_stays_with_its_letter() {
        // An alef with a combining acute, then a bet: two bytes each.
        let marked = metrics("\u{5d0}\u{301}\u{5d1}", 20.0);
        let width = marked.advance;
        assert_eq!(offsets(&marked), [0, 4, 6], "no caret before the mark");
        assert_eq!(carets(&marked), [width, width / 2.0, 0.0], "from the right");
    }

    #[test]
    fn a_ligature_has_no_caret_inside() {
        // Inter draws "->" as one arrow.
        assert_eq!(shape_run(fonts(), "->", 20.0).glyphs.len(), 1, "one glyph");
        assert_eq!(offsets(&metrics("a->", 20.0)), [0, 1, 3]);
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
    fn empty_text_has_one_boundary() {
        let empty = metrics("", 12.0);
        assert_eq!(empty.advance, 0.0);
        assert_eq!(empty.boundaries, [Boundary { offset: 0, x: 0.0 }]);
    }

    #[test]
    fn a_size_the_frontends_wouldnt_draw_measures_as_nothing() {
        for size in [0.0, -12.0, f32::NAN, 2000.0] {
            assert_eq!(metrics("text", size), Metrics::default(), "{size}");
        }
        assert!(
            metrics("text", 1024.0).advance > 0.0,
            "the largest size draws"
        );
    }

    #[test]
    fn a_scale_shapes_at_the_scaled_size_and_gives_logical_pixels() {
        let at_1x = metrics("AVa", 20.0);
        for scale in [1.5, 2.0] {
            let scaled = measure_at("AVa", 20.0, scale);
            let close = |a: f32, b: f32| (a - b).abs() < 1e-4;
            assert!(close(scaled.advance, at_1x.advance), "advance at {scale}");
            assert!(close(scaled.ascent, at_1x.ascent), "ascent at {scale}");
            assert!(close(scaled.descent, at_1x.descent), "descent at {scale}");
            assert_eq!(offsets(&scaled), offsets(&at_1x), "offsets at {scale}");
            for (a, b) in carets(&scaled).into_iter().zip(carets(&at_1x)) {
                assert!(close(a, b), "boundary x at {scale}");
            }
        }
        // At scale 2, size 600 shapes at 1200 device pixels, past MAX_SIZE.
        assert_eq!(
            measure_at("text", 600.0, 2.0),
            Metrics::default(),
            "too large"
        );
        assert!(
            metrics("text", 600.0).advance > 0.0,
            "600 at scale 1 measures"
        );
    }

    #[test]
    fn extreme_scales_give_finite_or_default_metrics() {
        assert_eq!(
            measure_at("text", 16.0, f64::MAX),
            Metrics::default(),
            "huge"
        );
        let tiny = f64::MIN_POSITIVE;
        assert_eq!(measure_at("text", 16.0, tiny), Metrics::default(), "tiny");
        assert_eq!(measure_at("text", f32::MAX, tiny), Metrics::default());
        // A valid scaled size, 3 device pixels, but the logical advance overflows an f32.
        assert_eq!(
            measure_at("MMMMMM", 3e38, 1e-38),
            Metrics::default(),
            "overflowing logical advance"
        );
        for scale in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                measure_at("text", 16.0, scale),
                Metrics::default(),
                "{scale}"
            );
        }
    }
}
