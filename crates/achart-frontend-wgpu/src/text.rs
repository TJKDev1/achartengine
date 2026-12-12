//! Laying out text: shaping it into glyphs and placing their masks in the atlas.
//!
//! Text is shaped with harfrust, so it follows the font's kerning and ligature tables, and
//! right-to-left scripts run from the right. Each glyph is drawn into a coverage mask once per size and kept in
//! the [`Atlas`], and a line of text becomes one textured quad per glyph.
//!
//! The renderer ships one font, Inter Regular (`fonts/`), and draws all text in it. Plugins
//! never ship fonts (DESIGN §4.2).

mod atlas;
mod glyph;

#[cfg(test)]
pub(crate) use atlas::MAX_ATLAS_SIZE;
pub(crate) use atlas::{Atlas, AtlasRect, SOLID_TEXEL, largest_size};

use atlas::MAX_GROWTHS;

use core::fmt;
use std::collections::BTreeMap;

use achart_draw::{Point, Rect};
use harfrust::{Buffer, Direction, ShapeOptions, ShaperFont};
use skrifa::{Font, GlyphId};

/// The font every [`Command::Text`](achart_draw::Command::Text) is drawn in.
const INTER: &[u8] = include_bytes!("../fonts/Inter-Regular.ttf");

/// How many positions a glyph can start at between two whole pixels. Each position is drawn
/// on its own, so the spacing follows the font. Snapping every glyph to a whole pixel would
/// leave uneven gaps in small text.
const SUBPIXEL_STEPS: u8 = 4;

/// The largest size text is drawn at, in pixels per em. Glyphs much larger than this wouldn't
/// fit even in the largest atlas, and drawing one to find out takes seconds and gigabytes at
/// the sizes a broken draw list can ask for.
pub(crate) const MAX_SIZE: f32 = 1024.0;

/// Inter Regular, ready to shape and draw. `None` only if the file built into the crate isn't a
/// font, which the tests rule out.
pub(crate) fn inter() -> Option<Font> {
    Font::new(INTER, 0)
}

/// One glyph of laid-out text: where it goes on the surface and where its mask is in the atlas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GlyphQuad {
    /// The quad on the surface, in pixels, on whole pixels so each texel lands on one pixel.
    pub(crate) rect: Rect,
    /// The glyph's mask in the atlas, in texels.
    pub(crate) mask: AtlasRect,
}

/// The font, the atlas and the glyphs drawn into it so far.
pub(crate) struct Text {
    font: Font,
    atlas: Atlas,
    /// Every glyph drawn so far, with its place in the atlas. `None` for a glyph that has no
    /// ink, or is too large for the atlas at its largest, so it isn't drawn again.
    glyphs: BTreeMap<GlyphKey, Option<PlacedGlyph>>,
    /// Whether a glyph was left out because the atlas was full.
    overflowed: bool,
}

// skrifa's `Font` has no `Debug`, and the atlas's million bytes wouldn't help anyone reading it.
impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Text")
            .field("glyphs", &self.glyphs.len())
            .field("overflowed", &self.overflowed)
            .finish_non_exhaustive()
    }
}

/// A glyph drawn at one size and one subpixel position.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct GlyphKey {
    glyph: u32,
    /// The size in pixels per em, as the bits of its `f32`.
    size: u32,
    /// The pen position past a whole pixel, in steps of `1 / SUBPIXEL_STEPS` pixel.
    step: u8,
}

/// A glyph's mask in the atlas, and where it sits from the pen position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PlacedGlyph {
    mask: AtlasRect,
    left: i32,
    top: i32,
}

/// One shaped glyph, in pixels from the start of the text, y growing downward.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shaped {
    pub(crate) id: u32,
    pub(crate) x: f32,
    pub(crate) y: f32,
    /// How far the pen moves past it.
    pub(crate) advance: f32,
    /// The byte offset in the text of the grapheme, or ligature, the glyph belongs to.
    pub(crate) cluster: u32,
}

/// A run of shaped glyphs in visual order, left to right.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ShapedRun {
    pub(crate) glyphs: Vec<Shaped>,
    /// Whether the text runs right to left, so its first grapheme is on the right.
    pub(crate) right_to_left: bool,
}

impl Text {
    /// Text in Inter with an empty atlas, which may grow to `max_atlas_size` texels a side.
    /// `None` if the font doesn't load.
    pub(crate) fn new(max_atlas_size: u32) -> Option<Self> {
        Some(Self {
            font: inter()?,
            atlas: Atlas::new(max_atlas_size),
            glyphs: BTreeMap::new(),
            overflowed: false,
        })
    }

