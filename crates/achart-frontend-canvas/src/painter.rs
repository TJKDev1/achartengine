//! The mapping from each draw command to canvas calls.

use alloc::format;
use alloc::string::String;

use achart_draw::theme::{ColorToken, Theme};
use achart_draw::{Color, Command, Paint, Point, Rect, Stroke};

use crate::font::{TEXT_FAMILIES, TEXT_WEIGHT, css_font};
use crate::grid::Grid;
use crate::{Canvas2d, Surface};

/// Draws commands onto one canvas for one frame.
pub(crate) struct Painter<'a, C> {
    canvas: &'a mut C,
    theme: &'a Theme,
    grid: Grid,
    /// Where the canvas's `(0, 0)` lies on the surface, in CSS pixels: the sum of the offsets of
    /// the clips around the current command.
    origin: Origin,
    styles: Styles,
}

#[derive(Clone, Copy, Default)]
struct Origin {
    x: f64,
    y: f64,
}

/// The styles last set on the canvas, so a call that would set the same value again is skipped.
/// A draw list draws many commands in the same few colours. `None` is a style not set this frame.
#[derive(Clone, Default)]
struct Styles {
    fill: Option<Color>,
    stroke: Option<Color>,
    line_width: Option<f64>,
    font: Option<String>,
}

impl<'a, C: Canvas2d> Painter<'a, C> {
    /// A painter for a surface with `ratio` device pixels per CSS pixel, which must be above 0.
    pub(crate) fn new(canvas: &'a mut C, theme: &'a Theme, ratio: f64) -> Self {
        Self {
            canvas,
            theme,
            grid: Grid { ratio },
            origin: Origin::default(),
            styles: Styles::default(),
        }
    }

    /// Scales from CSS to device pixels and fills `surface` with the background colour.
    pub(crate) fn clear(&mut self, surface: Surface) {
        self.canvas.set_transform(self.grid.ratio, 0.0, 0.0);
        self.fill_style(Paint::Token(ColorToken::Background));
        self.canvas
            .fill_rect(0.0, 0.0, surface.width, surface.height);
    }

    /// Draws `command`.
    pub(crate) fn command(&mut self, command: &Command) {
        match command {
            Command::FillRects { color, rects } => self.fill_rects(*color, rects),
            Command::FillTriangles { color, triangles } => self.fill_triangles(*color, triangles),
            Command::Segments { stroke, segments } => self.segments(*stroke, segments),
            Command::Polyline { stroke, points } => self.polyline(*stroke, points),
            // #344 maps the font and the weight to Canvas2D.
            Command::Text {
                origin,
                content,
                size,
                color,
                ..
            } => self.text(*origin, content, self.theme.pixels(*size), *color),
            Command::Clip {
                offset,
                rect,
                commands,
            } => self.clip(*offset, *rect, commands),
        }
    }

    /// Draws `commands` translated by `offset` and clipped to `rect`, whose edges go on the
    /// nearest device pixels. A clip with a field that isn't finite, or with no area left after
    /// rounding, draws nothing.
    ///
    /// `restore` sets the canvas's styles back to what they were at `save`, so the painter's
    /// record of them goes back too.
    fn clip(&mut self, offset: Point, rect: Rect, commands: &[Command]) {
        let fields = [rect.x, rect.y, rect.width, rect.height, offset.x, offset.y];
        if !fields.iter().all(|field| field.is_finite()) {
            return;
        }
        let (dx, dy) = (f64::from(offset.x), f64::from(offset.y));
        let origin = Origin {
            x: self.origin.x + dx,
            y: self.origin.y + dy,
        };
        let across = self
            .grid
            .clip_span(origin.x, f64::from(rect.x), f64::from(rect.width));
        let down = self
            .grid
            .clip_span(origin.y, f64::from(rect.y), f64::from(rect.height));
        if across.length <= 0.0 || down.length <= 0.0 {
            return;
        }
        self.canvas.save();
        self.canvas.translate(dx, dy);
        self.canvas.begin_path();
        self.canvas
            .rect(across.start, down.start, across.length, down.length);
        self.canvas.clip();
        let outer = (self.origin, self.styles.clone());
        self.origin = origin;
        for command in commands {
            self.command(command);
        }
        self.canvas.restore();
        (self.origin, self.styles) = outer;
    }

    /// Fills `rects` as one path, each with its edges on device pixels. A rectangle with no width
    /// or height, or with a field that isn't finite, is left out.
    fn fill_rects(&mut self, color: Paint, rects: &[Rect]) {
        self.fill_style(color);
        self.canvas.begin_path();
        for rect in rects {
            let fields = [rect.x, rect.y, rect.width, rect.height];
            let has_area = rect.width != 0.0 && rect.height != 0.0;
            if !has_area || !fields.iter().all(|field| field.is_finite()) {
                continue;
            }
            let across = self
                .grid
                .span(self.origin.x, f64::from(rect.x), f64::from(rect.width));
            let down = self
                .grid
                .span(self.origin.y, f64::from(rect.y), f64::from(rect.height));
            self.canvas
                .rect(across.start, down.start, across.length, down.length);
        }
        self.canvas.fill();
    }

