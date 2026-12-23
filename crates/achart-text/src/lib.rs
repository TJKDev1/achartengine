//! Native text shaped with harfrust and drawn into coverage masks with zeno (ADR 0007).
//!
//! [`PreparedFont`] measures and draws one font instance. Both native frontends draw from
//! a [`FontRegistry`], which starts with the built-in [`Inter`] faces and takes the app's fonts
//! too. The wgpu frontend copies masks into its glyph atlas and `achart-render-cpu` blends them into its pixmap.
//! Plugins never ship fonts (DESIGN §4.2).

#[cfg(test)]
mod fallback_tests;
mod glyph;
mod measure;
mod registry;
mod shape;
#[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
pub mod system;

pub use glyph::GlyphMask;
pub use registry::{FontRegistry, FontSelection};

use core::fmt;
use core::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};

use achart_draw::Point;
use achart_draw::text::{Metrics, Run};
use skrifa::{Font, GlyphId};

use shape::PreparedFace;

/// The built-in Inter Regular face.
const INTER: &[u8] = include_bytes!("../fonts/Inter-Regular.ttf");

/// The built-in Inter Medium face, from the same release.
const INTER_MEDIUM: &[u8] = include_bytes!("../fonts/Inter-Medium.ttf");

/// The built-in Inter SemiBold face, from the same release.
const INTER_SEMIBOLD: &[u8] = include_bytes!("../fonts/Inter-SemiBold.ttf");

/// How many positions a glyph can start at between two whole pixels. Each position is drawn
/// on its own, so the spacing follows the font. Snapping every glyph to a whole pixel would
/// leave uneven gaps in small text.
pub const SUBPIXEL_STEPS: u8 = 4;

/// The largest size text is drawn at, in pixels per em. Glyphs much larger than this wouldn't
/// fit even in the wgpu frontend's largest atlas, and drawing one to find out takes seconds and
/// gigabytes at the sizes a broken draw list can ask for.
pub const MAX_SIZE: f32 = 1024.0;

/// A built-in Inter face, Regular, Medium or SemiBold, ready to shape, measure and draw.
#[derive(Clone)]
pub struct Inter {
    font: &'static PreparedFont,
}

/// One font instance and its shaping plans. Clones share both.
#[derive(Clone)]
pub struct PreparedFont {
    face: Arc<PreparedFace>,
    id: FontId,
}

/// A process-local cache key for one [`PreparedFont`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FontId(u64);

impl FontId {
    const INTER: Self = Self(0);
    const INTER_SEMIBOLD: Self = Self(1);
    const INTER_MEDIUM: Self = Self(2);
    const BUILT_IN: [Self; 3] = [Self::INTER, Self::INTER_SEMIBOLD, Self::INTER_MEDIUM];
    /// The id of the first font that isn't built in.
    const FIRST_SUPPLIED: u64 = 3;
}

impl fmt::Debug for PreparedFont {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedFont")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

// skrifa's `Font` has no `Debug`, and its bytes wouldn't help anyone reading it.
impl fmt::Debug for Inter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Inter").finish_non_exhaustive()
    }
}

/// A mask key within one font. Cache it alongside [`FontId`] when drawing several fonts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GlyphKey {
    /// The glyph's id in the font.
    pub glyph: u32,
    /// The size in pixels per em, as the bits of its `f32`, so keys compare exactly.
    pub size: u32,
    /// The pen position past a whole pixel, in steps of `1 / SUBPIXEL_STEPS` pixel.
    pub step: u8,
}

/// Where one glyph of a run goes: its pen position on whole pixels, and the mask to draw there.
///
/// The mask's top-left corner lands at `x + left` and `y + top`, from its [`GlyphMask`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacedGlyph {
    /// Which mask to draw: the glyph, its size and its subpixel step.
    pub key: GlyphKey,
    /// The pen position rounded down to a whole pixel. The rest of it is in `key.step`.
    pub x: f32,
    /// The baseline under the glyph, rounded to a whole pixel.
    pub y: f32,
}

impl Inter {
    /// Inter Regular. `None` only if the file built into the crate isn't a font, which the
    /// tests rule out.
    #[must_use]
    pub fn new() -> Option<Self> {
        static FONT: LazyLock<Option<PreparedFont>> =
            LazyLock::new(|| PreparedFont::built_in(INTER, FontId::INTER));
        Some(Self {
            font: FONT.as_ref()?,
        })
    }

