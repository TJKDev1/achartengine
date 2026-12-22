//! Headless rasterizer of AChartEngine (T11 in DESIGN §10): draws a draw list into an image on
//! the CPU and encodes it as a PNG, with no window and no GPU.
//!
//! [`render`] draws through `achart-frontend-canvas`, which maps each command to the calls of a
//! Canvas2D context. This crate answers those calls with tiny-skia, a port of part of Skia,
//! which fills and strokes paths with antialiased edges as a browser's canvas does. So an image
//! has the browser host's snapping to device pixels, dashes and clips, and a fix to the mapping
//! reaches both. Text is drawn as the wgpu frontend draws it: `achart-text` places each glyph
//! and draws its mask at the same pixels. For layout, pair [`CpuMeasure::new`] with [`render`]
//! for bundled Inter, or [`CpuMeasure::with_fonts`] with [`render_with_fonts`] for app fonts.
//!
//! On one machine, the same commands, theme and size give the same PNG bytes. Another processor
//! may round an antialiased edge differently, by up to 2 in a channel.

mod canvas;

use core::fmt;
use std::sync::Arc;

use achart_draw::text::{Measure, Metrics, Run};
use achart_draw::theme::Theme;
use achart_draw::{Color, Command};
use achart_frontend_canvas::Surface;
use achart_text::{FontRegistry, FontSelection};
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

/// The most pixels an image may have: 8192 by 8192, 256 MiB. tiny-skia allocates the whole image
/// before it draws, so a larger one would run out of memory instead of failing with an error.
pub const MAX_PIXELS: u64 = 1 << 26;

/// Draws `commands` with the colours and lengths `theme` gives their tokens, on a surface of
/// `size` filled with the theme's `color.background` first.
///
/// The image is `size` times its scale, rounded up to whole pixels.
///
/// # Errors
///
/// [`RenderError::Scale`] if the scale isn't a finite number above 0,
/// [`RenderError::Size`] if the image would be empty or have more than [`MAX_PIXELS`], and
/// [`RenderError::FontUnreadable`] if the built-in font doesn't load.
pub fn render(commands: &[Command], theme: &Theme, size: Size) -> Result<Image, RenderError> {
    let fonts = FontRegistry::new().ok_or(RenderError::FontUnreadable)?;
    render_with_fonts(commands, theme, size, &fonts)
}

/// Draws commands like [`render`], choosing faces by the theme's families and weights.
/// Bundled Inter is available as a fallback.
///
/// Use the same theme, scale and registry as [`CpuMeasure::with_fonts`].
/// Register any installed fonts first. Rendering doesn't search the system.
///
/// # Errors
///
/// [`RenderError::Scale`] if the scale isn't a finite number above 0, or
/// [`RenderError::Size`] if the image would be empty or have more than [`MAX_PIXELS`].
pub fn render_with_fonts(
    commands: &[Command],
    theme: &Theme,
    size: Size,
    fonts: &FontRegistry,
) -> Result<Image, RenderError> {
    if !(size.scale > 0.0 && size.scale.is_finite()) {
        return Err(RenderError::Scale);
    }
    let refused = RenderError::Size {
        width: size.width,
        height: size.height,
    };
    let (width, height) = image_size(size).ok_or(refused.clone())?;
    let pixmap = Pixmap::new(width, height).ok_or(refused)?;
    let mut canvas = SkiaCanvas::new(pixmap, theme, fonts);
    // The surface covers the whole image, so the background reaches its last row and column
    // when the scale doesn't divide them evenly.
    let surface = Surface {
        width: f64::from(width) / size.scale,
        height: f64::from(height) / size.scale,
        ratio: size.scale,
    };
    achart_frontend_canvas::draw(commands, theme, surface, &mut canvas);
    let (pixmap, missing) = canvas.finish();
    Ok(Image { pixmap, missing })
}

/// A rendered draw list. Two images are equal if their pixels are.
#[derive(Clone)]
pub struct Image {
    pixmap: Pixmap,
    missing: Vec<String>,
}

impl PartialEq for Image {
    fn eq(&self, other: &Self) -> bool {
        self.pixmap == other.pixmap
    }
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

    /// The named and generic families the text asked for and the registry lacked, once each in
    /// drawing order. That text is drawn in the next font of its list, or in a fallback.
    #[must_use]
    pub fn missing_families(&self) -> &[String] {
        &self.missing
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

/// Measures text as [`render`] or [`render_with_fonts`] draws it.
///
/// It shapes each run at its size times the scale, as `render` draws it at a [`Size`] of that
/// scale, and gives metrics in the draw list's pixels.
#[derive(Clone, Debug)]
pub struct CpuMeasure {
    fonts: Arc<FontRegistry>,
    theme: Arc<Theme>,
    scale: f64,
}

impl CpuMeasure {
    /// Measures in bundled Inter at `scale` image pixels per draw-list pixel.
    /// Use [`Self::with_fonts`] for a custom theme and app fonts.
    ///
    /// # Errors
    ///
    /// [`RenderError::Scale`] if `scale` isn't a finite number above 0, and
    /// [`RenderError::FontUnreadable`] if the built-in font doesn't load.
    pub fn new(scale: f64) -> Result<Self, RenderError> {
        let fonts = FontRegistry::new().ok_or(RenderError::FontUnreadable)?;
        Self::with_fonts(scale, &Theme::default(), Arc::new(fonts))
    }

    /// Measures with the registered fonts and a snapshot of the theme.
    ///
    /// Recreate the measurer when the theme changes. Runs with [resolved families](achart_draw::Font::Resolved)
    /// keep those families even when the theme names others.
    ///
    /// # Errors
    ///
    /// [`RenderError::Scale`] if `scale` isn't a finite number above 0.
    pub fn with_fonts(
        scale: f64,
        theme: &Theme,
        fonts: Arc<FontRegistry>,
    ) -> Result<Self, RenderError> {
        if !(scale > 0.0 && scale.is_finite()) {
            return Err(RenderError::Scale);
        }
        Ok(Self {
            fonts,
            theme: Arc::new(theme.clone()),
            scale,
        })
    }
}

impl Measure for CpuMeasure {
    fn measure(&self, run: &Run<'_>) -> Metrics {
        selection(&self.theme, &self.fonts, run).measure(run, self.scale)
    }
}

fn selection(theme: &Theme, fonts: &FontRegistry, run: &Run<'_>) -> FontSelection {
    fonts.select(theme.families(&run.font), theme.weight(run.weight))
}

/// Why a draw list couldn't be rendered or encoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenderError {
    /// The scale isn't a finite number above 0.
    Scale,
    /// An image of a surface `width` by `height` pixels, at its scale, would be empty or have
    /// more than [`MAX_PIXELS`].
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
                "a surface of {width} by {height} pixels makes an image that is empty or larger \
                 than 8192 by 8192"
            ),
            Self::FontUnreadable => write!(f, "the built-in font didn't load"),
            Self::Png(message) => write!(f, "couldn't encode the PNG: {message}"),
        }
    }
}

impl std::error::Error for RenderError {}

/// The width and height in pixels of the image of `size`, or `None` if it would have more than
/// [`MAX_PIXELS`]. An empty one is left for `Pixmap::new` to refuse.
fn image_size(size: Size) -> Option<(u32, u32)> {
    let width = image_pixels(size.width, size.scale)?;
    let height = image_pixels(size.height, size.scale)?;
    (u64::from(width) * u64::from(height) <= MAX_PIXELS).then_some((width, height))
}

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
