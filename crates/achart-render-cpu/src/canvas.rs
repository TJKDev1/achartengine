//! The Canvas2D calls of `achart-frontend-canvas`, answered by drawing into a tiny-skia pixmap.
//!
//! Each call does what `CanvasRenderingContext2D` does, for the arguments the canvas frontend
//! passes: lengths in the units of the current transform, colours as `#rrggbbaa` and resolved fonts.
//! The canvas keeps the previous style when it can't read a new one.

use std::collections::BTreeMap;

use achart_draw::text::Run;
use achart_draw::theme::{FontToken, Theme, WeightToken};
use achart_draw::{Color, Font, Weight};
use achart_frontend_canvas::{Canvas2d, CanvasFont, LineCap, TextSize};
use achart_text::{FontId, FontRegistry, GlyphKey, GlyphMask, PreparedFont};
use tiny_skia::{
    ColorU8, FillRule, Mask, Paint, PathBuilder, Pixmap, PixmapPaint, Point, Stroke, StrokeDash,
    Transform,
};

/// A canvas that draws into a pixmap.
pub(crate) struct SkiaCanvas<'a> {
    pixmap: Pixmap,
    theme: &'a Theme,
    fonts: &'a FontRegistry,
    /// The families the text drawn so far asked for and `fonts` lacks, once each.
    missing: Vec<String>,
    /// Every glyph drawn so far, `None` for one with no ink.
    masks: BTreeMap<(FontId, GlyphKey), Option<GlyphMask>>,
    path: PathBuilder,
    state: State,
    /// The states [`save`](Canvas2d::save) pushed, innermost last.
    saved: Vec<State>,
}

/// What `save` keeps and `restore` brings back: the transform, the clip and the styles.
#[derive(Clone)]
struct State {
    transform: Transform,
    /// What may be drawn on, or `None` for the whole pixmap.
    clip: Option<Mask>,
    fill: Color,
    stroke: Color,
    line_width: f32,
    line_cap: LineCap,
    /// The lengths drawn and skipped in turn, empty for a solid line. Always even.
    line_dash: Vec<f32>,
    line_dash_offset: f32,
    font: Font,
    weight: Weight,
    /// The font size, in the units of the transform.
    font_size: f32,
}

impl State {
    fn run<'a>(&self, content: &'a str) -> Run<'a> {
        Run {
            content,
            size: self.font_size,
            font: self.font.clone(),
            weight: self.weight,
        }
    }
}

impl Default for State {
    /// A new context's state: no transform or clip, black, 1 wide, butt caps, solid and 10px.
    fn default() -> Self {
        Self {
            transform: Transform::identity(),
            clip: None,
            fill: Color::rgb(0, 0, 0),
            stroke: Color::rgb(0, 0, 0),
            line_width: 1.0,
            line_cap: LineCap::Butt,
            line_dash: Vec::new(),
            line_dash_offset: 0.0,
            font: FontToken::Ui.into(),
            weight: WeightToken::Text.into(),
            font_size: 10.0,
        }
    }
}

impl<'a> SkiaCanvas<'a> {
    /// A canvas that draws on `pixmap` and selects text faces from `fonts`.
    pub(crate) fn new(pixmap: Pixmap, theme: &'a Theme, fonts: &'a FontRegistry) -> Self {
        Self {
            pixmap,
            theme,
            fonts,
            missing: Vec::new(),
            masks: BTreeMap::new(),
            path: PathBuilder::new(),
            state: State::default(),
            saved: Vec::new(),
        }
    }

    /// The pixmap with what was drawn on it, and the families its text couldn't use.
    pub(crate) fn finish(self) -> (Pixmap, Vec<String>) {
        (self.pixmap, self.missing)
    }
}

