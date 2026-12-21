//! Shaping text into positioned glyphs.

use std::sync::OnceLock;

use harfrust::{
    Buffer, Direction, Feature, Script, ShapeOptions, ShapePlan, ShapePlanKey, ShaperFont, Tag,
};
use skrifa::Font;

use crate::PreparedFont;

/// One shaped glyph, in pixels from the start of the text, y growing downward.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Shaped<'a> {
    pub(crate) font: &'a PreparedFont,
    pub(crate) id: u32,
    pub(crate) x: f32,
    pub(crate) y: f32,
    /// How far the pen moves past it.
    pub(crate) advance: f32,
    /// The byte offset in the text of the grapheme, or ligature, the glyph belongs to.
    pub(crate) cluster: u32,
}

/// A run of shaped glyphs in visual order, left to right.
#[derive(Clone, Debug, Default)]
pub(crate) struct ShapedRun<'a> {
    pub(crate) glyphs: Vec<Shaped<'a>>,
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

/// Shapes one horizontal run at `size` pixels per em in visual order. Text without a script
/// runs left to right. A rejected run has no glyphs. If the first face covers every cluster,
/// the initial shaping pass supplies all glyphs and positions.
pub(crate) fn shape_run<'a>(fonts: &'a [PreparedFont], content: &str, size: f32) -> ShapedRun<'a> {
    let Some((first, rest)) = fonts.split_first() else {
        return ShapedRun::default();
    };
    let mut buffer = Buffer::new();
    buffer.push_str(content);
    buffer.guess_segment_properties();
    if buffer.direction() == Direction::Invalid {
        buffer.set_direction(Direction::LeftToRight);
    }
    let direction = buffer.direction();
    if !shape(&first.face, &mut buffer) {
        return ShapedRun::default();
    }
    let mut run = ShapedRun {
        glyphs: Vec::with_capacity(buffer.glyph_infos().len()),
        right_to_left: direction == Direction::RightToLeft,
    };
    let mut pen = 0.0;
    if can_reuse_run(&buffer, rest) {
        run.append(first, &buffer, size, &mut pen);
        return run;
    }
    let mut spans = fallback(&buffer, first, rest, content, direction);
    if run.right_to_left {
        spans.reverse();
    }
    for span in spans {
        let font = span.font.unwrap_or(first);
        let Some(part) = span.shape(font, content, direction) else {
            return ShapedRun::default();
        };
        run.append(font, &part, size, &mut pen);
    }
    run
}

/// Keep the first shaping pass when trying another face cannot improve coverage.
fn can_reuse_run(buffer: &Buffer, rest: &[PreparedFont]) -> bool {
    rest.is_empty() || !buffer.glyph_infos().iter().any(|info| info.glyph_id == 0)
}

/// Assigns fonts to spans in logical order, retrying only clusters still missing.
fn fallback<'a>(
    buffer: &Buffer,
    first: &'a PreparedFont,
    rest: &'a [PreparedFont],
    content: &str,
    direction: Direction,
) -> Vec<Span<'a>> {
    let mut spans = Vec::new();
    split(buffer, first, 0, content.len(), &mut spans);
    for font in rest {
        if spans.iter().all(|span| span.font.is_some()) {
            break;
        }
        let mut next = Vec::new();
        for span in spans {
            if span.font.is_none()
                && let Some(candidate) = span.shape(font, content, direction)
            {
                split(&candidate, font, span.start, span.end, &mut next);
            } else {
                next.push(span);
            }
        }
        spans = next;
    }
    // Uncovered clusters keep the primary font's missing glyph. Join them back to
    // adjacent primary text before shaping so the pen reflects the final kerning.
    spans.dedup_by(|next, previous| {
        if next.font.unwrap_or(first).id() != previous.font.unwrap_or(first).id() {
            return false;
        }
        previous.end = next.end;
        true
    });
    spans
}

/// A byte range in the original text. A missing font means no face tried so far
/// covered the whole cluster at each position in this range.
struct Span<'a> {
    start: usize,
    end: usize,
    font: Option<&'a PreparedFont>,
}

