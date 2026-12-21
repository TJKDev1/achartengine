//! Laying out text: placing glyphs with `achart-text` and their masks in the atlas.
//!
//! `achart-text` shapes the text and draws each glyph into a coverage mask. Each mask is drawn
//! once per font, glyph, size and subpixel step and kept in the [`Atlas`], and a line of text becomes
//! one textured quad per glyph.

mod atlas;

#[cfg(test)]
pub(crate) use atlas::MAX_ATLAS_SIZE;
pub(crate) use atlas::{Atlas, AtlasRect, SOLID_TEXEL, largest_size};

use atlas::MAX_GROWTHS;

use core::fmt;
use std::collections::BTreeMap;
use std::sync::Arc;

use achart_draw::text::Run;
use achart_draw::theme::Theme;

use achart_draw::{Point, Rect};
use achart_text::{FontId, FontRegistry, FontSelection, GlyphKey, PreparedFont};

/// One glyph of laid-out text: where it goes on the surface and where its mask is in the atlas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GlyphQuad {
    /// The quad on the surface, in pixels, on whole pixels so each texel lands on one pixel.
    pub(crate) rect: Rect,
    /// The glyph's mask in the atlas, in texels.
    pub(crate) mask: AtlasRect,
}

/// Labels often share a face even when their contents and sizes differ. Keep
/// recent matches with their registry so replacing it drops all old selections.
pub(crate) struct Selections {
    pub(crate) registry: Arc<FontRegistry>,
    recent: Vec<Match>,
}

struct Match {
    families: Vec<String>,
    weight: u16,
    selection: Arc<FontSelection>,
}

impl Selections {
    pub(crate) fn new(registry: Arc<FontRegistry>) -> Self {
        Self {
            registry,
            recent: Vec::new(),
        }
    }

    pub(crate) fn replace(&mut self, registry: Arc<FontRegistry>) -> bool {
        if Arc::ptr_eq(&self.registry, &registry) {
            return false;
        }
        *self = Self::new(registry);
        true
    }

    pub(crate) fn select(&mut self, theme: &Theme, run: &Run<'_>) -> Arc<FontSelection> {
        let families = theme.families(&run.font);
        let weight = theme.weight(run.weight);
        if let Some(found) = self
            .recent
            .iter()
            .rev()
            .find(|entry| entry.weight == weight && entry.families == families)
        {
            return Arc::clone(&found.selection);
        }
        let selection = Arc::new(self.registry.select(families, weight));
        // Bound memory even when every command supplies different resolved names.
        if self.recent.len() == 8 {
            self.recent.remove(0);
        }
        self.recent.push(Match {
            families: families.to_vec(),
            weight,
            selection: Arc::clone(&selection),
        });
        selection
    }
}

/// The fonts, the atlas and the glyphs drawn into it so far.
pub(crate) struct Text {
    fonts: Selections,
    /// Missing names for this frame, shared by all atlas retries and reset on registry change.
    missing: Vec<String>,
    atlas: Atlas,
    /// Every glyph drawn so far, with its place in the atlas. `None` for a glyph that has no
    /// ink, or is too large for the atlas at its largest, so it isn't drawn again.
    glyphs: BTreeMap<(FontId, GlyphKey), Option<AtlasGlyph>>,
    /// Whether a glyph was left out because the atlas was full.
    overflowed: bool,
}

// The atlas's million bytes wouldn't help anyone reading it.
impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Text")
            .field("glyphs", &self.glyphs.len())
            .field("overflowed", &self.overflowed)
            .finish_non_exhaustive()
    }
}

/// A glyph's mask in the atlas, and where it sits from the pen position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AtlasGlyph {
    mask: AtlasRect,
    left: i32,
    top: i32,
}

impl Text {
    /// A registry seeded with bundled Inter and an empty atlas that may grow to
    /// `max_atlas_size` texels a side.
    /// `None` if the font doesn't load.
    pub(crate) fn new(max_atlas_size: u32) -> Option<Self> {
        Some(Self {
            fonts: Selections::new(Arc::new(FontRegistry::new()?)),
            missing: Vec::new(),
            atlas: Atlas::new(max_atlas_size),
            glyphs: BTreeMap::new(),
            overflowed: false,
        })
    }

    pub(crate) fn set_fonts(&mut self, fonts: Arc<FontRegistry>) {
        if self.fonts.replace(fonts) {
            self.missing.clear();
            self.clear();
        }
    }

    pub(crate) fn missing_families(&self) -> &[String] {
        &self.missing
    }

    #[cfg(test)]
    pub(crate) fn layout(&mut self, origin: Point, content: &str, size: f32) -> Vec<GlyphQuad> {
        // Atlas tests use regular weight (400) and no requested families to reach bundled Inter.
        let selection = self.fonts.registry.select(&[], 400);
        self.layout_selected(origin, content, size, &selection)
    }

    /// Places a run in device pixels with `origin` at the start of the baseline.
    /// Each glyph uses the face that supplied its outline. Glyphs without ink advance
    /// the pen but produce no quad, as do masks too large for the largest atlas.
    /// If a mask could fit but the atlas is full, omit its quad and flag the overflow
    /// for [`Self::take_overflowed`] so the frame can be laid out again.
    pub(crate) fn layout_run(
        &mut self,
        origin: Point,
        run: &Run<'_>,
        theme: &Theme,
    ) -> Vec<GlyphQuad> {
        let selection = self.fonts.select(theme, run);
        for name in selection.missing_families() {
            if !self.missing.contains(name) {
                self.missing.push(name.clone());
            }
        }
        self.layout_selected(origin, run.content, run.size, &selection)
    }

