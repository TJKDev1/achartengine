//! Browser frontend of AChartEngine (DESIGN §4.5, ADR 0068): draws draw lists with Canvas2D.
//!
//! [`draw`] maps a list of [`Command`]s to calls on a [`Canvas2d`], the subset of
//! `CanvasRenderingContext2D` the mapping uses. The browser host implements the trait on the real
//! context with `web-sys`; this crate has no browser dependency, so the mapping is tested with a
//! [`Recorder`] that writes the calls down.
//!
//! Commands are in CSS pixels. Each frame sets a transform that scales them by the device pixel
//! ratio, and the mapping moves axis-aligned edges onto the device pixel grid, so a 1-pixel grid
//! line covers whole device pixels instead of blurring across two. A clip translates the canvas
//! by its offset, and snapping adds up the offsets of the clips around a command, so its edges
//! still land on device pixels.
//!
//! [`CanvasMeasure`] measures text with the same canvas calls, for layout to know how wide a
//! label is before it is drawn.
//!
//! Where a command holds something the wgpu frontend can't draw, such as a point that isn't
//! finite, both frontends leave it out, so a draw list looks the same in each.

#![no_std]

extern crate alloc;

mod dash;
mod font;
mod grid;
mod measure;
mod painter;
mod recorder;

pub use font::CanvasFont;
pub use measure::{CachedMeasure, CanvasMeasure, MeasureCache};
pub use recorder::{Call, Recorder};

use achart_draw::Command;
use achart_draw::theme::Theme;

/// The calls on a Canvas2D context that [`draw`] makes, named after the methods and properties of
/// `CanvasRenderingContext2D`.
///
/// Lengths are in the units of the current transform, which [`draw`] sets to CSS pixels.
/// Colours and fonts are CSS strings, such as `#1a2b3cff` and `400 12px system-ui, sans-serif`.
pub trait Canvas2d {
    /// Pushes the transform, the clip and the styles onto the context's stack.
    fn save(&mut self);
    /// Pops the transform, the clip and the styles the last [`save`](Self::save) pushed.
    fn restore(&mut self);
    /// Replaces the transform with one that scales by `scale` and then moves by `(x, y)`.
    fn set_transform(&mut self, scale: f64, x: f64, y: f64);
    /// Moves what is drawn after it by `(x, y)`, in the units of the current transform.
    fn translate(&mut self, x: f64, y: f64);
    /// Sets the colour of fills and text.
    fn set_fill_style(&mut self, color: &str);
    /// Sets the colour of strokes.
    fn set_stroke_style(&mut self, color: &str);
    /// Sets the width of strokes.
    fn set_line_width(&mut self, width: f64);
    /// Sets how the ends of strokes and of their dashes are drawn.
    fn set_line_cap(&mut self, cap: LineCap);
    /// Sets the lengths strokes alternately draw and skip, empty for solid strokes.
    fn set_line_dash(&mut self, pattern: &[f64]);
    /// Sets how far into the dash pattern each subpath of a stroke starts, `lineDashOffset`.
    fn set_line_dash_offset(&mut self, offset: f64);
    /// Sets the font of text.
    fn set_font(&mut self, font: &str);
    /// Sets the font for drawing or measuring, with the same style available as CSS.
    /// The default passes the CSS to [`set_font`](Self::set_font).
    fn set_resolved_font(&mut self, css: &str, _font: CanvasFont<'_>) {
        self.set_font(css);
    }
    /// Starts a new, empty path.
    fn begin_path(&mut self);
    /// Starts a subpath at `(x, y)`.
    fn move_to(&mut self, x: f64, y: f64);
    /// Adds a straight line from the current point to `(x, y)`.
    fn line_to(&mut self, x: f64, y: f64);
    /// Closes the current subpath with a line back to its start.
    fn close_path(&mut self);
    /// Adds a rectangle to the path as its own subpath.
    fn rect(&mut self, x: f64, y: f64, width: f64, height: f64);
    /// Fills the path with the fill style.
    fn fill(&mut self);
    /// Strokes the path with the stroke style and line width.
    fn stroke(&mut self);
    /// Limits what is drawn after it to the inside of the path, and of the clip before it.
    fn clip(&mut self);
    /// Fills a rectangle with the fill style, leaving the path as it is.
    fn fill_rect(&mut self, x: f64, y: f64, width: f64, height: f64);
    /// Draws `text` with the font and fill style, `(x, y)` being the left end of its baseline.
    fn fill_text(&mut self, text: &str, x: f64, y: f64);
    /// Measures `text` in the font, as `measureText` does.
    fn measure_text(&mut self, text: &str) -> TextSize;
}

/// How the ends of a stroke, and of each of its dashes, are drawn: `lineCap`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineCap {
    /// Cut square at the end, `"butt"`.
    Butt,
    /// Rounded with a half circle as wide as the line, `"round"`. A dash of length 0 becomes a
    /// dot.
    Round,
}

/// The size of a text as `measureText` gives it, in the units of the current transform.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextSize {
    /// How far the pen moves across the text, `width`.
    pub width: f64,
    /// How far the font's line reaches above the baseline, `fontBoundingBoxAscent`.
    pub ascent: f64,
    /// How far the font's line reaches below the baseline, `fontBoundingBoxDescent`.
    pub descent: f64,
}

/// The canvas a frame draws on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surface {
    /// The width, in CSS pixels.
    pub width: f64,
    /// The height, in CSS pixels.
    pub height: f64,
    /// Device pixels per CSS pixel, the browser's `devicePixelRatio`: 2 on most phones, and 1.5
    /// on a laptop screen at 150% scaling.
    pub ratio: f64,
}

/// Draws one frame of `commands` onto `canvas`, with the colours and lengths `theme` gives their
/// tokens.
///
/// The frame starts by setting the transform to the surface's ratio and filling the surface with
/// the theme's `color.background`, as the wgpu frontend clears to it. A surface whose width,
/// height or ratio isn't a finite number above 0 draws nothing.
pub fn draw(commands: &[Command], theme: &Theme, surface: Surface, canvas: &mut impl Canvas2d) {
    let is_drawable = [surface.width, surface.height, surface.ratio]
        .into_iter()
        .all(|value| value > 0.0 && value.is_finite());
    if !is_drawable {
        return;
    }
    let mut painter = painter::Painter::new(canvas, theme, surface);
    painter.clear(surface);
    for command in commands {
        painter.command(command);
    }
}

#[cfg(test)]
mod tests;
