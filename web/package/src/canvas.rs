//! [`Canvas2d`] on the browser's `CanvasRenderingContext2D`, through `web-sys` (ADR 0068).
//!
//! Each call forwards to the context's method or property of the same name, so there is
//! nothing here to test without a browser: `achart-frontend-canvas`'s mapping is tested with the
//! calls it makes, and the browser test checks the pixels.

use achart_web::{Canvas2d, LineCap, TextSize};
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{JsCast as _, JsValue};
use web_sys::CanvasRenderingContext2d;

#[wasm_bindgen]
extern "C" {
    /// The context seen as a holder of `direction`, which web-sys 0.3.107 has no binding for.
    type TextDirection;

    /// Sets the context's `direction`.
    #[wasm_bindgen(method, setter = direction)]
    fn set_direction(this: &TextDirection, direction: &str);
}

/// The page's canvas context, set up for `achart-frontend-canvas`'s mapping to draw on.
#[derive(Debug)]
pub(crate) struct WebCanvas<'a> {
    context: &'a CanvasRenderingContext2d,
}

impl<'a> WebCanvas<'a> {
    /// Wraps `context`, with text placed by the left end of its baseline and laid out left to
    /// right, as the mapping draws it.
    ///
    /// The wrapper sets the canvas's size when it resizes, which resets the context's state, so
    /// the text placement is set again for each frame rather than once. Without `ltr`, a page
    /// whose `dir` is `rtl` would turn `left` into the end of each label.
    pub(crate) fn new(context: &'a CanvasRenderingContext2d) -> Self {
        context.set_text_baseline("alphabetic");
        context.set_text_align("left");
        context
            .unchecked_ref::<TextDirection>()
            .set_direction("ltr");
        Self { context }
    }
}

// Several of the context's methods return a `Result` because the DOM may throw: `setTransform`
// and `translate` only for arguments that aren't numbers, `setLineDash` for a sequence that
// isn't one, and `fillText` and `measureText` never for a string. The mapping passes numbers
// and strings, so the errors can't happen and are dropped.
impl Canvas2d for WebCanvas<'_> {
    fn save(&mut self) {
        self.context.save();
    }

    fn restore(&mut self) {
        self.context.restore();
    }

    fn set_transform(&mut self, scale: f64, x: f64, y: f64) {
        self.context
            .set_transform(scale, 0.0, 0.0, scale, x, y)
            .unwrap_or_default();
    }

    fn translate(&mut self, x: f64, y: f64) {
        self.context.translate(x, y).unwrap_or_default();
    }

    fn set_fill_style(&mut self, color: &str) {
        self.context.set_fill_style_str(color);
    }

    fn set_stroke_style(&mut self, color: &str) {
        self.context.set_stroke_style_str(color);
    }

    fn set_line_width(&mut self, width: f64) {
        self.context.set_line_width(width);
    }

    fn set_line_cap(&mut self, cap: LineCap) {
        let cap = match cap {
            LineCap::Butt => "butt",
            LineCap::Round => "round",
        };
        self.context.set_line_cap(cap);
    }

    fn set_line_dash(&mut self, pattern: &[f64]) {
        // A `Float64Array`, which `setLineDash` takes as the sequence of numbers it is.
        let pattern = JsValue::from(pattern.to_vec());
        self.context.set_line_dash(&pattern).unwrap_or_default();
    }

    fn set_line_dash_offset(&mut self, offset: f64) {
        self.context.set_line_dash_offset(offset);
    }

    fn set_font(&mut self, font: &str) {
        self.context.set_font(font);
    }

    fn begin_path(&mut self) {
        self.context.begin_path();
    }

    fn move_to(&mut self, x: f64, y: f64) {
        self.context.move_to(x, y);
    }

    fn line_to(&mut self, x: f64, y: f64) {
        self.context.line_to(x, y);
    }

    fn close_path(&mut self) {
        self.context.close_path();
    }

    fn rect(&mut self, x: f64, y: f64, width: f64, height: f64) {
        self.context.rect(x, y, width, height);
    }

    fn fill(&mut self) {
        self.context.fill();
    }

    fn stroke(&mut self) {
        self.context.stroke();
    }

    fn clip(&mut self) {
        self.context.clip();
    }

    fn fill_rect(&mut self, x: f64, y: f64, width: f64, height: f64) {
        self.context.fill_rect(x, y, width, height);
    }

    fn fill_text(&mut self, text: &str, x: f64, y: f64) {
        self.context.fill_text(text, x, y).unwrap_or_default();
    }

    fn measure_text(&mut self, text: &str) -> TextSize {
        self.context
            .measure_text(text)
            .map(|metrics| TextSize {
                width: metrics.width(),
                ascent: metrics.font_bounding_box_ascent(),
                descent: metrics.font_bounding_box_descent(),
            })
            .unwrap_or_default()
    }
}
