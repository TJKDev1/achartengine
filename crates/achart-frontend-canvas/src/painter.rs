//! The mapping from each draw command to canvas calls.

use alloc::string::String;
use alloc::vec::Vec;

use achart_draw::theme::{ColorToken, Theme};
use achart_draw::{Color, Command, Font, Length, Paint, Point, Rect, Stroke, Weight, shadow};

use crate::dash::{Bounds, Dashes, Run, visible, wrap};
use crate::font::{css_font, push_hex};
use crate::grid::{Grid, Span};
use crate::{Canvas2d, LineCap, Surface};

/// Draws commands onto one canvas for one frame.
pub(crate) struct Painter<'a, C> {
    canvas: &'a mut C,
    theme: &'a Theme,
    grid: Grid,
    /// Where the canvas's `(0, 0)` lies on the surface, in CSS pixels: the sum of the offsets of
    /// the clips around the current command.
    origin: Origin,
    /// Where the current command may draw on the surface: the surface, cut down by the clips
    /// around the command, in CSS pixels.
    clip: Bounds,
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
    line_cap: Option<LineCap>,
    line_dash: Option<Vec<f64>>,
    line_dash_offset: Option<f64>,
    font: Option<String>,
}

/// A stroke's width and dashes once its tokens are resolved.
struct Line {
    /// The device pixels the line covers across, from [`Grid::line_pixels`].
    pixels: f64,
    /// The width drawn, in CSS pixels.
    width: f64,
    /// `None` for a solid line.
    dashes: Option<Dashes>,
}

/// Where a dashed path has got to.
#[derive(Clone, Copy, Default)]
struct Pen {
    /// Whether the last subpath ends where the next piece of a polyline starts, so the piece
    /// carries it on.
    is_open: bool,
    /// The dash offset the path is stroked with, in pixels into the pattern: where each of its
    /// subpaths starts in it.
    offset: f64,
}

impl<'a, C: Canvas2d> Painter<'a, C> {
    /// A painter for `surface`, whose ratio must be above 0.
    pub(crate) fn new(canvas: &'a mut C, theme: &'a Theme, surface: Surface) -> Self {
        Self {
            canvas,
            theme,
            grid: Grid {
                ratio: surface.ratio,
            },
            origin: Origin::default(),
            clip: Bounds {
                left: 0.0,
                top: 0.0,
                right: surface.width,
                bottom: surface.height,
            },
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
            Command::StrokeRects { stroke, rects } => self.stroke_rects(*stroke, rects),
            Command::Text {
                origin,
                content,
                size,
                color,
                font,
                weight,
            } => {
                let font = TextFont {
                    font,
                    weight: *weight,
                    size: self.theme.pixels(*size),
                };
                self.text(*origin, content, font, *color);
            }
            Command::Shadow {
                rect,
                radius,
                color,
                offset,
                blur,
            } => self.shadow(*rect, *radius, *color, [*offset, *blur]),
            Command::Clip {
                offset,
                rect,
                commands,
            } => self.clip(*offset, *rect, commands),
        }
    }

