//! The renderer's work on the CPU: the triangles and glyphs of a draw list, and the bytes of
//! its vertex buffer.

use achart_draw::Command;
use achart_draw::theme::Theme;

use crate::RendererError;
use crate::mesh;
use crate::text::{Atlas, Text, largest_size};

/// Turns draw lists into the vertex bytes a [`WindowRenderer`](crate::WindowRenderer) uploads.
/// The renderer draws through one, so benchmarks measure the code the renderer runs, without a
/// device or a window.
///
/// The benchmarks count instructions under Valgrind, where there is no GPU, so they measure a
/// frame up to here: the triangles of every command, the glyphs laid out into the atlas, and
/// the bytes of the vertex buffer (ADR 0070).
pub struct Tessellator {
    /// Lays out text, and holds the glyph atlas the GPU's copy is made from.
    text: Text,
}

// The atlas holds skrifa's `Font`, which has no `Debug`.
impl core::fmt::Debug for Tessellator {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Tessellator").finish_non_exhaustive()
    }
}

impl Tessellator {
    /// A tessellator with the renderer's built-in font and an empty atlas, which may grow to the
    /// largest size the renderer allows, as on a GPU whose textures go that large.
    ///
    /// # Errors
    ///
    /// [`RendererError::FontUnreadable`] if the built-in font doesn't load.
    pub fn new() -> Result<Self, RendererError> {
        Self::for_device(u32::MAX)
    }

    /// A tessellator whose atlas grows no larger than a texture of `device_limit` texels a
    /// side, the device's limit.
    pub(crate) fn for_device(device_limit: u32) -> Result<Self, RendererError> {
        let text = Text::new(largest_size(device_limit)).ok_or(RendererError::FontUnreadable)?;
        Ok(Self { text })
    }

    /// The vertex buffer that draws `commands` on a surface `width` by `height` pixels in
    /// `theme`, as [`WindowRenderer::draw`](crate::WindowRenderer::draw) builds it: three
    /// vertices of 20 bytes a triangle. A surface with no area gets no bytes.
    pub fn vertex_bytes(
        &mut self,
        theme: &Theme,
        commands: &[Command],
        width: u32,
        height: u32,
    ) -> Vec<u8> {
        mesh::to_bytes(&self.triangles(theme, commands, width, height).vertices)
    }

    /// The triangles that draw `commands`, and their batches.
    ///
    /// When the atlas fills up during the frame, it grows and the frame is laid out again. Once
    /// the atlas can't grow, it's emptied first ([`Text::lay_out_frame`]). A frame whose own
    /// glyphs don't fit still draws, without the glyphs left over.
    pub(crate) fn triangles(
        &mut self,
        theme: &Theme,
        commands: &[Command],
        width: u32,
        height: u32,
    ) -> mesh::Triangles {
        let (width, height) = (mesh::pixels(width), mesh::pixels(height));
        self.text
            .lay_out_frame(|text| mesh::triangles(commands, theme, width, height, text))
    }

    /// The glyph atlas, whose size the renderer's texture of it takes.
    pub(crate) const fn atlas(&self) -> &Atlas {
        self.text.atlas()
    }

    /// The glyph atlas, whose changed rows the renderer copies to the GPU.
    pub(crate) const fn atlas_mut(&mut self) -> &mut Atlas {
        self.text.atlas_mut()
    }
}

#[cfg(test)]
mod tests {
    use achart_draw::theme::{ColorToken, Mode, Theme};
    use achart_draw::{Command, Paint, Point, Rect};

    use super::Tessellator;

    fn rect() -> Command {
        Command::FillRects {
            color: Paint::Token(ColorToken::Line),
            rects: vec![Rect {
                x: 10.0,
                y: 10.0,
                width: 20.0,
                height: 5.0,
            }],
        }
    }

    #[test]
    fn a_rectangle_is_two_triangles() {
        let mut tessellator = Tessellator::new().unwrap();
        let bytes = tessellator.vertex_bytes(&Theme::new(Mode::Dark), &[rect()], 100, 50);
        assert_eq!(bytes.len(), 6 * 20, "six vertices of 20 bytes");
        let xs: Vec<f32> = bytes
            .chunks(20)
            .map(|vertex| f32::from_le_bytes(vertex[..4].try_into().unwrap()))
            .collect();
        // 10 and 30 pixels across a surface 100 wide, in clip space from -1 to 1.
        assert!(
            xs.iter()
                .all(|&x| (x + 0.8).abs() < 1e-6 || (x + 0.4).abs() < 1e-6),
            "the corners' x in clip space: {xs:?}"
        );
    }

    #[test]
    fn text_draws_a_quad_a_glyph() {
        let mut tessellator = Tessellator::new().unwrap();
        let text = Command::Text {
            origin: Point::new(10.0, 30.0),
            content: "ab".into(),
            size: 12.0.into(),
            color: Paint::Token(ColorToken::Text),
            font: achart_draw::theme::FontToken::Ui.into(),
            weight: achart_draw::theme::WeightToken::Text.into(),
        };
        let bytes = tessellator.vertex_bytes(&Theme::new(Mode::Dark), &[text], 100, 50);
        assert_eq!(bytes.len(), 2 * 6 * 20, "two glyphs, a quad each");
    }

    #[test]
    fn debug_names_the_type() {
        let tessellator = Tessellator::new().unwrap();
        assert_eq!(
            format!("{tessellator:?}"),
            "Tessellator { .. }",
            "debug output"
        );
    }

    #[test]
    fn a_surface_without_area_gets_nothing() {
        let mut tessellator = Tessellator::new().unwrap();
        let theme = Theme::new(Mode::Dark);
        assert!(
            tessellator
                .vertex_bytes(&theme, &[rect()], 0, 50)
                .is_empty(),
            "no width"
        );
        assert!(
            tessellator
                .vertex_bytes(&theme, &[rect()], 100, 0)
                .is_empty(),
            "no height"
        );
    }
}