impl Canvas2d for SkiaCanvas<'_> {
    fn save(&mut self) {
        self.saved.push(self.state.clone());
    }

    fn restore(&mut self) {
        if let Some(state) = self.saved.pop() {
            self.state = state;
        }
    }

    fn set_transform(&mut self, scale: f64, x: f64, y: f64) {
        let (scale, x, y) = (to_f32(scale), to_f32(x), to_f32(y));
        self.state.transform = Transform::from_row(scale, 0.0, 0.0, scale, x, y);
    }

    fn translate(&mut self, x: f64, y: f64) {
        self.state.transform = self.state.transform.pre_translate(to_f32(x), to_f32(y));
    }

    fn set_fill_style(&mut self, color: &str) {
        if let Some(color) = Color::parse(color) {
            self.state.fill = color;
        }
    }

    fn set_stroke_style(&mut self, color: &str) {
        if let Some(color) = Color::parse(color) {
            self.state.stroke = color;
        }
    }

    fn set_line_width(&mut self, width: f64) {
        let width = to_f32(width);
        if width > 0.0 && width.is_finite() {
            self.state.line_width = width;
        }
    }

    fn set_line_cap(&mut self, cap: LineCap) {
        self.state.line_cap = cap;
    }

    /// Sets the dash pattern, repeating an odd list once, as `setLineDash` does. A list with a
    /// length that is negative or not finite is ignored.
    fn set_line_dash(&mut self, pattern: &[f64]) {
        if !pattern
            .iter()
            .all(|length| *length >= 0.0 && length.is_finite())
        {
            return;
        }
        let repeats = if pattern.len() % 2 == 1 { 2 } else { 1 };
        let lengths = pattern.iter().map(|length| to_f32(*length));
        self.state.line_dash = lengths.cycle().take(pattern.len() * repeats).collect();
    }

    fn set_line_dash_offset(&mut self, offset: f64) {
        let offset = to_f32(offset);
        if offset.is_finite() {
            self.state.line_dash_offset = offset;
        }
    }

    fn set_font(&mut self, font: &str) {
        if let Some(size) = font_size(font) {
            self.state.font = FontToken::Ui.into();
            self.state.weight = WeightToken::Text.into();
            self.state.font_size = size;
        }
    }

    fn set_resolved_font(&mut self, _css: &str, font: CanvasFont<'_>) {
        self.state.font = font.resolved();
        self.state.weight = Weight::Number(font.weight);
        self.state.font_size = font.size;
    }

    fn begin_path(&mut self) {
        self.path = PathBuilder::new();
    }

    fn move_to(&mut self, x: f64, y: f64) {
        self.path.move_to(to_f32(x), to_f32(y));
    }

    /// Adds a line to `(x, y)`, or starts a subpath there if the path is empty, as `lineTo`
    /// does.
    fn line_to(&mut self, x: f64, y: f64) {
        if self.path.is_empty() {
            self.path.move_to(to_f32(x), to_f32(y));
        } else {
            self.path.line_to(to_f32(x), to_f32(y));
        }
    }

    fn close_path(&mut self) {
        self.path.close();
    }

    /// Adds the rectangle as a closed subpath, going right from `(x, y)` first. A negative
    /// width or height reaches left or up, as `rect` does.
    fn rect(&mut self, x: f64, y: f64, width: f64, height: f64) {
        let (left, top) = (to_f32(x), to_f32(y));
        let (right, bottom) = (to_f32(x + width), to_f32(y + height));
        self.path.move_to(left, top);
        self.path.line_to(right, top);
        self.path.line_to(right, bottom);
        self.path.line_to(left, bottom);
        self.path.close();
    }

    fn fill(&mut self) {
        let Some(path) = self.path.clone().finish() else {
            return;
        };
        let paint = paint(self.state.fill);
        let State {
            transform, clip, ..
        } = &self.state;
        self.pixmap
            .fill_path(&path, &paint, FillRule::Winding, *transform, clip.as_ref());
    }

    fn stroke(&mut self) {
        let Some(path) = self.path.clone().finish() else {
            return;
        };
        let state = &self.state;
        let stroke = Stroke {
            width: state.line_width,
            // The canvas default, which a browser draws the corners of a line with.
            miter_limit: 10.0,
            line_cap: match state.line_cap {
                LineCap::Butt => tiny_skia::LineCap::Butt,
                LineCap::Round => tiny_skia::LineCap::Round,
            },
            line_join: tiny_skia::LineJoin::Miter,
            dash: StrokeDash::new(state.line_dash.clone(), state.line_dash_offset),
        };
        let paint = paint(state.stroke);
        self.pixmap
            .stroke_path(&path, &paint, &stroke, state.transform, state.clip.as_ref());
    }

    /// Limits drawing to the inside of the path, and of the clip before. Edges aren't
    /// antialiased: the canvas frontend puts a clip's edges on whole pixels.
    fn clip(&mut self) {
        let Some(path) = self.path.clone().finish() else {
            // An empty path has no inside, so nothing shows.
            self.state.clip = Mask::new(self.pixmap.width(), self.pixmap.height());
            return;
        };
        let transform = self.state.transform;
        if let Some(clip) = &mut self.state.clip {
            clip.intersect_path(&path, FillRule::Winding, false, transform);
        } else if let Some(mut clip) = Mask::new(self.pixmap.width(), self.pixmap.height()) {
            clip.fill_path(&path, FillRule::Winding, false, transform);
            self.state.clip = Some(clip);
        }
    }

    fn fill_rect(&mut self, x: f64, y: f64, width: f64, height: f64) {
        let path = core::mem::take(&mut self.path);
        self.rect(x, y, width, height);
        self.fill();
        self.path = path;
    }

    /// Draws `text` with its baseline's left end at `(x, y)`, its glyphs placed and drawn by
    /// `achart-text` at the scaled size where they land, as the wgpu frontend draws them.
    fn fill_text(&mut self, text: &str, x: f64, y: f64) {
        let mut origin = Point::from_xy(to_f32(x), to_f32(y));
        self.state.transform.map_point(&mut origin);
        let origin = achart_draw::Point::new(origin.x, origin.y);
        let size = self.state.font_size * self.scale();
        let color = self.state.fill;
        let fonts = crate::selection(self.theme, self.fonts, &self.state.run(text));
        for name in fonts.missing_families() {
            if !self.missing.contains(name) {
                self.missing.push(name.clone());
            }
        }
        for (font, glyph) in fonts.place(origin, text, size) {
            let Some(mask) = self.mask(font, glyph.key) else {
                continue;
            };
            let at = (whole(glyph.x) + mask.left, whole(glyph.y) + mask.top);
            self.blend_mask(&mask, at, color);
        }
    }

    /// Measures `text` in the font as it is drawn at the transform's scale.
    fn measure_text(&mut self, text: &str) -> TextSize {
        let run = self.state.run(text);
        let metrics =
            crate::selection(self.theme, self.fonts, &run).measure(&run, f64::from(self.scale()));
        TextSize {
            width: f64::from(metrics.advance),
            ascent: f64::from(metrics.ascent),
            descent: f64::from(metrics.descent),
        }
    }
}