    /// The glyphs of `content` at `size` pixels per em, the first starting at `origin` on the
    /// baseline, in drawing order.
    ///
    /// Text gets no quads when its size isn't between 0 and [`MAX_SIZE`] or its origin isn't
    /// finite. Glyphs with no ink get no quad. A glyph that doesn't fit in the atlas is left out,
    /// and [`Self::take_overflowed`] says so.
    pub(crate) fn layout(&mut self, origin: Point, content: &str, size: f32) -> Vec<GlyphQuad> {
        // From the smallest normal `f32` up, which also rules out zero, negatives and NaN.
        let drawable = (f32::MIN_POSITIVE..=MAX_SIZE).contains(&size)
            && origin.x.is_finite()
            && origin.y.is_finite();
        if !drawable {
            return Vec::new();
        }
        let shaped = shape(&self.font, content, size);
        let mut quads = Vec::with_capacity(shaped.len());
        for glyph in shaped {
            let x = origin.x + glyph.x;
            let y = (origin.y + glyph.y).round();
            let whole_x = x.floor();
            let step = subpixel_step(x - whole_x);
            let key = GlyphKey {
                glyph: glyph.id,
                size: size.to_bits(),
                step,
            };
            if let Some(placed) = self.place(key) {
                quads.push(GlyphQuad {
                    rect: Rect {
                        x: whole_x + whole_pixels(placed.left),
                        y: y + whole_pixels(placed.top),
                        width: whole_pixels(placed.mask.width),
                        height: whole_pixels(placed.mask.height),
                    },
                    mask: placed.mask,
                });
            }
        }
        quads
    }

    /// Lays out one frame with `lay_out`, making room in the atlas until the frame's glyphs fit.
    ///
    /// When a glyph doesn't fit, the atlas grows and the frame is laid out again, because the
    /// quads laid out before point into the atlas at its old size. Once the atlas is as large
    /// as it may grow, it's emptied instead and the frame laid out again, so the glyphs this
    /// frame uses get the space and the ones only earlier frames used go. Glyphs that don't fit
    /// even then are left out of the frame.
    ///
    /// The loop is bounded by [`MAX_GROWTHS`] although `grow` stops at the largest size anyway,
    /// so a broken `grow` can't make a frame lay out forever. A frame is laid out at most
    /// `MAX_GROWTHS + 2` times.
    pub(crate) fn lay_out_frame<T>(&mut self, mut lay_out: impl FnMut(&mut Self) -> T) -> T {
        let mut frame = lay_out(self);
        for _ in 0..MAX_GROWTHS {
            if !self.overflowed || !self.atlas.grow() {
                break;
            }
            self.overflowed = false;
            frame = lay_out(self);
        }
        if self.take_overflowed() {
            self.clear();
            frame = lay_out(self);
            // Taking the flag keeps the next frame from emptying the atlas because of this one.
            self.take_overflowed();
        }
        frame
    }

    /// The atlas the glyphs' masks are in.
    pub(crate) const fn atlas(&self) -> &Atlas {
        &self.atlas
    }

    /// The atlas, for copying it to the GPU and for the tests to fill it.
    pub(crate) const fn atlas_mut(&mut self) -> &mut Atlas {
        &mut self.atlas
    }

    /// Whether a glyph was left out because the atlas was full, since the last time this was
    /// asked. Asking resets it.
    const fn take_overflowed(&mut self) -> bool {
        core::mem::replace(&mut self.overflowed, false)
    }

    /// Empties the atlas, so the glyphs drawn next get the space.
    fn clear(&mut self) {
        self.atlas.clear();
        self.glyphs.clear();
        self.overflowed = false;
    }