impl Span<'_> {
    fn shape(&self, font: &PreparedFont, content: &str, direction: Direction) -> Option<Buffer> {
        let mut buffer = Buffer::new();
        // Keep byte offsets in the original text and joining context across font changes.
        for (offset, ch) in content.get(self.start..self.end)?.char_indices() {
            buffer.push(u32::from(ch), u32::try_from(self.start + offset).ok()?);
        }
        buffer.set_pre_context(content.get(..self.start)?);
        buffer.set_post_context(content.get(self.end..)?);
        buffer.set_direction(direction);
        buffer.guess_segment_properties();
        shape(&font.face, &mut buffer).then_some(buffer)
    }
}

/// Splits the shaped range into covered and missing spans in logical order.
/// Adjacent missing clusters stay together so the next face can form ligatures.
fn split<'a>(
    buffer: &Buffer,
    font: &'a PreparedFont,
    start: usize,
    end: usize,
    spans: &mut Vec<Span<'a>>,
) {
    let clusters = buffer.glyph_infos().chunk_by(|a, b| a.cluster == b.cluster);
    let push = |cluster: &[harfrust::GlyphInfo]| {
        let Some(offset) = cluster
            .first()
            .and_then(|g| usize::try_from(g.cluster).ok())
        else {
            return;
        };
        let covered = cluster.iter().all(|g| g.glyph_id != 0);
        if let Some(last) = spans.last_mut().filter(|last| last.start >= start) {
            if last.font.is_some() == covered {
                return;
            }
            last.end = offset;
        }
        spans.push(Span {
            start: offset,
            end,
            font: covered.then_some(font),
        });
    };
    if buffer.direction() == Direction::RightToLeft {
        clusters.rev().for_each(push);
    } else {
        clusters.for_each(push);
    }
}

fn shape(face: &PreparedFace, buffer: &mut Buffer) -> bool {
    let font = face.font();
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
    harfrust::shape(&shaping_font, buffer, options).is_ok()
}

impl<'a> ShapedRun<'a> {
    fn append(&mut self, font: &'a PreparedFont, buffer: &Buffer, size: f32, pen: &mut f32) {
        let scale = size / f32::from(font.face.font().units_per_em());
        // Font units grow upward, so a mark's offset up is a negative y.
        for (info, position) in buffer.glyph_infos().iter().zip(buffer.glyph_positions()) {
            let advance = font_units(position.x_advance) * scale;
            self.glyphs.push(Shaped {
                font,
                id: info.glyph_id,
                x: *pen + font_units(position.x_offset) * scale,
                y: -font_units(position.y_offset) * scale,
                advance,
                cluster: info.cluster,
            });
            *pen += advance;
        }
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
    use super::{PreparedFont, Shaped, shape_run};
    use crate::Inter;

    fn fonts() -> &'static [PreparedFont] {
        std::slice::from_ref(Inter::new().unwrap().prepared())
    }

    fn shape(content: &str, size: f32) -> Vec<Shaped<'static>> {
        shape_run(fonts(), content, size).glyphs
    }

    fn glyph_id(character: char) -> u32 {
        fonts()[0]
            .face
            .font()
            .charmap()
            .map_unicode(character)
            .unwrap()
            .to_u32()
    }

    #[test]
    fn only_missing_glyphs_with_a_fallback_need_another_shaping_pass() {
        let reuse = |text: &str, rest: &[PreparedFont]| {
            let mut buffer = super::Buffer::new();
            buffer.push_str(text);
            buffer.guess_segment_properties();
            assert!(super::shape(&fonts()[0].face, &mut buffer));
            super::can_reuse_run(&buffer, rest)
        };
        assert!(reuse("123.45", fonts()));
        assert!(reuse("א", &[]));
        assert!(!reuse("א", fonts()));
        assert!(!reuse("1א", fonts()));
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
        let run = shape_run(fonts(), "1234", 20.0);
        let xs: Vec<f32> = run.glyphs.iter().map(|glyph| glyph.x).collect();
        assert!(xs[0].abs() < f32::EPSILON, "the first glyph is at the pen");
        assert!(xs.windows(2).all(|pair| pair[0] < pair[1]), "{xs:?}");
        assert!(!run.right_to_left, "no script of their own");
    }

    #[test]
    fn right_to_left_text_is_laid_out_in_visual_order() {
        // Hebrew sets the direction. Inter has no Hebrew letters, so the alef is the missing
        // glyph, and the A after it in the text is drawn left of it.
        let run = shape_run(fonts(), "\u{5d0}A", 20.0);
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