    /// Inter Medium, weight 500. `None` only if the file built into the crate isn't a font,
    /// which the tests rule out.
    #[must_use]
    pub fn medium() -> Option<Self> {
        static FONT: LazyLock<Option<PreparedFont>> =
            LazyLock::new(|| PreparedFont::built_in(INTER_MEDIUM, FontId::INTER_MEDIUM));
        Some(Self {
            font: FONT.as_ref()?,
        })
    }

    /// Inter SemiBold, weight 600. `None` only if the file built into the crate isn't a font,
    /// which the tests rule out.
    #[must_use]
    pub fn semibold() -> Option<Self> {
        static FONT: LazyLock<Option<PreparedFont>> =
            LazyLock::new(|| PreparedFont::built_in(INTER_SEMIBOLD, FontId::INTER_SEMIBOLD));
        Some(Self {
            font: FONT.as_ref()?,
        })
    }

    /// The shared built-in instance, for use alongside caller-supplied fonts.
    #[must_use]
    pub fn prepared(&self) -> &'static PreparedFont {
        self.font
    }

    /// Places glyphs in this face. See [`PreparedFont::place`] for units and limits.
    #[must_use]
    pub fn place(&self, origin: Point, content: &str, size: f32) -> Vec<PlacedGlyph> {
        self.font.place(origin, content, size)
    }

    /// Draws a glyph of this face as described by [`PreparedFont::draw`].
    #[must_use]
    pub fn draw(&self, key: GlyphKey) -> Option<GlyphMask> {
        self.font.draw(key)
    }

    /// Measures a run in this face. See [`PreparedFont::measure`] for units and limits.
    #[must_use]
    pub fn measure(&self, run: &Run<'_>, scale: f64) -> Metrics {
        self.font.measure(run, scale)
    }
}

impl PreparedFont {
    fn built_in(bytes: &'static [u8], id: FontId) -> Option<Self> {
        Some(Self {
            face: Arc::new(PreparedFace::new(Font::new(bytes, 0)?)),
            id,
        })
    }

    /// Prepares an owned font, such as one returned by `system::Face::load`.
    ///
    /// Each call assigns a fresh [`FontId`], even for the same font bytes. Prepare once
    /// per face and variation setting, then clone to share plans and cache entries.
    #[must_use]
    pub fn new(font: Font) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(FontId::FIRST_SUPPLIED);
        Self {
            face: Arc::new(PreparedFace::new(font)),
            id: FontId(NEXT.fetch_add(1, Ordering::Relaxed)),
        }
    }

    /// Prepares a font from an owned file, with a fresh [`FontId`].
    ///
    /// Use the zero-based face index for a collection or 0 for a single font.
    /// Returns `None` if the face cannot be opened at that index.
    #[must_use]
    pub fn from_bytes(bytes: Vec<u8>, index: u32) -> Option<Self> {
        Font::new(bytes, index).map(Self::new)
    }

    /// The cache key shared by all clones of this instance.
    #[must_use]
    pub fn id(&self) -> FontId {
        self.id
    }

    /// The glyphs of `content` at `size` pixels per em, the first starting at `origin` on the
    /// baseline, in drawing order.
    ///
    /// Text with a size outside 0 to [`MAX_SIZE`], or an origin that isn't finite, has no
    /// glyphs. So does text the shaper rejects. Text with no script of its own, such as
    /// digits, runs left to right.
    #[must_use]
    pub fn place(&self, origin: Point, content: &str, size: f32) -> Vec<PlacedGlyph> {
        place(
            std::slice::from_ref(self),
            origin,
            content,
            size,
            |_, glyph| glyph,
        )
    }

    /// The coverage mask of the glyph `key` names. `None` for a glyph with no ink, such as a
    /// space, or one the font can't draw. Use the same instance that placed the glyph.
    /// Only the built-in Inter faces use automatic hinting, at 10, 11 and 12 device pixels per em.
    /// Invalid sizes and masks wider or taller than 4096 pixels return `None`.
    #[must_use]
    pub fn draw(&self, key: GlyphKey) -> Option<GlyphMask> {
        let shift = f32::from(key.step) / f32::from(SUBPIXEL_STEPS);
        let size = f32::from_bits(key.size);
        if !(f32::MIN_POSITIVE..=MAX_SIZE).contains(&size) {
            return None;
        }
        glyph::draw(self, GlyphId::new(key.glyph), size, shift)
    }

    /// Measures `run` as it is drawn at `scale` device pixels per logical pixel, returning
    /// metrics in logical pixels (ADR 0063).
    ///
    /// This instance supplies the face and weight regardless of the run's tokens.
    /// The run is shaped at its size times `scale`, as a frontend draws it. The boundaries are
    /// the shaper's clusters, so the caret can't stand inside a ligature (#362). A run whose
    /// scaled size is outside 0 to [`MAX_SIZE`], or whose metrics aren't finite, measures as
    /// `Metrics::default()`. Text the shaper rejects measures as empty, with boundaries at its
    /// start and end.
    #[must_use]
    pub fn measure(&self, run: &Run<'_>, scale: f64) -> Metrics {
        measure::measure(std::slice::from_ref(self), run, scale)
    }
}