    /// Finds the glyph in the atlas, or draws it and adds it.
    fn place(&mut self, key: GlyphKey) -> Option<PlacedGlyph> {
        if let Some(placed) = self.glyphs.get(&key) {
            return *placed;
        }
        let shift = f32::from(key.step) / f32::from(SUBPIXEL_STEPS);
        let size = f32::from_bits(key.size);
        let mask = glyph::draw(&self.font, GlyphId::new(key.glyph), size, shift);
        // No ink, or too large for even an empty atlas at its largest: kept as `None`, so it
        // isn't drawn again.
        let atlas = &self.atlas;
        let Some(mask) = mask.filter(|mask| atlas.can_hold(mask.width, mask.height)) else {
            self.glyphs.insert(key, None);
            return None;
        };
        let Some(rect) = self.atlas.insert(mask.width, mask.height, &mask.coverage) else {
            // Not kept, so it's drawn again once the atlas has grown or been emptied.
            self.overflowed = true;
            return None;
        };
        let placed = PlacedGlyph {
            mask: rect,
            left: mask.left,
            top: mask.top,
        };
        self.glyphs.insert(key, Some(placed));
        Some(placed)
    }
}

/// Shapes `content` at `size` pixels per em. Text with no script of its own, such as digits,
/// runs left to right. Text the shaper rejects gets no glyphs.
fn shape(font: &Font, content: &str, size: f32) -> Vec<Shaped> {
    shape_run(font, content, size).glyphs
}

/// Shapes `content` as [`shape`] does, and says which way it runs.
pub(crate) fn shape_run(font: &Font, content: &str, size: f32) -> ShapedRun {
    let mut buffer = Buffer::new();
    buffer.push_str(content);
    buffer.guess_segment_properties();
    if buffer.direction() == Direction::Invalid {
        buffer.set_direction(Direction::LeftToRight);
    }
    let shaping_font = ShaperFont::new(font);
    if harfrust::shape(&shaping_font, &mut buffer, ShapeOptions::new()).is_err() {
        return ShapedRun::default();
    }
    let right_to_left = buffer.direction() == Direction::RightToLeft;
    // The shaper works in font units, and the font has `units_per_em` of them to the em.
    let scale = size / f32::from(font.units_per_em());
    // Text runs horizontally, so the pen only moves right, and only marks such as accents move
    // off the baseline. Font units grow upward, so a mark's offset up is a negative y.
    let mut pen = 0.0;
    let glyphs = buffer.glyph_infos().iter().zip(buffer.glyph_positions());
    let glyphs = glyphs
        .map(|(info, position)| {
            let advance = font_units(position.x_advance) * scale;
            let shaped = Shaped {
                id: info.glyph_id,
                x: pen + font_units(position.x_offset) * scale,
                y: -font_units(position.y_offset) * scale,
                advance,
                cluster: info.cluster,
            };
            pen += advance;
            shaped
        })
        .collect();
    ShapedRun {
        glyphs,
        right_to_left,
    }
}

/// The subpixel step nearest below `fraction`, a part of a pixel from 0 up to 1.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is clamped to 0 to SUBPIXEL_STEPS - 1 first"
)]
fn subpixel_step(fraction: f32) -> u8 {
    let steps = f32::from(SUBPIXEL_STEPS);
    (fraction * steps).floor().clamp(0.0, steps - 1.0) as u8
}

/// A distance in font units as an `f32`.
#[expect(
    clippy::cast_precision_loss,
    reason = "glyph positions are far below 2^24 font units, where f32 starts to round"
)]
const fn font_units(units: i32) -> f32 {
    units as f32
}

/// A whole number of pixels as an `f32`.
#[expect(
    clippy::cast_precision_loss,
    reason = "glyph masks and offsets are far below 2^24 pixels, where f32 starts to round"
)]
fn whole_pixels(pixels: impl Into<i64>) -> f32 {
    pixels.into() as f32
}

#[cfg(test)]
mod tests {
    use super::atlas::{MAX_ATLAS_SIZE, START_ATLAS_SIZE};

    /// The largest size of an atlas that can't grow.
    const NO_GROWTH: u32 = START_ATLAS_SIZE;
    use super::{
        GlyphQuad, SUBPIXEL_STEPS, Text, glyph, inter, largest_size, shape, subpixel_step,
        whole_pixels,
    };
    use crate::text::AtlasRect;
    use achart_draw::{Point, Rect};
    use skrifa::GlyphId;

    fn layout(content: &str, origin: Point, size: f32) -> Vec<GlyphQuad> {
        Text::new(MAX_ATLAS_SIZE)
            .unwrap()
            .layout(origin, content, size)
    }

    fn glyph_id(character: char) -> GlyphId {
        inter().unwrap().charmap().map_unicode(character).unwrap()
    }