    fn layout_selected(
        &mut self,
        origin: Point,
        content: &str,
        size: f32,
        selection: &FontSelection,
    ) -> Vec<GlyphQuad> {
        let glyphs = selection.place(origin, content, size);
        let mut quads = Vec::with_capacity(glyphs.len());
        for (font, glyph) in glyphs {
            if let Some(in_atlas) = self.atlas_glyph(font, glyph.key) {
                quads.push(GlyphQuad {
                    rect: Rect {
                        x: glyph.x + whole_pixels(in_atlas.left),
                        y: glyph.y + whole_pixels(in_atlas.top),
                        width: whole_pixels(in_atlas.mask.width),
                        height: whole_pixels(in_atlas.mask.height),
                    },
                    mask: in_atlas.mask,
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
        self.missing.clear();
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
    fn atlas_glyph(&mut self, font: &PreparedFont, key: GlyphKey) -> Option<AtlasGlyph> {
        let cache_key = (font.id(), key);
        if let Some(in_atlas) = self.glyphs.get(&cache_key) {
            return *in_atlas;
        }
        let mask = font.draw(key);
        // No ink, or too large for even an empty atlas at its largest: kept as `None`, so it
        // isn't drawn again.
        let atlas = &self.atlas;
        let Some(mask) = mask.filter(|mask| atlas.can_hold(mask.width, mask.height)) else {
            self.glyphs.insert(cache_key, None);
            return None;
        };
        let Some(rect) = self.atlas.insert(mask.width, mask.height, &mask.coverage) else {
            // Not kept, so it's drawn again once the atlas has grown or been emptied.
            self.overflowed = true;
            return None;
        };
        let in_atlas = AtlasGlyph {
            mask: rect,
            left: mask.left,
            top: mask.top,
        };
        self.glyphs.insert(cache_key, Some(in_atlas));
        Some(in_atlas)
    }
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
    use super::{GlyphQuad, Text, largest_size, whole_pixels};
    use crate::text::AtlasRect;
    use achart_draw::{Point, Rect};
    use achart_text::{Inter, PreparedFont};

    #[test]
    fn selections_reuse_faces_across_labels_and_evict_the_oldest_match() {
        use std::sync::Arc;

        use achart_draw::Weight;
        use achart_draw::text::Run;
        use achart_draw::theme::{FontToken, Theme};

        let mut text = Text::new(MAX_ATLAS_SIZE).unwrap();
        let theme = Theme::default();
        let mut run = Run {
            content: "100",
            size: 12.0,
            font: FontToken::Ui.into(),
            weight: Weight::Number(400),
        };
        let first = text.fonts.select(&theme, &run);
        run.content = "200";
        run.size = 16.0;
        run.font = theme.font(FontToken::Ui);
        assert!(Arc::ptr_eq(&first, &text.fonts.select(&theme, &run)));
        run.font = FontToken::Mono.into();
        assert_eq!(text.fonts.select(&theme, &run).missing_families(), ["mono"]);
        run.font = FontToken::Ui.into();
        for weight in [100, 200, 300, 500, 600, 700, 800] {
            run.weight = Weight::Number(weight);
            assert!(!Arc::ptr_eq(&first, &text.fonts.select(&theme, &run)));
        }
        assert_eq!(text.fonts.recent.len(), 8);
        run.weight = Weight::Number(400);
        assert!(!Arc::ptr_eq(&first, &text.fonts.select(&theme, &run)));
    }

    fn layout(content: &str, origin: Point, size: f32) -> Vec<GlyphQuad> {
        Text::new(MAX_ATLAS_SIZE)
            .unwrap()
            .layout(origin, content, size)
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
    fn glyphs_with_and_without_ink_are_cached_per_font() {
        let inter = Inter::new().unwrap();
        let bundled = inter.prepared();
        let bytes = include_bytes!("../../achart-text/fonts/Inter-Regular.ttf");
        let supplied = PreparedFont::from_bytes(bytes.to_vec(), 0).unwrap();
        assert_ne!(bundled.id(), supplied.id());

        // Only bundled Inter hints the zero at 10 pixels.
        let [zero, space] = bundled.place(Point::new(0.25, 16.0), "0 ", 10.0)[..] else {
            panic!("one digit and a space")
        };
        assert_ne!(bundled.draw(zero.key), supplied.draw(zero.key));
        let mut text = Text::new(NO_GROWTH).unwrap();
        for font in [bundled, &supplied, bundled] {
            let glyph = text.atlas_glyph(font, zero.key).unwrap();
            assert_eq!(
                coverage_in(&mut text, glyph.mask),
                font.draw(zero.key).unwrap().coverage
            );
            assert_eq!(text.atlas_glyph(font, space.key), None);
            assert_eq!(text.glyphs.get(&(font.id(), space.key)), Some(&None));
        }
        assert_eq!(text.glyphs.len(), 4);
        text.clear();
        assert!(text.glyphs.is_empty());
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
        let font = Inter::new().unwrap();
        let [glyph] = font.place(Point::new(10.25, 30.4), "H", 20.0)[..] else {
            panic!("one glyph")
        };
        assert_eq!(glyph.key.step, 1, "a quarter pixel right");
        let expected = font.draw(glyph.key).unwrap();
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
}
