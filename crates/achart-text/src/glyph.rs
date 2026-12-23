//! Drawing one glyph's outline into a coverage mask.

use skrifa::{DrawMemory, GlyphId, HintOptions, PathSink, ScalerFont};
use zeno::{Command as PathCommand, Mask, Point as PathPoint};

use crate::{FontId, PreparedFont};

/// A glyph's coverage, and where it sits from the pen position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlyphMask {
    /// Pixels from the pen position to the mask's left edge.
    pub left: i32,
    /// Pixels from the baseline down to the mask's top edge, so above the baseline is negative.
    pub top: i32,
    /// Columns of coverage, in pixels.
    pub width: u32,
    /// Rows of coverage, in pixels.
    pub height: u32,
    /// One byte per pixel, `width` per row, top row first. 255 is fully covered.
    pub coverage: Vec<u8>,
}

/// Draws `glyph` of `instance` at `size` pixels per em, with its pen position `shift` pixels to the
/// right of a whole pixel. `None` for a glyph with no ink, such as a space, or one the font
/// can't draw.
///
/// Only the built-in Inter faces are hinted, at the device sizes chosen in ADR 0007.
pub(crate) fn draw(
    instance: &PreparedFont,
    glyph: GlyphId,
    size: f32,
    shift: f32,
) -> Option<GlyphMask> {
    let font = instance.face.font();
    let scaler = match size {
        10.0 | 11.0 | 12.0 if FontId::BUILT_IN.contains(&instance.id()) => {
            let options = HintOptions::auto().with_preserve_linear_metrics(true);
            ScalerFont::hinted(font.clone(), size, options)
        }
        _ => ScalerFont::unhinted(font.clone(), Some(size)),
    };
    draw_outline(&scaler, glyph, shift)
}

fn draw_outline(scaler: &ScalerFont, glyph: GlyphId, shift: f32) -> Option<GlyphMask> {
    let outline = scaler.outline(glyph)?;
    let mut path = Path {
        shift,
        commands: Vec::new(),
    };
    outline.draw(DrawMemory::Scratch, &mut path).ok()?;
    fill(&path.commands)
}

/// The coverage of the outline `commands`, filled. `None` when its bounds have no area, as for
/// an empty outline or a flat line.
fn fill(commands: &[PathCommand]) -> Option<GlyphMask> {
    // A font's outlines can extend far beyond the em. Limit each side to the largest
    // native atlas before zeno multiplies the dimensions and allocates the mask.
    const MAX_SIDE: u32 = 4096;
    let mut mask = Mask::new(commands);
    let mut fits = false;
    mask.inspect(|_, width, height| {
        fits = (1..=MAX_SIDE).contains(&width) && (1..=MAX_SIDE).contains(&height);
    });
    if !fits {
        return None;
    }
    let (coverage, placement) = mask.render();
    Some(GlyphMask {
        left: placement.left,
        top: placement.top,
        width: placement.width,
        height: placement.height,
        coverage,
    })
}

/// An outline in pixels with y growing downward, as zeno and the draw list have it. Fonts have
/// y growing upward, so every point is flipped.
struct Path {
    shift: f32,
    commands: Vec<PathCommand>,
}

impl Path {
    fn point(&self, x: f32, y: f32) -> PathPoint {
        PathPoint::new(x + self.shift, -y)
    }
}

impl PathSink for Path {
    fn move_to(&mut self, x: f32, y: f32) {
        self.commands.push(PathCommand::MoveTo(self.point(x, y)));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.commands.push(PathCommand::LineTo(self.point(x, y)));
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let command = PathCommand::QuadTo(self.point(cx0, cy0), self.point(x, y));
        self.commands.push(command);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let command =
            PathCommand::CurveTo(self.point(cx0, cy0), self.point(cx1, cy1), self.point(x, y));
        self.commands.push(command);
    }

    fn close(&mut self) {
        self.commands.push(PathCommand::Close);
    }
}

#[cfg(test)]
mod tests {
    use super::{GlyphMask, Path, draw, draw_outline, fill};
    use crate::{GlyphKey, INTER, INTER_MEDIUM, INTER_SEMIBOLD, Inter};
    use achart_draw::Point;
    use skrifa::{Font, GlyphId, PathSink, ScalerFont};
    use zeno::{Command as PathCommand, Point as PathPoint};

