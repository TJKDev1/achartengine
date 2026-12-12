//! A [`Canvas2d`] that writes down the calls made on it, for tests without a browser.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Canvas2d, LineCap, TextSize};

/// A [`Canvas2d`] that draws nothing and keeps each call, in order, in `calls`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recorder {
    /// The calls made so far, oldest first.
    pub calls: Vec<Call>,
    /// What [`Canvas2d::measure_text`] gives each `char` of a text: their widths add up, and
    /// every text has this ascent and descent.
    pub char_size: TextSize,
}

/// One call on a [`Canvas2d`], with its arguments.
#[derive(Clone, Debug, PartialEq)]
pub enum Call {
    /// [`Canvas2d::save`].
    Save,
    /// [`Canvas2d::restore`].
    Restore,
    /// [`Canvas2d::set_transform`].
    SetTransform {
        /// The scale.
        scale: f64,
        /// How far right it moves, in device pixels.
        x: f64,
        /// How far down it moves, in device pixels.
        y: f64,
    },
    /// [`Canvas2d::translate`] by this x and y.
    Translate(f64, f64),
    /// [`Canvas2d::set_fill_style`] with this colour.
    SetFillStyle(String),
    /// [`Canvas2d::set_stroke_style`] with this colour.
    SetStrokeStyle(String),
    /// [`Canvas2d::set_line_width`] with this width.
    SetLineWidth(f64),
    /// [`Canvas2d::set_line_cap`] with this cap.
    SetLineCap(LineCap),
    /// [`Canvas2d::set_line_dash`] with this pattern.
    SetLineDash(Vec<f64>),
    /// [`Canvas2d::set_line_dash_offset`] with this offset.
    SetLineDashOffset(f64),
    /// [`Canvas2d::set_font`] with this font.
    SetFont(String),
    /// [`Canvas2d::begin_path`].
    BeginPath,
    /// [`Canvas2d::move_to`] this point.
    MoveTo(f64, f64),
    /// [`Canvas2d::line_to`] this point.
    LineTo(f64, f64),
    /// [`Canvas2d::close_path`].
    ClosePath,
    /// [`Canvas2d::rect`] with this x, y, width and height.
    Rect(f64, f64, f64, f64),
    /// [`Canvas2d::fill`].
    Fill,
    /// [`Canvas2d::stroke`].
    Stroke,
    /// [`Canvas2d::clip`].
    Clip,
    /// [`Canvas2d::fill_rect`] with this x, y, width and height.
    FillRect(f64, f64, f64, f64),
    /// [`Canvas2d::fill_text`] with this text at this point.
    FillText(String, f64, f64),
    /// [`Canvas2d::measure_text`] with this text.
    MeasureText(String),
}

impl Canvas2d for Recorder {
    fn save(&mut self) {
        self.calls.push(Call::Save);
    }

    fn restore(&mut self) {
        self.calls.push(Call::Restore);
    }

    fn translate(&mut self, x: f64, y: f64) {
        self.calls.push(Call::Translate(x, y));
    }

    fn set_transform(&mut self, scale: f64, x: f64, y: f64) {
        self.calls.push(Call::SetTransform { scale, x, y });
    }

    fn set_fill_style(&mut self, color: &str) {
        self.calls.push(Call::SetFillStyle(String::from(color)));
    }

    fn set_stroke_style(&mut self, color: &str) {
        self.calls.push(Call::SetStrokeStyle(String::from(color)));
    }

    fn set_line_width(&mut self, width: f64) {
        self.calls.push(Call::SetLineWidth(width));
    }

    fn set_line_cap(&mut self, cap: LineCap) {
        self.calls.push(Call::SetLineCap(cap));
    }

    fn set_line_dash(&mut self, pattern: &[f64]) {
        self.calls.push(Call::SetLineDash(pattern.to_vec()));
    }

    fn set_line_dash_offset(&mut self, offset: f64) {
        self.calls.push(Call::SetLineDashOffset(offset));
    }

    fn set_font(&mut self, font: &str) {
        self.calls.push(Call::SetFont(String::from(font)));
    }

    fn begin_path(&mut self) {
        self.calls.push(Call::BeginPath);
    }

    fn move_to(&mut self, x: f64, y: f64) {
        self.calls.push(Call::MoveTo(x, y));
    }

    fn line_to(&mut self, x: f64, y: f64) {
        self.calls.push(Call::LineTo(x, y));
    }

    fn close_path(&mut self) {
        self.calls.push(Call::ClosePath);
    }

    fn rect(&mut self, x: f64, y: f64, width: f64, height: f64) {
        self.calls.push(Call::Rect(x, y, width, height));
    }

    fn fill(&mut self) {
        self.calls.push(Call::Fill);
    }

    fn stroke(&mut self) {
        self.calls.push(Call::Stroke);
    }

    fn clip(&mut self) {
        self.calls.push(Call::Clip);
    }

    fn fill_rect(&mut self, x: f64, y: f64, width: f64, height: f64) {
        self.calls.push(Call::FillRect(x, y, width, height));
    }

    fn fill_text(&mut self, text: &str, x: f64, y: f64) {
        self.calls.push(Call::FillText(String::from(text), x, y));
    }

    fn measure_text(&mut self, text: &str) -> TextSize {
        self.calls.push(Call::MeasureText(String::from(text)));
        TextSize {
            width: text.chars().map(|_| self.char_size.width).sum(),
            ..self.char_size
        }
    }
}