    /// Fills `triangles` as one path, so the triangles of an area leave no seams between them. A
    /// triangle with a corner that isn't finite is left out.
    fn fill_triangles(&mut self, color: Paint, triangles: &[[Point; 3]]) {
        self.fill_style(color);
        self.canvas.begin_path();
        for &[a, b, c] in triangles {
            if ![a, b, c].into_iter().all(is_finite) {
                continue;
            }
            self.canvas.move_to(f64::from(a.x), f64::from(a.y));
            self.canvas.line_to(f64::from(b.x), f64::from(b.y));
            self.canvas.line_to(f64::from(c.x), f64::from(c.y));
            self.canvas.close_path();
        }
        self.canvas.fill();
    }

    /// Strokes `segments` as one path. A segment with an end that isn't finite is left out.
    fn segments(&mut self, stroke: Stroke, segments: &[[Point; 2]]) {
        let Some(pixels) = self.line_style(stroke) else {
            return;
        };
        self.canvas.begin_path();
        for &[from, to] in segments {
            if !is_finite(from) || !is_finite(to) {
                continue;
            }
            let (x, y) = self.snap_point(from, [Some(to), None], pixels);
            self.canvas.move_to(x, y);
            let (x, y) = self.snap_point(to, [Some(from), None], pixels);
            self.canvas.line_to(x, y);
        }
        self.canvas.stroke();
    }

    /// Strokes the line through `points` as one path. A point that isn't finite breaks the line,
    /// and the next one starts it again, as the wgpu frontend leaves out the two pieces that
    /// touch such a point.
    fn polyline(&mut self, stroke: Stroke, points: &[Point]) {
        let Some(pixels) = self.line_style(stroke) else {
            return;
        };
        self.canvas.begin_path();
        let mut is_drawing = false;
        for (i, &point) in points.iter().enumerate() {
            if !is_finite(point) {
                is_drawing = false;
                continue;
            }
            let previous = i.checked_sub(1).and_then(|previous| points.get(previous));
            let next = points.get(i + 1);
            let (x, y) = self.snap_point(point, [previous.copied(), next.copied()], pixels);
            if is_drawing {
                self.canvas.line_to(x, y);
            } else {
                self.canvas.move_to(x, y);
            }
            is_drawing = true;
        }
        self.canvas.stroke();
    }

    /// Draws `content` at `origin` in the text font of `size` pixels. A size that isn't a finite
    /// number above 0, or an origin that isn't finite, draws nothing.
    fn text(&mut self, origin: Point, content: &str, size: f32, color: Paint) {
        if !(size > 0.0 && size.is_finite() && is_finite(origin)) {
            return;
        }
        self.fill_style(color);
        self.font(css_font(TEXT_WEIGHT, size, TEXT_FAMILIES));
        self.canvas
            .fill_text(content, f64::from(origin.x), f64::from(origin.y));
    }

    /// Sets the stroke colour and line width of `stroke`, and returns the device pixels the line
    /// covers across. A width that isn't a finite number above 0 draws nothing, and returns
    /// `None`.
    fn line_style(&mut self, stroke: Stroke) -> Option<f64> {
        let width = f64::from(self.theme.pixels(stroke.width));
        if !(width > 0.0 && width.is_finite()) {
            return None;
        }
        let pixels = self.grid.line_pixels(width);
        let width = pixels / self.grid.ratio;
        let color = self.theme.paint(stroke.color);
        if self.styles.stroke != Some(color) {
            self.canvas.set_stroke_style(&css_color(color));
            self.styles.stroke = Some(color);
        }
        if self.styles.line_width != Some(width) {
            self.canvas.set_line_width(width);
            self.styles.line_width = Some(width);
        }
        Some(pixels)
    }

    /// Sets the text font.
    fn font(&mut self, font: String) {
        if self.styles.font.as_ref() != Some(&font) {
            self.canvas.set_font(&font);
            self.styles.font = Some(font);
        }
    }

    /// Sets the fill colour of `paint`.
    fn fill_style(&mut self, paint: Paint) {
        let color = self.theme.paint(paint);
        if self.styles.fill != Some(color) {
            self.canvas.set_fill_style(&css_color(color));
            self.styles.fill = Some(color);
        }
    }

    /// Where `point` goes on a line `pixels` device pixels wide that runs from it to each of
    /// `neighbours`. If the line to a neighbour is horizontal, the point's y moves so the line
    /// covers whole device pixels; if it's vertical, its x moves. Other lines keep their ends.
    fn snap_point(&self, point: Point, neighbours: [Option<Point>; 2], pixels: f64) -> (f64, f64) {
        let (mut x, mut y) = (f64::from(point.x), f64::from(point.y));
        for neighbour in neighbours.into_iter().flatten() {
            if same(neighbour.y, point.y) {
                y = self
                    .grid
                    .line_centre(self.origin.y, f64::from(point.y), pixels);
            }
            if same(neighbour.x, point.x) {
                x = self
                    .grid
                    .line_centre(self.origin.x, f64::from(point.x), pixels);
            }
        }
        (x, y)
    }
}

/// `color` as CSS, `#rrggbbaa`.
fn css_color(color: Color) -> String {
    let Color { r, g, b, a } = color;
    format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
}

fn is_finite(point: Point) -> bool {
    point.x.is_finite() && point.y.is_finite()
}

/// Whether two coordinates are exactly equal, which is what makes a line horizontal or vertical.
/// A line a hair off the axis is drawn as it is.
#[expect(
    clippy::float_cmp,
    reason = "series emit axis-aligned lines with the same coordinate at both ends"
)]
fn same(a: f32, b: f32) -> bool {
    a == b
}