impl SkiaCanvas<'_> {
    /// Draws `mask` in `color` with its top-left corner at `(x, y)` on the pixmap, inside the
    /// clip.
    fn blend_mask(&mut self, mask: &GlyphMask, (x, y): (i32, i32), color: Color) {
        let Some(mut tinted) = Pixmap::new(mask.width, mask.height) else {
            return;
        };
        for (pixel, &coverage) in tinted.pixels_mut().iter_mut().zip(&mask.coverage) {
            let alpha = u16::from(color.a) * u16::from(coverage) / 255;
            let alpha = u8::try_from(alpha).unwrap_or(u8::MAX);
            *pixel = ColorU8::from_rgba(color.r, color.g, color.b, alpha).premultiply();
        }
        self.pixmap.draw_pixmap(
            x,
            y,
            tinted.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            self.state.clip.as_ref(),
        );
    }

    /// The glyph mask `key` names, drawn once and kept.
    fn mask(&mut self, font: &PreparedFont, key: GlyphKey) -> Option<GlyphMask> {
        self.masks
            .entry((font.id(), key))
            .or_insert_with(|| font.draw(key))
            .clone()
    }

    /// The scale of the transform, from the units of the canvas to pixels. The canvas frontend
    /// only scales evenly and moves, so x's scale is y's.
    fn scale(&self) -> f32 {
        self.state.transform.sx
    }
}

/// A solid, antialiased paint of `color`.
fn paint(color: Color) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(color.r, color.g, color.b, color.a);
    paint
}

/// The size in pixels of a CSS font such as `400 12px "Inter", sans-serif`: the first word that
/// is a number of pixels. `None` if there is none, or it isn't a finite number above 0.
fn font_size(font: &str) -> Option<f32> {
    let size = font
        .split_whitespace()
        .find_map(|word| word.strip_suffix("px")?.parse::<f32>().ok())?;
    (size > 0.0 && size.is_finite()).then_some(size)
}

/// A whole number of pixels from `achart-text`, which rounds pen positions, as an `i32`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a glyph that lands more than 2^31 pixels away is off the pixmap either way"
)]
const fn whole(pixels: f32) -> i32 {
    pixels as i32
}

/// A length or position from the canvas frontend, which works in `f64`, as the `f32` tiny-skia
/// draws with.
#[expect(
    clippy::cast_possible_truncation,
    reason = "positions on a pixmap are far inside f32's range, and f32 resolves them to well \
              under a hundredth of a pixel"
)]
const fn to_f32(value: f64) -> f32 {
    value as f32
}

#[cfg(test)]
mod tests;