    fn inter() -> &'static super::PreparedFont {
        Inter::new().unwrap().prepared()
    }

    fn font() -> Font {
        Font::new(INTER, 0).unwrap()
    }

    fn glyph_id(character: char) -> GlyphId {
        font().charmap().map_unicode(character).unwrap()
    }

    fn height(glyph: &GlyphMask) -> i32 {
        i32::try_from(glyph.height).unwrap()
    }

    fn mask(character: char, size: f32, shift: f32) -> GlyphMask {
        draw(inter(), glyph_id(character), size, shift).unwrap()
    }

    #[test]
    fn only_the_built_in_faces_hint_digits_at_selected_device_sizes() {
        hints_only_the_built_in_face(INTER, inter());
        hints_only_the_built_in_face(INTER_MEDIUM, Inter::medium().unwrap().prepared());
        hints_only_the_built_in_face(INTER_SEMIBOLD, Inter::semibold().unwrap().prepared());
    }

    /// Checks that `built_in` hints a zero and that an app's copy of its `bytes` doesn't.
    fn hints_only_the_built_in_face(bytes: &'static [u8], built_in: &super::PreparedFont) {
        let font = Font::new(bytes, 0).unwrap();
        let supplied = super::PreparedFont::new(font.clone());
        let zero = glyph_id('0');
        for size in [9.0, 10.0, 10.5, 11.0, 11.75, 12.0, 13.0, 24.0] {
            let plain = ScalerFont::unhinted(font.clone(), Some(size));
            let unhinted = draw_outline(&plain, zero, 0.25).unwrap();
            assert_eq!(
                draw(&supplied, zero, size, 0.25).unwrap(),
                unhinted,
                "{size} px"
            );
            let actual = draw(built_in, zero, size, 0.25).unwrap();
            let hinted = [10.0, 11.0, 12.0].contains(&size);
            assert_eq!(actual != unhinted, hinted, "{size} px");
        }
    }

    #[test]
    fn hinted_labels_keep_digits_and_punctuation_at_every_step() {
        let inter = Inter::new().unwrap();
        let label = "0123456789−-.,:";
        for size in [10.0, 11.0, 12.0] {
            let placed = inter.place(Point::new(0.0, 0.0), label, size);
            assert_eq!(placed.len(), label.chars().count());
            for (character, glyph) in label.chars().zip(placed) {
                let mut previous = None;
                for step in 0..4 {
                    let mask = inter.draw(GlyphKey { step, ..glyph.key }).unwrap();
                    let case = format!("{character} at {size} px, step {step}");
                    assert!(mask.coverage.iter().any(|&pixel| pixel > 0), "{case}");
                    assert_ne!(previous.as_ref(), Some(&mask), "{case}");
                    previous = Some(mask);
                }
            }
        }
    }

    #[test]
    fn a_capital_stands_on_the_baseline() {
        let glyph = mask('H', 20.0, 0.0);
        // Inter's capitals are 0.727 em tall: 14.5 pixels at 20 pixels per em.
        assert_eq!(glyph.top, -15, "its top is above the baseline");
        assert_eq!(glyph.top + height(&glyph), 0, "its bottom is on it");
        assert!(glyph.left >= 0, "it starts right of the pen");
        assert_eq!(
            glyph.coverage.len(),
            (glyph.width * glyph.height) as usize,
            "one byte per pixel"
        );
        assert!(glyph.coverage.contains(&255), "the stems are fully covered");
    }

    #[test]
    fn a_descender_reaches_below_the_baseline() {
        let glyph = mask('p', 20.0, 0.0);
        assert!(glyph.top + height(&glyph) > 0, "the tail of a p");
    }

    #[test]
    fn masks_grow_with_the_size() {
        let small = mask('H', 10.0, 0.0);
        let large = mask('H', 40.0, 0.0);
        assert!(large.height >= small.height * 3, "four times the size");
    }

    #[test]
    fn a_shift_moves_the_coverage_right() {
        let left = mask('l', 20.0, 0.0);
        let right = mask('l', 20.0, 0.5);
        assert_ne!(left.coverage, right.coverage, "half a pixel shows");
        let whole = mask('l', 20.0, 1.0);
        assert_eq!(whole.left, left.left + 1, "a whole pixel moves the mask");
        assert_eq!(whole.coverage, left.coverage, "and nothing else");
    }

    #[test]
    fn outlines_are_flipped_and_shifted_into_pixels() {
        let mut path = Path {
            shift: 0.5,
            commands: Vec::new(),
        };
        path.move_to(1.0, 2.0);
        path.line_to(3.0, 4.0);
        path.quad_to(5.0, 6.0, 7.0, 8.0);
        path.curve_to(1.0, -1.0, 2.0, -2.0, 3.0, -3.0);
        path.close();
        let point = PathPoint::new;
        assert_eq!(
            path.commands,
            [
                PathCommand::MoveTo(point(1.5, -2.0)),
                PathCommand::LineTo(point(3.5, -4.0)),
                PathCommand::QuadTo(point(5.5, -6.0), point(7.5, -8.0)),
                PathCommand::CurveTo(point(1.5, 1.0), point(2.5, 2.0), point(3.5, 3.0)),
                PathCommand::Close,
            ],
            "x shifted right, y growing downward"
        );
    }

    #[test]
    fn outlines_without_area_have_no_ink() {
        let line = |x: f32, y: f32| {
            fill(&[
                PathCommand::MoveTo(PathPoint::new(0.0, 0.0)),
                PathCommand::LineTo(PathPoint::new(x, y)),
                PathCommand::Close,
            ])
        };
        assert_eq!(fill(&[]), None, "an empty outline");
        assert_eq!(line(5.0, 0.0), None, "a flat line");
        assert_eq!(line(0.0, 5.0), None, "an upright line");
        let square = fill(&[
            PathCommand::MoveTo(PathPoint::new(0.0, 0.0)),
            PathCommand::LineTo(PathPoint::new(2.0, 0.0)),
            PathCommand::LineTo(PathPoint::new(2.0, 2.0)),
            PathCommand::LineTo(PathPoint::new(0.0, 2.0)),
            PathCommand::Close,
        ]);
        assert_eq!(
            square.map(|mask| mask.coverage),
            Some(vec![255; 4]),
            "a square on whole pixels covers them fully"
        );
    }

    #[test]
    fn a_space_has_no_ink() {
        assert_eq!(draw(inter(), glyph_id(' '), 20.0, 0.0), None);
    }
}