    /// Fills the bands of a shadow of `rect` moved down by `offset` and blurred by `blur`, which
    /// every frontend draws alike ([`shadow::bands`]).
    fn shadow(&mut self, rect: Rect, radius: Length, color: Paint, [offset, blur]: [Length; 2]) {
        let color = self.theme.paint(color, Theme::BACKGROUND_STEP);
        let bands = shadow::bands(
            rect,
            self.theme.pixels(radius),
            self.theme.pixels(offset),
            self.theme.pixels(blur),
            color,
        );
        for band in bands {
            self.fill_triangles(Paint::Color(band.color), &band.triangles);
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
        let clip = Bounds {
            left: origin.x + across.start,
            top: origin.y + down.start,
            right: origin.x + across.start + across.length,
            bottom: origin.y + down.start + down.length,
        };
        let outer = (self.origin, self.clip, self.styles.clone());
        self.origin = origin;
        self.clip = self.clip.intersect(clip);
        for command in commands {
            self.command(command);
        }
        self.canvas.restore();
        (self.origin, self.clip, self.styles) = outer;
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
    ///
    /// Each segment is its own subpath, so a dash pattern starts again at each, with the offset
    /// at 0.
    fn segments(&mut self, stroke: Stroke, segments: &[[Point; 2]]) {
        let Some(line) = self.line_style(stroke) else {
            return;
        };
        self.canvas.begin_path();
        for &[from, to] in segments {
            if !is_finite(from) || !is_finite(to) {
                continue;
            }
            let start = self.snap_point(from, [Some(to), None], line.pixels);
            let end = self.snap_point(to, [Some(from), None], line.pixels);
            if line.dashes.is_none() {
                self.canvas.move_to(start.0, start.1);
                self.canvas.line_to(end.0, end.1);
            } else if let Some(run) = Run::new(start, end) {
                // Each segment starts the pattern again, so no pen carries over.
                self.dashed_piece(&run, 0.0, Pen::default(), &line);
            }
        }
        self.stroke_path(&line);
    }

    /// Strokes the line through `points` as one path. A point that isn't finite breaks the line,
    /// and the next one starts it again, as the wgpu frontend leaves out the two pieces that
    /// touch such a point.
    ///
    /// A dash pattern runs on through the corners, and on across a break, as in the wgpu
    /// frontend.
    fn polyline(&mut self, stroke: Stroke, points: &[Point]) {
        let Some(line) = self.line_style(stroke) else {
            return;
        };
        self.canvas.begin_path();
        let snapped = self.snapped_points(points, line.pixels);
        if line.dashes.is_some() {
            self.dashed_polyline(&snapped, &line);
        } else {
            let mut is_drawing = false;
            for point in snapped {
                match point {
                    Some((x, y)) if is_drawing => self.canvas.line_to(x, y),
                    Some((x, y)) => self.canvas.move_to(x, y),
                    None => {}
                }
                is_drawing = point.is_some();
            }
        }
        self.stroke_path(&line);
    }

    /// Strokes the outline of each of `rects` inside its edge, as one path.
    ///
    /// A rectangle's edges go on device pixels as a fill's do, so the outline lines up with the
    /// body it borders, and the line, a whole number of device pixels wide, moves in by half its
    /// width, so it covers whole device pixels inside the edges. A rectangle at most twice the
    /// line's width across either way has no inside left, and is filled in the line's colour
    /// instead. A rectangle with no width or height, or with a field that isn't finite, is left
    /// out. With no rectangle to outline, the stroke's style isn't set.
    fn stroke_rects(&mut self, stroke: Stroke, rects: &[Rect]) {
        let Some(pixels) = self.line_pixels(stroke.width) else {
            return;
        };
        let line_width = pixels / self.grid.ratio;
        let (mut outlined, mut solid) = (Vec::new(), Vec::new());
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
            let across_line = 2.0 * line_width;
            if across.length <= across_line || down.length <= across_line {
                solid.push((across, down));
            } else {
                outlined.push((across, down));
            }
        }
        if !outlined.is_empty() {
            self.outline_spans(stroke, &outlined);
        }
        if solid.is_empty() {
            return;
        }
        self.fill_style(stroke.color);
        self.canvas.begin_path();
        for (across, down) in solid {
            self.canvas
                .rect(across.start, down.start, across.length, down.length);
        }
        self.canvas.fill();
    }

    /// Strokes the outline of each rectangle in `spans`, snapped and wider than twice the line,
    /// moved in by half the line's width.
    fn outline_spans(&mut self, stroke: Stroke, spans: &[(Span, Span)]) {
        let Some(line) = self.line_style(stroke) else {
            return;
        };
        self.canvas.begin_path();
        for (across, down) in spans {
            let half = line.width / 2.0;
            let (left, top) = (across.start + half, down.start + half);
            let (width, height) = (across.length - line.width, down.length - line.width);
            if line.dashes.is_some() {
                let (right, bottom) = (left + width, top + height);
                let around = [
                    Some((left, top)),
                    Some((right, top)),
                    Some((right, bottom)),
                    Some((left, bottom)),
                    Some((left, top)),
                ];
                self.dashed_polyline(&around, &line);
            } else {
                self.canvas.rect(left, top, width, height);
            }
        }
        self.stroke_path(&line);
    }

    /// Each of `points` where it goes on a line `pixels` device pixels wide, or `None` for one
    /// that isn't finite.
    fn snapped_points(&self, points: &[Point], pixels: f64) -> Vec<Option<(f64, f64)>> {
        let mut snapped = Vec::with_capacity(points.len());
        for (i, &point) in points.iter().enumerate() {
            if !is_finite(point) {
                snapped.push(None);
                continue;
            }
            let previous = i.checked_sub(1).and_then(|previous| points.get(previous));
            let next = points.get(i + 1);
            snapped.push(Some(self.snap_point(
                point,
                [previous.copied(), next.copied()],
                pixels,
            )));
        }
        snapped
    }

    /// Adds the dashed line through `points` to the path, keeping how far into the pattern each
    /// piece starts: the length of the pieces before it, leaving out those that touch a point
    /// that isn't finite.
    fn dashed_polyline(&mut self, points: &[Option<(f64, f64)>], line: &Line) {
        let mut phase = 0.0;
        let mut pen = Pen::default();
        for pair in points.windows(2) {
            let Some(&[Some(from), Some(to)]) = pair.get(..2) else {
                pen.is_open = false;
                continue;
            };
            // A piece with no length has no direction to lay dashes along; the line carries on
            // from the same point.
            if let Some(run) = Run::new(from, to) {
                pen = self.dashed_piece(&run, phase, pen, line);
                phase += run.length;
            }
        }
    }

    /// Adds the part of `run` near the clip to the path, `phase` pixels into the dash pattern,
    /// and returns where the path has got to.
    ///
    /// The part starts at a whole repeat of the pattern measured from where the path's
    /// subpaths start, so its dashes lie where they would on the whole run. When the run's start
    /// is in view and doesn't carry on the subpath before it, the part can't start before it,
    /// where it would show. If the run's start isn't on a whole repeat, the path so far is
    /// stroked and a new one starts with the dash offset at `phase`, so the part starts at the
    /// run's start.
    fn dashed_piece(&mut self, run: &Run, phase: f64, mut pen: Pen, line: &Line) -> Pen {
        let origin = (self.origin.x, self.origin.y);
        let near = visible(run, origin, self.clip, line.width);
        let (Some(dashes), Some(near)) = (&line.dashes, near) else {
            pen.is_open = false;
            return pen;
        };
        let starts_in_view = near.0 == 0.0;
        let carries_on = starts_in_view && pen.is_open;
        let mut cut = dashes.cut(phase - pen.offset, near);
        if starts_in_view && !carries_on && cut.0 != 0.0 {
            self.stroke_path(line);
            self.canvas.begin_path();
            pen.offset = wrap(phase, dashes.period);
            self.dash_style(dashes, pen.offset);
            // The run's start is 0 pixels into the new path's pattern. Taking `phase - pen.offset`
            // instead can round to a hair under a whole repeat and start the cut a repeat early.
            cut = dashes.cut(0.0, near);
        }
        let (start, end) = cut;
        if !carries_on {
            let (x, y) = run.at(start);
            self.canvas.move_to(x, y);
        }
        let (x, y) = run.at(end);
        self.canvas.line_to(x, y);
        pen.is_open = end >= run.length;
        pen
    }

    /// Strokes the path. A dash pattern with dots strokes it again with a pattern of only the
    /// dots and round caps, since one stroke can't have round dots and square-cut dashes. The
    /// next line sets its own cap and pattern again.
    fn stroke_path(&mut self, line: &Line) {
        self.canvas.stroke();
        let Some(dashes) = &line.dashes else {
            return;
        };
        let Some(dots) = &dashes.dots else {
            return;
        };
        // The dots' pattern starts at the first dot, so its offset is the path's moved back by
        // where that dot lies in the whole pattern.
        let offset = self.styles.line_dash_offset.unwrap_or(0.0);
        self.line_cap(LineCap::Round);
        self.line_dash(&dots.lengths);
        self.line_dash_offset(wrap(offset - dots.start, dashes.period));
        self.canvas.stroke();
    }

    /// Draws `content` at `origin` in `font`. A size that isn't a finite number above 0, or an
    /// origin that isn't finite, draws nothing.
    fn text(&mut self, origin: Point, content: &str, font: TextFont<'_>, color: Paint) {
        let size = font.size;
        if !(size > 0.0 && size.is_finite() && is_finite(origin)) {
            return;
        }
        self.fill_style(color);
        let weight = self.theme.weight(font.weight);
        self.font(css_font(weight, size, self.theme.families(font.font)));
        self.canvas
            .fill_text(content, f64::from(origin.x), f64::from(origin.y));
    }

    /// The device pixels a line `width` wide covers across, or `None` for a width that isn't a
    /// finite number above 0.
    fn line_pixels(&self, width: Length) -> Option<f64> {
        let width = f64::from(self.theme.pixels(width));
        (width > 0.0 && width.is_finite()).then(|| self.grid.line_pixels(width))
    }

    /// Sets the stroke colour, line width and dashes of `stroke`, and returns them. A width that
    /// isn't a finite number above 0 draws nothing, and returns `None`.
    ///
    /// The dash pattern is in multiples of the width drawn, which is the theme's width rounded
    /// to device pixels, so the dashes keep their shape against the line on the screen.
    fn line_style(&mut self, stroke: Stroke) -> Option<Line> {
        let pixels = self.line_pixels(stroke.width)?;
        let width = pixels / self.grid.ratio;
        let color = self.theme.paint(stroke.color, Theme::BACKGROUND_STEP);
        if self.styles.stroke != Some(color) {
            self.canvas.set_stroke_style(&css_color(color));
            self.styles.stroke = Some(color);
        }
        if self.styles.line_width != Some(width) {
            self.canvas.set_line_width(width);
            self.styles.line_width = Some(width);
        }
        let dashes = Dashes::new(self.theme.dash(stroke.dash), width);
        if let Some(dashes) = &dashes {
            self.dash_style(dashes, 0.0);
        } else {
            self.line_cap(LineCap::Butt);
            self.line_dash(&[]);
        }
        Some(Line {
            pixels,
            width,
            dashes,
        })
    }

    /// Sets the square-cut dashes of `dashes`, starting `offset` pixels into the pattern.
    fn dash_style(&mut self, dashes: &Dashes, offset: f64) {
        self.line_cap(LineCap::Butt);
        self.line_dash(&dashes.lengths);
        self.line_dash_offset(offset);
    }

    fn line_cap(&mut self, cap: LineCap) {
        if self.styles.line_cap != Some(cap) {
            self.canvas.set_line_cap(cap);
            self.styles.line_cap = Some(cap);
        }
    }

    fn line_dash(&mut self, pattern: &[f64]) {
        if self.styles.line_dash.as_deref() != Some(pattern) {
            self.canvas.set_line_dash(pattern);
            self.styles.line_dash = Some(pattern.to_vec());
        }
    }

    fn line_dash_offset(&mut self, offset: f64) {
        if self.styles.line_dash_offset != Some(offset) {
            self.canvas.set_line_dash_offset(offset);
            self.styles.line_dash_offset = Some(offset);
        }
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
        let color = self.theme.paint(paint, Theme::BACKGROUND_STEP);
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

/// The font, weight and size, in pixels, of a text.
#[derive(Clone, Copy)]
struct TextFont<'a> {
    font: &'a Font,
    weight: Weight,
    size: f32,
}

/// `color` as CSS, `#rrggbbaa`.
fn css_color(color: Color) -> String {
    let Color { r, g, b, a } = color;
    let mut css = String::with_capacity(9);
    css.push('#');
    for component in [r, g, b, a] {
        push_hex(&mut css, component, true);
    }
    css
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