    /// The coverage in `mask`, row by row.
    fn coverage_in(text: &mut Text, mask: AtlasRect) -> Vec<u8> {
        let size = text.atlas().size();
        let coverage = text.atlas().coverage();
        (mask.y..mask.y + mask.height)
            .flat_map(|row| {
                let start = (row * size + mask.x) as usize;
                coverage[start..start + mask.width as usize].to_vec()
            })
            .collect()
    }

    #[test]
    fn the_built_in_font_loads() {
        assert!(inter().is_some(), "Inter Regular is a font");
    }

    #[test]
    fn each_glyph_with_ink_gets_a_quad() {
        let quads = layout("a b", Point::new(10.0, 50.0), 16.0);
        assert_eq!(quads.len(), 2, "the space has no ink");
        let [a, b] = [quads[0].rect, quads[1].rect];
        assert!(a.x >= 10.0 && a.x < 12.0, "a starts at the origin");
        assert!(b.x > a.x + a.width, "b comes after a and the space");
        assert!(a.y < 50.0 && a.y + a.height <= 51.0, "on the baseline");
    }

    #[test]
    #[expect(
        clippy::float_cmp,
        reason = "quads are whole numbers of pixels, exact in f32"
    )]
    fn quads_sit_on_whole_pixels_and_match_their_masks() {
        for quad in layout("12.5%", Point::new(3.3, 20.7), 11.0) {
            let rect = quad.rect;
            assert_eq!(rect.x.fract(), 0.0, "{quad:?} x");
            assert_eq!(rect.y.fract(), 0.0, "{quad:?} y");
            assert_eq!(rect.width, whole_pixels(quad.mask.width), "{quad:?} width");
            assert_eq!(
                rect.height,
                whole_pixels(quad.mask.height),
                "{quad:?} height"
            );
        }
    }

    #[test]
    fn a_glyph_between_pixels_is_drawn_at_its_subpixel_step() {
        let mut text = Text::new(MAX_ATLAS_SIZE).unwrap();
        // A quarter of a pixel past 10 is the first step. The baseline rounds to 30.
        let quads = text.layout(Point::new(10.25, 30.4), "H", 20.0);
        let expected = glyph::draw(&inter().unwrap(), glyph_id('H'), 20.0, 0.25).unwrap();
        assert_ne!(expected.left, 0, "the H starts right of the pen");
        let [quad] = quads[..] else {
            panic!("one quad: {quads:?}")
        };
        assert_eq!(
            quad.rect,
            Rect {
                x: 10.0 + whole_pixels(expected.left),
                y: 30.0 + whole_pixels(expected.top),
                width: whole_pixels(expected.width),
                height: whole_pixels(expected.height),
            },
            "the mask's place from the pen"
        );
        assert_eq!(
            coverage_in(&mut text, quad.mask),
            expected.coverage,
            "drawn a quarter pixel right"
        );
    }

    #[test]
    #[expect(
        clippy::float_cmp,
        reason = "quads are whole numbers of pixels, exact in f32"
    )]
    fn marks_rise_over_capitals() {
        let accent = |base: char| {
            let quads = layout(&format!("{base}\u{301}"), Point::new(0.0, 100.0), 20.0);
            quads[1].rect
        };
        // Inter lifts the acute accent 372 units over a capital, 3.6 pixels at 20 pixels per em.
        assert_eq!(accent('H').y, accent('x').y - 4.0, "lifted, then rounded");
    }

    #[test]
    fn the_same_glyph_at_the_same_place_reuses_its_mask() {
        let mut text = Text::new(MAX_ATLAS_SIZE).unwrap();
        let first = text.layout(Point::new(0.0, 20.0), "8", 12.0);
        let again = text.layout(Point::new(40.0, 60.0), "8", 12.0);
        assert_eq!(first[0].mask, again[0].mask, "drawn once");
        let other_size = text.layout(Point::new(0.0, 20.0), "8", 13.0);
        assert_ne!(
            first[0].mask, other_size[0].mask,
            "each size drawn on its own"
        );
        let other_step = text.layout(Point::new(0.5, 20.0), "8", 12.0);
        assert_ne!(first[0].mask, other_step[0].mask, "each subpixel step too");
    }

    #[test]
    fn digits_run_left_to_right() {
        let xs: Vec<f32> = shape(&inter().unwrap(), "1234", 20.0)
            .iter()
            .map(|glyph| glyph.x)
            .collect();
        assert!(xs[0].abs() < f32::EPSILON, "the first glyph is at the pen");
        assert!(xs.windows(2).all(|pair| pair[0] < pair[1]), "{xs:?}");
    }

    #[test]
    fn right_to_left_text_is_laid_out_in_visual_order() {
        let font = inter().unwrap();
        // Hebrew sets the direction. Inter has no Hebrew letters, so the alef is the missing
        // glyph, and the A after it in the text is drawn left of it.
        let shaped = shape(&font, "\u{5d0}A", 20.0);
        assert_eq!(shaped.len(), 2, "two letters");
        assert_eq!(shaped[0].id, glyph_id('A').to_u32(), "the A comes first");
        assert!(shaped[0].x < shaped[1].x, "on the left");
    }

    #[test]
    fn positions_scale_from_font_units() {
        // Inter has 2048 units to the em, so at 4096 pixels per em a unit is two pixels. Its H
        // is 1522 units wide, and the accent sits 1009 units back from the pen and 372 up.
        let shaped = shape(&inter().unwrap(), "H\u{301}", 4096.0);
        let positions: Vec<[f32; 2]> = shaped.iter().map(|glyph| [glyph.x, glyph.y]).collect();
        assert_eq!(
            positions,
            [[0.0, 0.0], [2.0 * (1522.0 - 1009.0), -2.0 * 372.0]],
            "the H at the pen, the accent over it"
        );
        assert_eq!(
            shaped.first().map(|glyph| glyph.id),
            Some(glyph_id('H').to_u32())
        );
    }

    #[test]
    fn kerning_pulls_pairs_together() {
        let font = inter().unwrap();
        let second_glyph_x = |content: &str| shape(&font, content, 100.0)[1].x;
        // Inter kerns "AV" tighter than "AH".
        assert!(
            second_glyph_x("AV") < second_glyph_x("AH"),
            "the V tucks under the A"
        );
    }

    #[test]
    fn text_that_cant_be_placed_draws_nothing() {
        let cases = [
            (Point::new(0.0, 0.0), 0.0, "no size"),
            (Point::new(0.0, 0.0), -12.0, "a negative size"),
            (Point::new(0.0, 0.0), f32::NAN, "a size that isn't a number"),
            (Point::new(f32::INFINITY, 0.0), 12.0, "an infinite origin"),
            (
                Point::new(0.0, f32::NAN),
                12.0,
                "an origin that isn't a number",
            ),
        ];
        for (origin, size, case) in cases {
            assert!(layout("text", origin, size).is_empty(), "{case}");
        }
    }

    #[test]
    fn glyphs_too_large_for_the_atlas_are_skipped_without_overflowing() {
        let mut text = Text::new(NO_GROWTH).unwrap();
        // A vertical bar at 1000 pixels per em is about 1200 tall, more than an atlas that can't
        // grow holds.
        assert!(text.layout(Point::new(0.0, 0.0), "|", 1000.0).is_empty());
        assert!(!text.take_overflowed(), "clearing the atlas wouldn't help");
    }

    #[test]
    fn sizes_past_the_largest_draw_nothing() {
        let mut text = Text::new(MAX_ATLAS_SIZE).unwrap();
        // A full stop this size would fit in the atlas, so only the size limit stops it.
        assert!(text.layout(Point::new(0.0, 0.0), ".", 2000.0).is_empty());
        assert!(!text.take_overflowed(), "never tried");
    }

    #[test]
    fn a_full_atlas_overflows_until_cleared() {
        let mut text = Text::new(NO_GROWTH).unwrap();
        // Ten capitals from 60 to 100 pixels per em take far more than the atlas.
        for size in 60..100_u16 {
            text.layout(Point::new(0.0, 100.0), "ABCDEFGHIJ", f32::from(size));
        }
        assert!(text.take_overflowed(), "full");
        assert!(!text.take_overflowed(), "taken once");
        text.layout(Point::new(0.0, 100.0), "K", 99.0);
        assert!(text.take_overflowed(), "still full");
        text.clear();
        assert!(!text.take_overflowed(), "cleared");
        // The K didn't fit before, so only an emptied atlas has room for it.
        let quads = text.layout(Point::new(0.0, 100.0), "K", 99.0);
        assert_eq!(quads.len(), 1, "room again");
    }

    /// Fills what's left of the atlas with empty rows as wide as it.
    ///
    /// Each row takes at least one texel of height, so the atlas is full after `size` rows at
    /// most. The bound keeps a broken allocator from looping forever.
    fn fill_atlas(text: &mut Text) {
        let atlas = text.atlas_mut();
        let row = vec![0; atlas.size() as usize];
        let filled = (0..=atlas.size()).any(|_| atlas.insert(atlas.size(), 1, &row).is_none());
        assert!(
            filled,
            "the atlas should be full within {} rows",
            atlas.size()
        );
    }

    #[test]
    fn a_frame_that_doesnt_fit_grows_the_atlas_and_keeps_its_glyphs() {
        let mut text = Text::new(MAX_ATLAS_SIZE).unwrap();
        let origin = Point::new(0.0, 100.0);
        let eight = text.layout(origin, "8", 12.0)[0].mask;
        fill_atlas(&mut text);
        let quads = text.lay_out_frame(|text| text.layout(origin, "K", 99.0));
        assert_eq!(quads.len(), 1, "the K fits once the atlas has grown");
        assert_eq!(text.atlas().size(), 2 * START_ATLAS_SIZE, "doubled");
        assert!(
            quads[0].mask.x >= START_ATLAS_SIZE,
            "in the new space beside the last row"
        );
        assert_eq!(text.glyphs.len(), 2, "the 8 and the K");
        assert_eq!(
            text.layout(origin, "8", 12.0)[0].mask,
            eight,
            "the 8 stays where it was"
        );
        assert!(!text.take_overflowed(), "nothing left out");
    }

    #[test]
    fn a_frame_grows_the_atlas_as_often_as_it_needs() {
        let mut text = Text::new(MAX_ATLAS_SIZE).unwrap();
        fill_atlas(&mut text);
        text.atlas_mut().grow();
        fill_atlas(&mut text);
        let quads = text.lay_out_frame(|text| text.layout(Point::new(0.0, 100.0), "K", 99.0));
        assert_eq!(quads.len(), 1, "drawn");
        assert_eq!(text.atlas().size(), MAX_ATLAS_SIZE, "doubled twice");
    }

    #[test]
    fn an_atlas_that_cant_grow_drops_glyphs_the_frame_doesnt_use() {
        let mut text = Text::new(largest_size(2048)).unwrap();
        let origin = Point::new(0.0, 100.0);
        text.layout(origin, "8", 12.0);
        fill_atlas(&mut text);
        text.atlas_mut().grow();
        fill_atlas(&mut text);
        let quads = text.lay_out_frame(|text| text.layout(origin, "K", 99.0));
        assert_eq!(quads.len(), 1, "the K fits once the atlas is emptied");
        assert_eq!(text.atlas().size(), 2048, "no larger than the device takes");
        assert_eq!(text.glyphs.len(), 1, "the 8 went, only the K is left");
        assert_eq!(quads[0].mask.y, 0, "at the top of the emptied atlas");
    }

    #[test]
    fn a_frame_too_large_for_an_atlas_that_cant_grow_leaves_glyphs_out() {
        let mut text = Text::new(NO_GROWTH).unwrap();
        let origin = Point::new(0.0, 100.0);
        // Ten capitals from 60 to 100 pixels per em take far more than the atlas.
        let quads = text.lay_out_frame(|text| {
            (60..100_u16)
                .flat_map(|size| text.layout(origin, "ABCDEFGHIJ", f32::from(size)))
                .collect::<Vec<_>>()
        });
        assert!(!quads.is_empty(), "the glyphs that fit draw");
        assert!(quads.len() < 400, "the rest are left out");
        assert!(!text.take_overflowed(), "the next frame starts afresh");
    }

    #[test]
    fn debug_output_counts_the_glyphs() {
        let mut text = Text::new(MAX_ATLAS_SIZE).unwrap();
        text.layout(Point::new(0.0, 20.0), "ab", 12.0);
        assert_eq!(
            format!("{text:?}"),
            "Text { glyphs: 2, overflowed: false, .. }"
        );
    }

    #[test]
    fn subpixel_steps_round_down() {
        let steps = f32::from(SUBPIXEL_STEPS);
        assert_eq!(subpixel_step(0.0), 0, "a whole pixel");
        assert_eq!(
            subpixel_step(0.99 / steps),
            0,
            "just short of the first step"
        );
        assert_eq!(subpixel_step(1.0 / steps), 1, "the first step");
        assert_eq!(
            subpixel_step(0.999),
            SUBPIXEL_STEPS - 1,
            "just short of a pixel"
        );
        assert_eq!(subpixel_step(1.0), SUBPIXEL_STEPS - 1, "clamped");
    }
}