impl FontSelection {
    /// Places text in visual order with the font that draws each glyph.
    ///
    /// Call `font.draw(glyph.key)` and cache by `(font.id(), glyph.key)`.
    /// Units and limits match [`PreparedFont::place`].
    #[must_use]
    pub fn place(
        &self,
        origin: Point,
        content: &str,
        size: f32,
    ) -> Vec<(&PreparedFont, PlacedGlyph)> {
        place(self.fonts(), origin, content, size, |font, glyph| {
            (font, glyph)
        })
    }

    /// Measures with the same cluster fallback as [`Self::place`]. The selection supplies
    /// the families and weight. Ascent and descent span the fonts used, or the first font
    /// for empty text. Units and limits match [`PreparedFont::measure`].
    #[must_use]
    pub fn measure(&self, run: &Run<'_>, scale: f64) -> Metrics {
        measure::measure(self.fonts(), run, scale)
    }
}

fn place<'a, T>(
    fonts: &'a [PreparedFont],
    origin: Point,
    content: &str,
    size: f32,
    emit: impl Fn(&'a PreparedFont, PlacedGlyph) -> T,
) -> Vec<T> {
    // From the smallest normal `f32` up, which also rules out zero, negatives and NaN.
    let drawable = (f32::MIN_POSITIVE..=MAX_SIZE).contains(&size)
        && origin.x.is_finite()
        && origin.y.is_finite();
    if !drawable {
        return Vec::new();
    }
    let shaped = shape::shape_run(fonts, content, size);
    shaped
        .glyphs
        .into_iter()
        .map(|glyph| {
            let x = origin.x + glyph.x;
            let whole_x = x.floor();
            let placed = PlacedGlyph {
                key: GlyphKey {
                    glyph: glyph.id,
                    size: size.to_bits(),
                    step: subpixel_step(x - whole_x),
                },
                x: whole_x,
                y: (origin.y + glyph.y).round(),
            };
            emit(glyph.font, placed)
        })
        .collect()
}

