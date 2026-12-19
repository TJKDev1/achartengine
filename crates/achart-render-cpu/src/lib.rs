//! Headless rasterizer of AChartEngine (DESIGN §11, T11): draws a draw list into an image on the
//! CPU and encodes it as a PNG, with no window and no GPU.
//!
//! [`render`] draws through `achart-frontend-canvas`, which maps each command to the calls of a
//! Canvas2D context. This crate answers those calls with tiny-skia, a port of part of Skia,
//! which fills and strokes paths with antialiased edges as a browser's canvas does. So an image
//! has the browser host's snapping to device pixels, dashes and clips, and a fix to the mapping
//! reaches both. Text is drawn as the wgpu frontend draws it: `achart-text` places each glyph
//! and draws its mask at the same pixels. [`CpuMeasure`] measures text with the same font, for
//! a host that lays out a chart before it renders it.
//!
//! The same commands, theme and size give the same pixels and the same PNG bytes.

mod canvas;

use core::fmt;

use achart_draw::Color;
use achart_draw::Command;
use achart_draw::text::{Measure, Metrics, Run};
use achart_draw::theme::Theme;
use achart_frontend_canvas::Surface;
use achart_text::Inter;
use tiny_skia::Pixmap;

use canvas::SkiaCanvas;

/// The size of the surface a draw list is drawn on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    /// The width in the draw list's pixels.
    pub width: u32,
    /// The height in the draw list's pixels.
    pub height: u32,
    /// Image pixels per draw-list pixel: 2 draws each pixel of the list as two by two pixels of
    /// the image, for a sharper chart on a high-density screen or in print.
    pub scale: f64,
}

impl Size {
    /// A surface `width` by `height` pixels, drawn one image pixel per pixel.
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            scale: 1.0,
        }
    }
}

/// Draws `commands` with the colours and lengths `theme` gives their tokens, on a surface of
/// `size` filled with the theme's `color.background` first.
///
/// The image is `size` times its scale, rounded up to whole pixels.
///
/// # Errors
///
/// [`RenderError::Scale`] if the scale isn't a finite number above 0,
/// [`RenderError::Size`] if the image would be empty or too large to draw, and
/// [`RenderError::FontUnreadable`] if the built-in font doesn't load.
pub fn render(commands: &[Command], theme: &Theme, size: Size) -> Result<Image, RenderError> {
    if !(size.scale > 0.0 && size.scale.is_finite()) {
        return Err(RenderError::Scale);
    }
    let too_large = RenderError::Size {
        width: size.width,
        height: size.height,
    };
    let width = image_pixels(size.width, size.scale).ok_or(too_large.clone())?;
    let height = image_pixels(size.height, size.scale).ok_or(too_large.clone())?;
    let pixmap = Pixmap::new(width, height).ok_or(too_large)?;
    let inter = Inter::new().ok_or(RenderError::FontUnreadable)?;
    let mut canvas = SkiaCanvas::new(pixmap, &inter);
    let surface = Surface {
        width: f64::from(size.width),
        height: f64::from(size.height),
        ratio: size.scale,
    };
    achart_frontend_canvas::draw(commands, theme, surface, &mut canvas);
    Ok(Image {
        pixmap: canvas.into_pixmap(),
    })
}

/// A rendered draw list.
#[derive(Clone, PartialEq)]
pub struct Image {
    pixmap: Pixmap,
}

impl fmt::Debug for Image {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Image")
            .field("width", &self.width())
            .field("height", &self.height())
            .finish_non_exhaustive()
    }
}

impl Image {
    /// The width in pixels.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.pixmap.width()
    }

    /// The height in pixels.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.pixmap.height()
    }

    /// The colour of the pixel `x` from the left and `y` from the top, or `None` outside the
    /// image.
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> Option<Color> {
        // tiny-skia's `pixel` checks only the index, so a too-large x would read the next row.
        if x >= self.width() {
            return None;
        }
        let pixel = self.pixmap.pixel(x, y)?.demultiply();
        Some(Color {
            r: pixel.red(),
            g: pixel.green(),
            b: pixel.blue(),
            a: pixel.alpha(),
        })
    }

    /// The image as a PNG file: 8-bit RGBA, with no metadata that changes between runs.
    ///
    /// # Errors
    ///
    /// [`RenderError::Png`] if the encoder fails.
    pub fn to_png(&self) -> Result<Vec<u8>, RenderError> {
        self.pixmap
            .encode_png()
            .map_err(|error| RenderError::Png(error.to_string()))
    }
}

/// Measures text as [`render`] draws it, for laying out a draw list before rendering it.
///
/// It shapes each run at its size times the scale, as `render` draws it at a [`Size`] of that
/// scale, and gives metrics in the draw list's pixels.
#[derive(Clone, Debug)]
pub struct CpuMeasure {
    inter: Inter,
    scale: f64,
}

impl CpuMeasure {
    /// A measurer for images drawn at `scale` image pixels per draw-list pixel.
    ///
    /// # Errors
    ///
    /// [`RenderError::Scale`] if `scale` isn't a finite number above 0, and
    /// [`RenderError::FontUnreadable`] if the built-in font doesn't load.
    pub fn new(scale: f64) -> Result<Self, RenderError> {
        if !(scale > 0.0 && scale.is_finite()) {
            return Err(RenderError::Scale);
        }
        let inter = Inter::new().ok_or(RenderError::FontUnreadable)?;
        Ok(Self { inter, scale })
    }
}

impl Measure for CpuMeasure {
    fn measure(&self, run: &Run<'_>) -> Metrics {
        self.inter.measure(run, self.scale)
    }
}

/// Why a draw list couldn't be rendered or encoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenderError {
    /// The scale isn't a finite number above 0.
    Scale,
    /// An image of a surface `width` by `height` pixels, at its scale, would be empty or too
    /// large to draw.
    Size {
        /// The surface's width.
        width: u32,
        /// The surface's height.
        height: u32,
    },
    /// The font built into `achart-text` didn't load.
    FontUnreadable,
    /// The PNG encoder failed, with its message.
    Png(String),
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Scale => write!(f, "the scale must be a finite number above 0"),
            Self::Size { width, height } => write!(
                f,
                "a surface of {width} by {height} pixels makes an image that is empty or too \
                 large to draw"
            ),
            Self::FontUnreadable => write!(f, "the built-in font didn't load"),
            Self::Png(message) => write!(f, "couldn't encode the PNG: {message}"),
        }
    }
}

impl std::error::Error for RenderError {}

/// The image pixels `pixels` of a surface cover at `scale`, rounded up, or `None` if that isn't
/// a `u32`.
fn image_pixels(pixels: u32, scale: f64) -> Option<u32> {
    let scaled = (f64::from(pixels) * scale).ceil();
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the value is a whole number from 0 to u32::MAX"
    )]
    (0.0..=f64::from(u32::MAX))
        .contains(&scaled)
        .then_some(scaled as u32)
}

#[cfg(test)]
mod tests;
