//! The renderer's work on the CPU: the triangles and glyphs of a draw list, and the bytes of
//! its vertex buffer.

use std::sync::Arc;

use achart_draw::Command;
use achart_draw::theme::Theme;
use achart_text::FontRegistry;

use crate::RendererError;
use crate::mesh;
use crate::sanitize_scale;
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
    /// Device pixels per logical pixel, always normal and positive.
    scale_factor: f64,
}

// The glyph atlas's million bytes wouldn't help anyone reading it.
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
        Ok(Self {
            text,
            scale_factor: 1.0,
        })
    }

    /// Pass a clone of the registry used by [`crate::TextMeasurer::set_fonts`].
    /// A different `Arc` allocation clears cached glyphs and missing families, even
    /// when the faces are identical. Cloning the current `Arc` preserves both.
    pub fn set_fonts(&mut self, fonts: Arc<FontRegistry>) {
        self.text.set_fonts(fonts);
    }

    /// Named and generic families the last tessellated frame requested but the registry
    /// lacked, once each. The next frame replaces this list, even if it draws no text.
    #[must_use]
    pub fn missing_families(&self) -> &[String] {
        self.text.missing_families()
    }

    /// Sets the scale factor from logical pixels to the surface's physical pixels.
    ///
    /// Defaults to `1.0`. A non-positive, subnormal or non-finite value falls back to `1.0`.
    pub fn set_scale_factor(&mut self, scale_factor: f64) {
        self.scale_factor = sanitize_scale(scale_factor);
    }

    /// The scale factor from logical pixels to physical pixels this tessellator uses.
    #[must_use]
    pub const fn scale_factor(&self) -> f64 {
        self.scale_factor
    }

    /// The vertex buffer that draws `commands` on a surface `width` by `height` physical pixels in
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
        let surface = mesh::Surface {
            width: mesh::pixels(width),
            height: mesh::pixels(height),
            scale_factor: self.scale_factor,
        };
        self.text
            .lay_out_frame(|text| mesh::triangles(commands, theme, surface, text))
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
mod font_tests;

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

    #[test]
    fn scale_factor_doubles_device_pixel_lengths() {
        use achart_draw::theme::LengthToken;
        use achart_draw::{Dash, Length, Stroke};

        let mut tessellator = Tessellator::new().unwrap();
        assert_eq!(tessellator.scale_factor().to_bits(), 1.0_f64.to_bits());
        tessellator.set_scale_factor(0.0);
        assert_eq!(
            tessellator.scale_factor().to_bits(),
            1.0_f64.to_bits(),
            "zero falls back to 1.0"
        );
        tessellator.set_scale_factor(f64::NAN);
        assert_eq!(
            tessellator.scale_factor().to_bits(),
            1.0_f64.to_bits(),
            "NaN falls back to 1.0"
        );

        let theme = Theme::new(Mode::Dark);
        let line = Command::Segments {
            stroke: Stroke {
                color: Paint::Token(ColorToken::Line),
                width: Length::Token(LengthToken::LineWidth),
                dash: Dash::SOLID,
            },
            segments: vec![[Point::new(10.0, 20.0), Point::new(50.0, 20.0)]],
        };
        let band_height = |bytes: &[u8], surface_h: f32| {
            let ys = bytes.chunks(20).map(|vertex| {
                let ndc_y = f32::from_le_bytes(vertex[4..8].try_into().unwrap());
                (1.0 - ndc_y) / 2.0 * surface_h
            });
            let min = ys.clone().fold(f32::INFINITY, f32::min);
            let max = ys.fold(f32::NEG_INFINITY, f32::max);
            max - min
        };
        let h1 = band_height(
            &tessellator.vertex_bytes(&theme, core::slice::from_ref(&line), 200, 100),
            100.0,
        );
        tessellator.set_scale_factor(2.0);
        assert_eq!(tessellator.scale_factor().to_bits(), 2.0_f64.to_bits());
        let h2 = band_height(&tessellator.vertex_bytes(&theme, &[line], 400, 200), 200.0);
        assert!(
            (h2 - 2.0 * h1).abs() < 1e-4,
            "theme line width is twice as many device pixels at scale 2 ({h2} vs {h1})"
        );
    }
}