/// The subpixel step nearest below `fraction`, a part of a pixel from 0 up to 1.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is clamped to 0 to SUBPIXEL_STEPS - 1 first"
)]
fn subpixel_step(fraction: f32) -> u8 {
    let steps = f32::from(SUBPIXEL_STEPS);
    (fraction * steps).floor().max(0.0).min(steps - 1.0) as u8
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::float_cmp,
        reason = "pen positions are whole pixels, exact in f32"
    )]

    use achart_draw::Point;
    use achart_draw::text::Run;
    use achart_draw::theme::{FontToken, WeightToken};

    use skrifa::Font;

    use super::{GlyphKey, INTER, Inter, PlacedGlyph, PreparedFont, SUBPIXEL_STEPS, subpixel_step};

    fn inter() -> Inter {
        Inter::new().unwrap()
    }

    fn glyph_id(character: char) -> u32 {
        inter()
            .prepared()
            .face
            .font()
            .charmap()
            .map_unicode(character)
            .unwrap()
            .to_u32()
    }

    #[test]
    fn the_built_in_fonts_load() {
        assert!(Inter::new().is_some(), "Inter Regular is a font");
        assert!(Inter::medium().is_some(), "Inter Medium is a font");
        assert!(Inter::semibold().is_some(), "Inter SemiBold is a font");
        assert_eq!(format!("{:?}", inter()), "Inter { .. }");
    }

    #[test]
    fn a_heavier_face_draws_and_measures_wider_on_the_same_line() {
        let faces = [
            inter(),
            Inter::medium().unwrap(),
            Inter::semibold().unwrap(),
        ];
        let run = Run {
            content: "Settings",
            size: 20.0,
            font: FontToken::Ui.into(),
            weight: WeightToken::Strong.into(),
        };
        // A stem is thicker in a heavier face, so its mask has more ink.
        let ink = |face: &Inter| {
            let placed = face.place(Point::new(0.0, 0.0), "l", 20.0);
            let mask = face.draw(placed[0].key).unwrap();
            mask.coverage.into_iter().map(u32::from).sum::<u32>()
        };
        for pair in faces.windows(2) {
            let (lighter, heavier) = (&pair[0], &pair[1]);
            assert_ne!(lighter.prepared().id(), heavier.prepared().id());
            let (lighter_line, heavier_line) =
                (lighter.measure(&run, 1.0), heavier.measure(&run, 1.0));
            assert!(
                heavier_line.advance > lighter_line.advance,
                "{heavier_line:?} {lighter_line:?}"
            );
            assert_eq!(heavier_line.ascent, lighter_line.ascent, "ascent");
            assert_eq!(heavier_line.descent, lighter_line.descent, "descent");
            assert!(ink(heavier) > ink(lighter));
        }
    }

    #[test]
    fn preparing_bytes_requires_a_readable_face_at_the_requested_index() {
        assert!(PreparedFont::from_bytes(INTER.to_vec(), 0).is_some());
        assert!(PreparedFont::from_bytes(INTER.to_vec(), 1).is_none());
        assert!(PreparedFont::from_bytes(vec![0; 32], 0).is_none());
    }

    #[test]
    fn each_preparation_has_its_own_id_shared_by_clones() {
        let prepare = || PreparedFont::new(Font::new(INTER, 0).unwrap());
        let font = prepare();
        assert_ne!(font.id(), inter().prepared().id());
        assert_ne!(font.id(), Inter::medium().unwrap().prepared().id());
        assert_ne!(font.id(), Inter::semibold().unwrap().prepared().id());
        assert_ne!(font.id(), prepare().id());
        assert_eq!(font.id(), font.clone().id());
        assert_eq!(
            format!("{font:?}"),
            format!("PreparedFont {{ id: {:?}, .. }}", font.id())
        );
    }

    #[test]
    fn caller_supplied_inter_matches_bundled_measurement_and_placement() {
        let font = PreparedFont::new(Font::new(INTER, 0).unwrap());
        let run = Run {
            content: "203.45",
            size: 8.0,
            font: FontToken::Ui.into(),
            weight: WeightToken::Text.into(),
        };
        let origin = Point::new(10.25, 30.0);
        assert_eq!(font.measure(&run, 1.5), inter().measure(&run, 1.5));
        assert_eq!(
            font.place(origin, run.content, 12.0),
            inter().place(origin, run.content, 12.0)
        );
    }

    #[test]
    fn a_glyph_between_pixels_is_placed_at_its_subpixel_step() {
        // A quarter of a pixel past 10 is the first step. The baseline rounds to 30.
        let placed = inter().place(Point::new(10.25, 30.4), "H", 20.0);
        assert_eq!(
            placed,
            [PlacedGlyph {
                key: GlyphKey {
                    glyph: glyph_id('H'),
                    size: 20.0_f32.to_bits(),
                    step: 1,
                },
                x: 10.0,
                y: 30.0,
            }]
        );
    }

    #[test]
    fn glyphs_follow_the_pen_on_whole_pixels() {
        let placed = inter().place(Point::new(3.3, 20.7), "12.5%", 11.0);
        assert_eq!(placed.len(), 5, "one glyph a character");
        for glyph in &placed {
            assert_eq!(glyph.x.fract(), 0.0, "{glyph:?} x");
            assert_eq!(glyph.y, 21.0, "{glyph:?} on the rounded baseline");
        }
        assert!(
            placed.windows(2).all(|pair| pair[0].x < pair[1].x),
            "left to right: {placed:?}"
        );
        assert_eq!(placed[0].x, 3.0, "the first glyph at the origin");
    }

    #[test]
    fn marks_rise_over_capitals() {
        let accent =
            |base: char| inter().place(Point::new(0.0, 100.0), &format!("{base}\u{301}"), 20.0)[1];
        // Inter lifts the acute accent 372 units over a capital, 3.6 pixels at 20 pixels per em.
        assert_eq!(accent('H').y, 96.0, "lifted, then rounded");
        assert_eq!(accent('x').y, 100.0, "on the baseline over a small letter");
    }

    #[test]
    fn text_that_cant_be_placed_has_no_glyphs() {
        let cases = [
            (Point::new(0.0, 0.0), 0.0, "no size"),
            (Point::new(0.0, 0.0), -12.0, "a negative size"),
            (Point::new(0.0, 0.0), f32::NAN, "a size that isn't a number"),
            (Point::new(0.0, 0.0), 2000.0, "past the largest size"),
            (Point::new(f32::INFINITY, 0.0), 12.0, "an infinite origin"),
            (
                Point::new(0.0, f32::NAN),
                12.0,
                "an origin that isn't a number",
            ),
        ];
        for (origin, size, case) in cases {
            assert!(inter().place(origin, "text", size).is_empty(), "{case}");
        }
        assert_eq!(
            inter().place(Point::new(0.0, 0.0), ".", 1024.0).len(),
            1,
            "the largest size draws"
        );
    }

    #[test]
    fn prices_measure_to_the_same_width_and_end_at_the_next_glyph() {
        let font = inter();
        let run = |content| Run {
            content,
            size: 20.0,
            font: FontToken::Ui.into(),
            weight: WeightToken::Text.into(),
        };
        for scale in [1.0_f32, 1.5, 2.0] {
            let width = font.measure(&run("111.11"), f64::from(scale)).advance;
            assert!(width > 0.0, "scale {scale}");
            for price in ["111.11", "888.88", "203.45"] {
                let measured = font.measure(&run(price), f64::from(scale));
                assert_eq!(measured.advance, width, "{price} at {scale}");
                // The H marks the end of the price on the renderer's subpixel grid.
                let placed = font.place(Point::new(0.0, 0.0), &format!("{price}H"), 20.0 * scale);
                let marker = placed.last().unwrap();
                let end = measured.advance * scale;
                assert_eq!(marker.x, end.floor(), "{price} at {scale}");
                assert_eq!(
                    marker.key.step,
                    subpixel_step(end.fract()),
                    "{price} at {scale}"
                );
            }
        }
    }

    #[test]
    fn a_run_measures_with_the_fonts_metrics() {
        let run = |content| Run {
            content,
            size: 20.0,
            font: FontToken::Ui.into(),
            weight: WeightToken::Text.into(),
        };
        let short = inter().measure(&run("ab"), 1.0);
        let long = inter().measure(&run("abcd"), 1.0);
        assert!(short.advance > 0.0, "{short:?}");
        assert!(long.advance > short.advance, "longer text is wider");
        // Inter's line is 1984 units up and 494 down, of 2048 to the em.
        assert_eq!(short.ascent, 20.0 * 1984.0 / 2048.0, "ascent");
        assert_eq!(short.descent, 20.0 * 494.0 / 2048.0, "descent");
        assert_eq!(short.boundaries.len(), 3, "before a, before b, at the end");
    }

    #[test]
    fn a_key_draws_its_glyph_at_its_size_and_step() {
        let key = |step| GlyphKey {
            glyph: glyph_id('l'),
            size: 20.0_f32.to_bits(),
            step,
        };
        let whole = inter().draw(key(0)).unwrap();
        let half = inter().draw(key(2)).unwrap();
        assert_ne!(whole.coverage, half.coverage, "half a pixel shows");
        let larger = inter()
            .draw(GlyphKey {
                size: 40.0_f32.to_bits(),
                ..key(0)
            })
            .unwrap();
        assert!(larger.height > whole.height, "twice the size");
        let space = GlyphKey {
            glyph: glyph_id(' '),
            ..key(0)
        };
        assert_eq!(inter().draw(space), None, "a space has no ink");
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
