//! Shaping text into positioned glyphs.

use std::sync::OnceLock;

use harfrust::{
    Buffer, Direction, Feature, Script, ShapeOptions, ShapePlan, ShapePlanKey, ShaperFont, Tag,
};
use skrifa::Font;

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

/// A font and its cached plans. `ShapePlanKey` omits font identity, so each
/// face must keep its own plans.
pub(crate) struct PreparedFace {
    font: Font,
    plans: OnceLock<[ShapePlan; 2]>,
}

impl PreparedFace {
    pub(crate) fn new(font: Font) -> Self {
        Self {
            font,
            plans: OnceLock::new(),
        }
    }

    pub(crate) fn font(&self) -> &Font {
        &self.font
    }
}

/// Shapes `content` at `size` pixels per em, and says which way it runs. Text with no script of
/// its own, such as digits, runs left to right. Text the shaper rejects gets no glyphs.
pub(crate) fn shape_run(face: &PreparedFace, content: &str, size: f32) -> ShapedRun {
    let font = face.font();
    let mut buffer = Buffer::new();
    buffer.push_str(content);
    buffer.guess_segment_properties();
    if buffer.direction() == Direction::Invalid {
        buffer.set_direction(Direction::LeftToRight);
    }
    let shaping_font = ShaperFont::new(font);
    // Tabular digits keep prices aligned as their values change (ADR 0061).
    let features = [Feature::new(Tag::new(b"tnum"), 1, ..)];
    let plans = face.plans.get_or_init(|| {
        [None, Some(Script::LATIN)]
            .map(|script| ShapePlan::new(font, Direction::LeftToRight, script, None, &features))
    });
    let key = ShapePlanKey::new(font, buffer.script(), buffer.direction())
        .language(buffer.language())
        .features(&features);
    let plan = plans.iter().find(|plan| key.matches(plan));
    let options = ShapeOptions::new().features(&features).plan(plan);
    if harfrust::shape(&shaping_font, &mut buffer, options).is_err() {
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

/// A distance in font units as an `f32`.
#[expect(
    clippy::cast_precision_loss,
    reason = "glyph positions are far below 2^24 font units, where f32 starts to round"
)]
const fn font_units(units: i32) -> f32 {
    units as f32
}

#[cfg(test)]
mod tests {
    use super::{PreparedFace, Shaped, shape_run};
    use crate::Inter;

    fn face() -> &'static PreparedFace {
        &Inter::new().unwrap().prepared().face
    }

    fn shape(content: &str, size: f32) -> Vec<Shaped> {
        shape_run(face(), content, size).glyphs
    }

    fn glyph_id(character: char) -> u32 {
        face()
            .font()
            .charmap()
            .map_unicode(character)
            .unwrap()
            .to_u32()
    }

    #[test]
    fn digits_have_equal_advances() {
        let digits = shape("0123456789", 20.0);
        assert_eq!(digits.len(), 10);
        let width = digits[0].advance;
        assert!(width > 0.0);
        for digit in digits {
            assert!((digit.advance - width).abs() < f32::EPSILON, "{digit:?}");
        }
    }

    #[test]
    fn digits_run_left_to_right() {
        let run = shape_run(face(), "1234", 20.0);
        let xs: Vec<f32> = run.glyphs.iter().map(|glyph| glyph.x).collect();
        assert!(xs[0].abs() < f32::EPSILON, "the first glyph is at the pen");
        assert!(xs.windows(2).all(|pair| pair[0] < pair[1]), "{xs:?}");
        assert!(!run.right_to_left, "no script of their own");
    }

    #[test]
    fn right_to_left_text_is_laid_out_in_visual_order() {
        // Hebrew sets the direction. Inter has no Hebrew letters, so the alef is the missing
        // glyph, and the A after it in the text is drawn left of it.
        let run = shape_run(face(), "\u{5d0}A", 20.0);
        let shaped = run.glyphs;
        assert_eq!(shaped.len(), 2, "two letters");
        assert_eq!(shaped[0].id, glyph_id('A'), "the A comes first");
        assert!(shaped[0].x < shaped[1].x, "on the left");
        assert!(run.right_to_left, "Hebrew runs right to left");
    }

    #[test]
    fn positions_scale_from_font_units() {
        // Inter has 2048 units to the em, so at 4096 pixels per em a unit is two pixels. Its H
        // is 1522 units wide, and the accent sits 1009 units back from the pen and 372 up.
        let shaped = shape("H\u{301}", 4096.0);
        let positions: Vec<[f32; 3]> = shaped
            .iter()
            .map(|glyph| [glyph.x, glyph.y, glyph.advance])
            .collect();
        assert_eq!(
            positions,
            [
                [0.0, 0.0, 2.0 * 1522.0],
                [2.0 * (1522.0 - 1009.0), -2.0 * 372.0, 0.0]
            ],
            "the H at the pen, the accent over it"
        );
        assert_eq!(shaped[0].id, glyph_id('H'));
        assert_eq!(
            shaped.iter().map(|glyph| glyph.cluster).collect::<Vec<_>>(),
            [0, 0],
            "the accent belongs to the H"
        );
    }

    #[test]
    fn kerning_pulls_pairs_together() {
        let second_glyph_x = |content: &str| shape(content, 100.0)[1].x;
        // Inter kerns "AV" tighter than "AH".
        assert!(
            second_glyph_x("AV") < second_glyph_x("AH"),
            "the V tucks under the A"
        );
    }
}
