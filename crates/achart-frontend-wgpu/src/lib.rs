//! Native frontend of AChartEngine (DESIGN §4.5, T4): renders draw lists into a window with
//! wgpu.
//!
//! A [`WindowRenderer`] draws a list of [`achart_draw::Command`]s into a window, one frame per call
//! to [`WindowRenderer::draw`]. It knows nothing about charts: whatever built the draw list, a
//! series or a widget, the renderer only sees shapes. The `candles` example builds a chart from
//! a random walk and draws it.
//!
//! Every shape turns into triangles on the CPU, and a list without clips draws in one draw call,
//! apart from translucent shapes that may overlap themselves. Draw commands are in logical
//! pixels: the renderer scales them by the window's scale factor, snaps axis-aligned edges to
//! device pixels (ADR 0068), and shapes text at the scaled size so glyphs are rasterised directly
//! at device resolution into an atlas texture. Each glyph draws as a quad in the same call.
//! Bundled Inter is the default.
//! Sloped edges fade over the pixel they run through, so lines, dots and fills look smooth
//! (ADR 0101).
//!
//! An [`InputTranslator`] turns the window's winit events into `achart_draw::input` events in the
//! same logical pixels, which the app passes on to whatever handles them, such as a hit-test.
//!
//! A [`TextMeasurer`] measures text with the same shaper, font and scale factor, returning metrics
//! in logical pixels for a host that lays out text before it draws, such as with the widget
//! library. To use app fonts, pass the same [`achart_text::FontRegistry`] in an `Arc` to
//! [`WindowRenderer::set_fonts`] and [`TextMeasurer::set_fonts`]. For runs with unresolved
//! tokens, set the frame theme with [`TextMeasurer::set_theme`].
//!
//! A [`Tessellator`] builds the triangles and vertex bytes the renderer uploads, without a GPU.
//! The renderer uses one itself, so counting it counts the renderer's CPU work. A
//! [`TextureRenderer`] draws into a texture instead of a window, for benchmarks (ADR 0070)
//! or to read the frame back as RGBA bytes with [`TextureReadback`].
//!
//! The crate depends on `achart-draw` alone, so a frontend can't reach into the engine.

mod frame;
mod grid;
mod input;
mod measure;
mod mesh;
mod renderer;
mod tessellator;
mod text;

pub(crate) use grid::sanitize_scale;

pub use input::InputTranslator;
pub use measure::TextMeasurer;
pub use renderer::{Gpu, ReadbackError, TextureReadback, TextureRenderer, WindowRenderer};
pub use tessellator::Tessellator;

use core::fmt;

/// Why the renderer couldn't start or draw a frame.
#[derive(Debug)]
pub enum RendererError {
    /// wgpu couldn't make a surface for the window.
    CreateSurface(wgpu::CreateSurfaceError),
    /// No GPU adapter can draw to the window.
    NoAdapter(wgpu::RequestAdapterError),
    /// The adapter wouldn't open a device.
    NoDevice(wgpu::RequestDeviceError),
    /// The adapter can't present to the window's surface.
    UnsupportedSurface,
    /// The window's surface was lost, and was still lost after the renderer made it again
    /// from the window twice.
    SurfaceLost,
    /// The GPU device is gone, such as after a driver update or when an external GPU is
    /// unplugged. Nothing draws on it again: every renderer that shares its [`Gpu`] has to be
    /// made again, the first with [`WindowRenderer::new`], which opens a new device.
    DeviceLost,
    /// wgpu rejected the window's next frame with a validation error.
    SurfaceInvalid,
    /// The draw list makes more vertices than fit in one vertex buffer on this GPU.
    DrawListTooLarge,
    /// The font built into the renderer didn't load.
    FontUnreadable,
    /// A [`TextureRenderer`]'s texture would be `width` by `height` pixels, which is empty or
    /// larger than the GPU's textures go.
    TextureSize {
        /// The width asked for.
        width: u32,
        /// The height asked for.
        height: u32,
    },
}

impl fmt::Display for RendererError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CreateSurface(error) => write!(f, "couldn't create a surface: {error}"),
            Self::NoAdapter(error) => write!(f, "no GPU adapter: {error}"),
            Self::NoDevice(error) => write!(f, "couldn't open the GPU device: {error}"),
            Self::UnsupportedSurface => write!(f, "the GPU can't draw to this window"),
            Self::SurfaceLost => write!(f, "the window's surface was lost"),
            Self::DeviceLost => write!(f, "the GPU device was lost"),
            Self::SurfaceInvalid => write!(f, "wgpu rejected the window's next frame"),
            Self::DrawListTooLarge => write!(f, "the draw list doesn't fit in one vertex buffer"),
            Self::FontUnreadable => write!(f, "the built-in font didn't load"),
            Self::TextureSize { width, height } => write!(
                f,
                "a texture of {width} by {height} pixels is empty or larger than the GPU allows"
            ),
        }
    }
}

impl std::error::Error for RendererError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::CreateSurface(error) => Some(error),
            Self::NoAdapter(error) => Some(error),
            Self::NoDevice(error) => Some(error),
            Self::UnsupportedSurface
            | Self::SurfaceLost
            | Self::DeviceLost
            | Self::TextureSize { .. }
            | Self::SurfaceInvalid
            | Self::DrawListTooLarge
            | Self::FontUnreadable => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::RendererError;
    use std::error::Error as _;

    #[test]
    fn errors_explain_themselves() {
        let cases = [
            (
                RendererError::UnsupportedSurface,
                "the GPU can't draw to this window",
            ),
            (RendererError::SurfaceLost, "the window's surface was lost"),
            (RendererError::DeviceLost, "the GPU device was lost"),
            (
                RendererError::SurfaceInvalid,
                "wgpu rejected the window's next frame",
            ),
            (
                RendererError::DrawListTooLarge,
                "the draw list doesn't fit in one vertex buffer",
            ),
            (
                RendererError::FontUnreadable,
                "the built-in font didn't load",
            ),
        ];
        for (error, message) in cases {
            assert_eq!(error.to_string(), message, "message for {error:?}");
            assert!(error.source().is_none(), "{error:?} has no cause");
        }
    }
}
