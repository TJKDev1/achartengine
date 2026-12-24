//! Turning draw commands into triangles the GPU can fill.
//!
//! Every shape becomes triangles, so the whole draw list draws from one vertex buffer. A line is a
//! quad around each segment, as wide as the stroke, or around each dash of a dashed line, and a
//! dash of length 0 is a dot. A polyline's quads are joined at its corners ([`stroke`]), and
//! filled triangles that share an edge draw as one shape ([`fill`]).
//!
//! A sloped edge fades over the pixel it runs through, so it looks smooth (ADR 0101). The edges
//! of rectangles and of single horizontal and vertical lines lie on whole device pixels
//! (ADR 0068), where there is nothing to fade, and draw as plain quads.
//!
//! A clip moves the shapes inside it and cuts the vertex list into batches, each drawn with a
//! scissor rectangle, the intersection of the clips around it rounded to whole pixels. Lists
//! without clips stay one batch, so one draw call. A translucent line of several pieces takes
//! three batches of its own ([`BlendStep`]), so it is no darker where they overlap.
//!
//! The shader multiplies the alpha of a vertex's colour by a coverage, which [`Vertex::uv`]
//! gives in one of two ways. A glyph's quad points at the glyph's mask in the atlas, and a shape
//! with sharp edges at the atlas's one fully covered texel. A smooth shape says how far across
//! it the vertex lies, and the shader works out how much of each pixel it covers.

use core::mem;
use core::ops::Range;

use achart_draw::text::Run as TextRun;
use achart_draw::theme::Theme;
use achart_draw::{Color, Command, DashPattern, Length, Paint, Point, Rect, Stroke, shadow};

use self::stroke::Ends;
use crate::grid::Grid;
use crate::text::{AtlasRect, SOLID_TEXEL, Text};

mod fill;
mod stroke;

/// One corner of a triangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Vertex {
    /// The position in clip space: -1 to 1 from left to right and from bottom to top.
    pub(crate) position: [f32; 2],
    /// Where the vertex samples the atlas: 0 to 1 from left to right and from top to bottom.
    ///
    /// On a smooth shape, the first number is minus half the width of the line, always below 0,
    /// and the second is how far the vertex lies from the line's middle, in device pixels. A fill
    /// is drawn as a line [`FILL_LINE_WIDTH`] wide.
    pub(crate) uv: [f32; 2],
    /// The colour as sRGB bytes with straight alpha, as in [`Color`].
    pub(crate) color: [u8; 4],
}

/// The size of a [`Vertex`] in the vertex buffer: four `f32`s and four bytes.
pub(crate) const VERTEX_SIZE: usize = 20;

/// The triangles of a draw list, and the batches that draw them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Triangles {
    /// Three vertices a triangle, in drawing order.
    pub(crate) vertices: Vec<Vertex>,
    /// Runs of `vertices` that share a scissor rectangle, in order. Together they cover every
    /// vertex, and none is empty.
    pub(crate) batches: Vec<Batch>,
}

/// How a batch's triangles go onto the surface.
///
/// A translucent shape whose triangles overlap would be darker there if each one blended onto the
/// surface. Instead the surface's alpha, which is 1 everywhere otherwise, holds the shape's
/// coverage while it is drawn: `Erase` sets it to 0 around the shape, `Cover` keeps the most any
/// triangle covers of each pixel, and `Reveal` blends the colour in by it and sets it back to 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlendStep {
    /// Blends each triangle's colour over what is there.
    Direct,
    /// Writes the vertices' alpha, which is 0, to the surface's alpha.
    Erase,
    /// Raises the surface's alpha to the triangle's where that is higher.
    Cover,
    /// Blends the vertices' colour in by the surface's alpha, and sets that to 1.
    Reveal,
}

/// Vertices drawn with one scissor rectangle and in one way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Batch {
    /// The vertices, as indices into [`Triangles::vertices`].
    pub(crate) vertices: Range<usize>,
    /// Where on the surface they may draw.
    pub(crate) scissor: Scissor,
    pub(crate) step: BlendStep,
}

/// A rectangle of whole pixels on the surface, as wgpu's `set_scissor_rect` takes it. It lies
/// inside the surface and has an area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Scissor {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// The surface [`triangles`] draws into, in physical device pixels, with its scale factor.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Surface {
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) scale_factor: f64,
}

/// The triangles that draw `commands` on `surface`, with the colours and lengths `theme` gives
/// their tokens. A surface with no area gets no triangles. Text is laid out with `text`, which
/// adds the glyphs it hasn't drawn before to its atlas.
pub(crate) fn triangles(
    commands: &[Command],
    theme: &Theme,
    surface: Surface,
    text: &mut Text,
) -> Triangles {
    let has_area = surface.width > 0.0
        && surface.width.is_finite()
        && surface.height > 0.0
        && surface.height.is_finite();
    if !has_area {
        return Triangles::default();
    }
    let mut mesh = Mesh {
        width: surface.width,
        height: surface.height,
        grid: Grid::new(surface.scale_factor),
        theme,
        text,
        origin: (0.0, 0.0),
        clip: Bounds {
            left: 0.0,
            top: 0.0,
            right: f64::from(surface.width).floor(),
            bottom: f64::from(surface.height).floor(),
        },
        step: BlendStep::Direct,
        vertices: Vec::new(),
        batch_starts: Vec::new(),
    };
    mesh.start_batch();
    for command in commands {
        mesh.push_command(command);
    }
    mesh.finish()
}

/// A surface size in pixels as the `f32` the mesh works in.
#[expect(
    clippy::cast_precision_loss,
    reason = "surfaces are far smaller than 2^24 pixels, where f32 starts to round"
)]
pub(crate) const fn pixels(size: u32) -> f32 {
    size as f32
}

/// The bytes of `vertices` laid out as the pipeline reads them.
pub(crate) fn to_bytes(vertices: &[Vertex]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(vertices.len().saturating_mul(VERTEX_SIZE));
    for vertex in vertices {
        let [x, y] = vertex.position.map(f32::to_le_bytes);
        let [u, v] = vertex.uv.map(f32::to_le_bytes);
        bytes.extend_from_slice([x, y, u, v, vertex.color].as_flattened());
    }
    bytes
}

/// A stroke with its tokens resolved and its width snapped to whole device pixels.
#[derive(Clone, Copy)]
struct Line {
    color: Color,
    /// In whole device pixels, at least 1.
    width: f64,
    /// The dash pattern, solid if the dashes are too fine to draw.
    dash: DashPattern,
}

/// The edges of a rectangle on the surface, in device pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Bounds {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Bounds {
    /// The part of the surface both `self` and `other` cover, or `None` if they don't overlap.
    fn intersect(self, other: Self) -> Option<Self> {
        let both = Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        };
        let has_area = both.right > both.left && both.bottom > both.top;
        has_area.then_some(both)
    }
}

impl Line {
    /// Whether the line from `from` to `to` is horizontal or vertical and its dashes are apart, so
    /// that each is a rectangle of its own: none is a dot, and none meets the next.
    #[expect(
        clippy::float_cmp,
        reason = "snapping puts both ends of a level line on the same coordinate"
    )]
    fn has_level_dashes(&self, from: (f64, f64), to: (f64, f64)) -> bool {
        let is_level = from.0 == to.0 || from.1 == to.1;
        is_level && self.dash.lengths().iter().all(|&length| length > 0.0)
    }

    /// The device pixels one repeat of the dash pattern covers, 0 for a solid line.
    fn period(&self) -> f64 {
        self.dash
            .lengths()
            .iter()
            .map(|&length| f64::from(length))
            .sum::<f64>()
            * self.width
    }
}

/// A straight line along which dashes are laid, in `f64` device pixels: an `f32` is 8 pixels
/// apart at 100,000,000 pixels, too coarse to place the dashes near the surface of a line that
/// starts that far off it.
struct Run {
    /// Where the run starts, in device pixels.
    from: (f64, f64),
    /// Where it ends, in device pixels.
    to: (f64, f64),
    /// The unit vector from `from` toward the line's end.
    direction: (f64, f64),
    /// In device pixels.
    length: f64,
}

impl Run {
    /// The run from `from` to `to`, or `None` if its length isn't finite, since such a line can't be
    /// dashed. A length of 0 gets through, but its direction is NaN, and [`Mesh::visible`] finds none
    /// of it on the surface.
    fn new(from: (f64, f64), to: (f64, f64)) -> Option<Self> {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let length = (dx * dx + dy * dy).sqrt();
        length.is_finite().then_some(Self {
            from,
            to,
            direction: (dx / length, dy / length),
            length,
        })
    }

    /// The point `distance` device pixels along the run. At its length that is exactly `to`, so
    /// that a dash which ends there meets the one the next run starts with.
    fn at(&self, distance: f64) -> (f64, f64) {
        if distance >= self.length {
            return self.to;
        }
        (
            self.from.0 + self.direction.0 * distance,
            self.from.1 + self.direction.1 * distance,
        )
    }
}

/// A corner of a smooth shape's triangle.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Corner {
    /// In device pixels.
    at: Point,
    /// How far the corner lies from the middle of the line, in device pixels, below 0 on one
    /// side.
    across: f32,
    /// What the colour's alpha is multiplied by, from 0 to 1.
    opacity: f32,
}

impl Corner {
    /// The corner at `at` with its fields rounded from `f64`, which shapes are worked out in.
    const fn new(at: (f64, f64), across: f64, opacity: f64) -> Self {
        Self {
            at: point_f32(at.0, at.1),
            across: to_f32(across),
            opacity: to_f32(opacity),
        }
    }

    /// A corner where a fill covers the whole pixel, as in the middle of a line.
    const fn inside(at: Point) -> Self {
        Self {
            at,
            across: 0.0,
            opacity: 1.0,
        }
    }

    /// A corner where a fill's fading band ends, as at the edge of a line.
    const fn outside(at: Point) -> Self {
        Self {
            across: to_f32(FILL_LINE_WIDTH / 2.0 + FADE),
            ..Self::inside(at)
        }
    }
}

/// How far a smooth edge fades to either side of where it lies, in device pixels. An edge
/// through the middle of a pixel covers half of it, and one half a pixel away all or none.
const FADE: f64 = 0.5;

/// The line width a fill is drawn with, in device pixels. The shader only knows lines, so a
/// fill's inside counts as the middle of a line this wide, and its band as that line's fading
/// edge.
const FILL_LINE_WIDTH: f64 = 2.0 * FADE;

/// What draws a dashed line, and how far it has got.
struct Pen {
    line: Line,
    /// How far into the dash pattern the next segment starts, in device pixels: the length of
    /// the segments so far. It isn't wrapped to one repeat, as an `f64` holds it exactly enough.
    phase: f64,
    /// The points of the last dash, which isn't drawn yet: two, or more if it runs around a
    /// corner.
    open_dash: Vec<(f64, f64)>,
    /// The triangles of the dashes and dots so far.
    corners: Vec<Corner>,
}

impl Pen {
    /// A pen at the start of the dash pattern of `line`.
    const fn new(line: Line) -> Self {
        Self {
            line,
            phase: 0.0,
            open_dash: Vec::new(),
            corners: Vec::new(),
        }
    }

    /// Carries the open dash on along the part of `run` from `start` to `end` device pixels, cut
    /// to the run. If the open dash doesn't end at `start`, it is finished and a new one begins.
    fn extend_dash(&mut self, run: &Run, (start, end): (f64, f64)) {
        let (start, end) = (start.max(0.0), end.min(run.length));
        // Nothing is left of a dash outside the run.
        if start >= end {
            return;
        }
        let from = run.at(start);
        if self.open_dash.last() != Some(&from) {
            self.finish_dash();
            self.open_dash.push(from);
        }
        self.open_dash.push(run.at(end));
    }

    /// Adds the triangles of the open dash, if there is one, and closes it.
    fn finish_dash(&mut self) {
        stroke::stroke(
            &self.open_dash,
            self.line.width,
            Ends::Dash,
            &mut self.corners,
        );
        self.open_dash.clear();
    }

    /// Adds a dot as wide as the line, centred on `center` (in device pixels). It fades from its
    /// middle outwards in every direction, as a line does to either side.
    fn push_dot(&mut self, center: (f64, f64)) {
        let reach = self.line.width / 2.0 + FADE;
        let middle = Corner::new(center, 0.0, 1.0);
        let rim = |(x, y): (f32, f32)| {
            let at = (
                center.0 + f64::from(x) * reach,
                center.1 + f64::from(y) * reach,
            );
            Corner::new(at, reach, 1.0)
        };
        for (index, &point) in DOT.iter().enumerate() {
            let next = DOT.get(index + 1).copied().unwrap_or(DOT[0]);
            self.corners.extend([middle, rim(point), rim(next)]);
        }
    }
}

/// The shortest dash pattern drawn, in logical pixels. Finer dashes blur into a solid line anyway,
/// and the limit keeps a long line from turning into millions of quads.
const MIN_PERIOD: f64 = 2.0;

/// The most repeats of a dash pattern one line draws, enough for 131,072 pixels of line at the
/// shortest period. A longer visible part, only possible on a line hundreds of thousands of
/// pixels wide, ends its dashes there.
const MAX_REPEATS: u32 = 65_536;

/// The corners of a dot, on a circle of radius 1: twelve, every 30°, written out so they come
/// out the same on every platform.
const DOT: [(f32, f32); 12] = {
    const HALF: f32 = 0.5;
    // √3 / 2.
    const ROOT: f32 = 0.866_025_4;
    [
        (1.0, 0.0),
        (ROOT, HALF),
        (HALF, ROOT),
        (0.0, 1.0),
        (-HALF, ROOT),
        (-ROOT, HALF),
        (-1.0, 0.0),
        (-ROOT, -HALF),
        (-HALF, -ROOT),
        (0.0, -1.0),
        (HALF, -ROOT),
        (ROOT, -HALF),
    ]
};

/// Triangles being built for a surface of a given size and scale factor.
struct Mesh<'t> {
    width: f32,
    height: f32,
    grid: Grid,
    theme: &'t Theme,
    text: &'t mut Text,
    /// How far the clips around the current command move it, in logical pixels.
    origin: (f64, f64),
    /// Where the current command may draw: the surface, cut down by the clips around it. Its
    /// edges are whole device pixels.
    clip: Bounds,
    /// How the vertices added now go onto the surface.
    step: BlendStep,
    vertices: Vec<Vertex>,
    /// Where each batch starts in `vertices`, with its clip and step. A batch ends where the
    /// next starts.
    batch_starts: Vec<(usize, Bounds, BlendStep)>,
}

impl Mesh<'_> {
    /// Adds the triangles for `command`. Its tokens are resolved once, however many shapes it
    /// has.
    fn push_command(&mut self, command: &Command) {
        match command {
            Command::FillRects { color, rects } => self.push_fill_rects(*color, rects),
            Command::FillTriangles { color, triangles } => {
                self.push_fill_triangles(*color, triangles);
            }
            Command::Segments { stroke, segments } => self.push_segments(*stroke, segments),
            Command::Polyline { stroke, points } => self.push_polyline(*stroke, points),
            Command::StrokeRects { stroke, rects } => self.push_stroke_rects(*stroke, rects),
            Command::Text {
                origin,
                content,
                size,
                color,
                font,
                weight,
            } => {
                let run = TextRun {
                    content,
                    size: to_f32(f64::from(self.theme.pixels(*size)) * self.grid.scale),
                    font: font.clone(),
                    weight: *weight,
                };
                self.push_text(*origin, &run, *color);
            }
            Command::Shadow {
                rect,
                radius,
                color,
                offset,
                blur,
            } => self.push_shadow(*rect, *radius, *color, [*offset, *blur]),
            Command::Clip {
                offset,
                rect,
                commands,
            } => self.push_clip(*offset, *rect, commands),
        }
    }

    /// Fills the bands of a shadow of `rect` moved down by `offset` and blurred by `blur`, which
    /// every frontend draws alike ([`shadow::bands`]).
    fn push_shadow(
        &mut self,
        rect: Rect,
        radius: Length,
        color: Paint,
        [offset, blur]: [Length; 2],
    ) {
        let color = self.theme.paint(color, Theme::BACKGROUND_STEP);
        let bands = shadow::bands(
            rect,
            self.theme.pixels(radius),
            self.theme.pixels(offset),
            self.theme.pixels(blur),
            color,
        );
        for band in bands {
            self.push_fill_triangles(Paint::Color(band.color), &band.triangles);
        }
    }

    fn push_fill_rects(&mut self, color: Paint, rects: &[Rect]) {
        let fill = self.theme.paint(color, Theme::BACKGROUND_STEP);
        for &rect in rects {
            let fields = [rect.x, rect.y, rect.width, rect.height];
            let has_area = rect.width != 0.0 && rect.height != 0.0;
            if !has_area || !fields.iter().all(|field| field.is_finite()) {
                continue;
            }
            let (left, right) =
                self.grid
                    .span(self.origin.0, f64::from(rect.x), f64::from(rect.width));
            let (top, bottom) =
                self.grid
                    .span(self.origin.1, f64::from(rect.y), f64::from(rect.height));
            self.push_bounds(
                Bounds {
                    left,
                    top,
                    right,
                    bottom,
                },
                fill,
            );
        }
    }

    fn push_fill_triangles(&mut self, color: Paint, triangles: &[[Point; 3]]) {
        let color = self.theme.paint(color, Theme::BACKGROUND_STEP);
        let placed = triangles
            .iter()
            .filter(|corners| corners.iter().copied().all(is_finite))
            .map(|corners| corners.map(|point| self.device_point(point)));
        let filled = fill::fill(placed.filter(|corners| corners.iter().copied().all(is_finite)));
        if filled.overlaps {
            self.push_covered_once(&filled.corners, FILL_LINE_WIDTH, color);
        } else {
            self.push_smooth(&filled.corners, FILL_LINE_WIDTH, color);
        }
    }

    fn push_segments(&mut self, stroke: Stroke, segments: &[[Point; 2]]) {
        let Some(line) = self.line(stroke) else {
            return;
        };
        for &[from, to] in segments {
            // Non-finite ends produce non-finite directions or lengths, which `push_line` drops.
            let start = self.snap_point(from, [Some(to), None], line.width);
            let end = self.snap_point(to, [Some(from), None], line.width);
            if line.dash.is_solid() {
                self.push_segment(start, end, line);
            } else if line.has_level_dashes(start, end) {
                self.push_level_dashes(start, end, line);
            } else {
                let mut pen = Pen::new(line);
                self.push_dashes_along(&[start, end], &mut pen);
                self.push_smooth(&pen.corners, line.width, line.color);
            }
        }
    }

    /// Strokes the line through `points`, which a point that isn't finite breaks in two. A dash
    /// pattern runs on across the break.
    fn push_polyline(&mut self, stroke: Stroke, points: &[Point]) {
        let Some(line) = self.line(stroke) else {
            return;
        };
        let mut pen = Pen::new(line);
        for points in points.split(|&point| !is_finite(point)) {
            // Fewer than four points close no shape: the line only runs back.
            let ends = match points {
                [first, _, _, .., last] if first == last => Ends::Joined,
                _ => Ends::Faded,
            };
            let snapped = self.snap_points(points, ends, line.width);
            if line.dash.is_solid() {
                stroke::stroke(&snapped, line.width, ends, &mut pen.corners);
            } else {
                self.push_dashes_along(&snapped, &mut pen);
            }
        }
        // A line of one piece covers nothing twice.
        if points.len() > 2 {
            self.push_covered_once(&pen.corners, line.width, line.color);
        } else {
            self.push_smooth(&pen.corners, line.width, line.color);
        }
    }

    /// Where the logical `points` of a line `line_width` device pixels wide land in device pixels
    /// ([`Self::snap_point`]).
    fn snap_points(&self, points: &[Point], ends: Ends, line_width: f64) -> Vec<(f64, f64)> {
        // The first and last points of a joined line are the same, so the one before the first is
        // the last but one, and the one after the last is the second.
        let (before, after) = match (ends, points) {
            (Ends::Joined, [_, second, .., last_but_one, _]) => {
                (Some(*last_but_one), Some(*second))
            }
            (Ends::Joined | Ends::Faded | Ends::Dash, _) => (None, None),
        };
        let mut previous = before;
        let mut snapped = Vec::with_capacity(points.len());
        for (index, &point) in points.iter().enumerate() {
            let next = points.get(index + 1).copied().or(after);
            snapped.push(self.snap_point(point, [previous, next], line_width));
            previous = Some(point);
        }
        snapped
    }

    fn push_stroke_rects(&mut self, stroke: Stroke, rects: &[Rect]) {
        let Some(line) = self.line(stroke) else {
            return;
        };
        for &rect in rects {
            self.push_inner_outline(rect, line);
        }
    }

    fn push_text(&mut self, origin: Point, run: &TextRun<'_>, color: Paint) {
        let fill = self.theme.paint(color, Theme::BACKGROUND_STEP);
        // Laid out in device pixels where it lands, so glyphs shape at device resolution and
        // snap to whole device pixels.
        let origin = self.device_point(origin);
        for glyph in self.text.layout_run(origin, run, self.theme) {
            self.push_glyph(glyph.rect, glyph.mask, fill);
        }
    }

    /// Adds the triangles for `commands`, moved by `offset` and drawn only inside `rect`, which
    /// is in their logical pixels, and inside the clips around them.
    fn push_clip(&mut self, offset: Point, rect: Rect, commands: &[Command]) {
        let fields = [rect.x, rect.y, rect.width, rect.height, offset.x, offset.y];
        if !fields.iter().all(|field| field.is_finite()) {
            return;
        }
        let origin = (
            self.origin.0 + f64::from(offset.x),
            self.origin.1 + f64::from(offset.y),
        );
        let (left, right) = self
            .grid
            .clip_span(origin.0, f64::from(rect.x), f64::from(rect.width));
        let (top, bottom) =
            self.grid
                .clip_span(origin.1, f64::from(rect.y), f64::from(rect.height));
        let Some(clip) = (Bounds {
            left,
            top,
            right,
            bottom,
        })
        .intersect(self.clip) else {
            return;
        };
        let outer = (self.origin, self.clip);
        (self.origin, self.clip) = (origin, clip);
        self.start_batch();
        for command in commands {
            self.push_command(command);
        }
        (self.origin, self.clip) = outer;
        self.start_batch();
    }

    /// Starts a batch with the current clip and step. Drops the last batch if it is empty, and
    /// carries on the one before if its clip and step match.
    fn start_batch(&mut self) {
        let start = self.vertices.len();
        if self
            .batch_starts
            .last()
            .is_some_and(|&(last, ..)| last == start)
        {
            self.batch_starts.pop();
        }
        if self
            .batch_starts
            .last()
            .is_some_and(|&(_, clip, step)| clip == self.clip && step == self.step)
        {
            return;
        }
        self.batch_starts.push((start, self.clip, self.step));
    }

    /// The triangles and their batches, leaving out a batch with no vertices.
    fn finish(self) -> Triangles {
        let end = self.vertices.len();
        let ends = self
            .batch_starts
            .iter()
            .skip(1)
            .map(|&(start, ..)| start)
            .chain([end]);
        let batches = self
            .batch_starts
            .iter()
            .zip(ends)
            .filter(|((start, ..), end)| start < end)
            .map(|(&(start, clip, step), end)| Batch {
                vertices: start..end,
                scissor: scissor(clip),
                step,
            })
            .collect();
        Triangles {
            vertices: self.vertices,
            batches,
        }
    }

    /// Where logical `point` lands on the surface in device pixels, moved by the clips around the
    /// current command.
    fn device_point(&self, point: Point) -> Point {
        point_f32(
            self.grid.point(self.origin.0, f64::from(point.x)),
            self.grid.point(self.origin.1, f64::from(point.y)),
        )
    }

    /// Where logical `point` lands in device pixels on a line `pixels` device pixels wide that
    /// runs from it to each of `neighbours`. Horizontal pieces snap `y` and vertical pieces snap
    /// `x` onto the device pixel grid; diagonal lines keep their scaled positions.
    fn snap_point(&self, point: Point, neighbours: [Option<Point>; 2], pixels: f64) -> (f64, f64) {
        let mut x = self.grid.point(self.origin.0, f64::from(point.x));
        let mut y = self.grid.point(self.origin.1, f64::from(point.y));
        for neighbour in neighbours.into_iter().flatten() {
            if same(neighbour.y, point.y) {
                y = self
                    .grid
                    .line_centre(self.origin.1, f64::from(point.y), pixels);
            }
            if same(neighbour.x, point.x) {
                x = self
                    .grid
                    .line_centre(self.origin.0, f64::from(point.x), pixels);
            }
        }
        (x, y)
    }

    /// The colour, device-pixel width and dash of `stroke` in the theme, or `None` if its width
    /// isn't a finite number above 0.
    fn line(&self, stroke: Stroke) -> Option<Line> {
        let logical_width = f64::from(self.theme.pixels(stroke.width));
        if !(logical_width > 0.0 && logical_width.is_finite()) {
            return None;
        }
        let width = self.grid.line_pixels(logical_width);
        if !width.is_finite() {
            return None;
        }
        let mut line = Line {
            color: self.theme.paint(stroke.color, Theme::BACKGROUND_STEP),
            width,
            dash: self.theme.dash(stroke.dash),
        };
        // Written as `!(a >= b)` so a width or a period that isn't a number counts as too fine.
        // Checked in logical pixels to match Canvas2D across scale factors (ADR 0068).
        let period_logical = line.period() / self.grid.scale;
        if !(period_logical >= MIN_PERIOD && period_logical.is_finite()) {
            line.dash = DashPattern::SOLID;
        }
        Some(line)
    }

    /// Lays the dashes of the line through `points` (in device pixels) with `pen`, as far as they
    /// may show. A dash runs on around the line's corners.
    fn push_dashes_along(&self, points: &[(f64, f64)], pen: &mut Pen) {
        for pair in points.windows(2) {
            if let &[from, to] = pair {
                self.push_dashed(from, to, pen);
            }
        }
        pen.finish_dash();
    }

    /// Lays the dashes from `from` to `to` (in device pixels) with `pen`, except for the last,
    /// which a next segment may carry on.
    fn push_dashed(&self, from: (f64, f64), to: (f64, f64), pen: &mut Pen) {
        let Some(run) = Run::new(from, to) else {
            return;
        };
        if let Some(visible) = self.visible(&run, pen.line.width) {
            push_dashes(&run, visible, pen);
        }
        pen.phase += run.length;
    }

    /// Adds a quad for each dash of a horizontal or vertical `line` from `from` to `to` (in device
    /// pixels).
    ///
    /// These are the triangles [`push_dashes_along`](Self::push_dashes_along) gives, at a fraction of
    /// its work: such a dash is a rectangle with sharp ends and no joins. The crosshair and the
    /// last-price line have hundreds of them, on every frame.
    fn push_level_dashes(&mut self, from: (f64, f64), to: (f64, f64), line: Line) {
        let Some(run) = Run::new(from, to) else {
            return;
        };
        let Some(visible) = self.visible(&run, line.width) else {
            return;
        };
        let reach = line.width / 2.0 + FADE;
        let side = (-run.direction.1 * reach, run.direction.0 * reach);
        let is_across = run.direction.1 == 0.0;
        let mut vertices = mem::take(&mut self.vertices);
        // Each corner lies on one of the two edges of the line, whose place across it is the same for
        // every dash.
        let half = to_f32(-line.width / 2.0);
        let color = [line.color.r, line.color.g, line.color.b, line.color.a];
        let edge = |side: (f64, f64), across: f64| {
            let at = point_f32(from.0 + side.0, from.1 + side.1);
            let [x, y] = self.clip_space(at);
            Vertex {
                position: [x, y],
                uv: [half, to_f32(across)],
                color,
            }
        };
        let (left, right) = (edge(side, reach), edge((-side.0, -side.1), -reach));
        let along = |distance: f64| {
            let (x, y) = run.at(distance);
            let [x, y] = self.clip_space(point_f32(x, y));
            if is_across { x } else { y }
        };
        let corner = |mut edge: Vertex, along: f32| {
            let [x, y] = &mut edge.position;
            *if is_across { x } else { y } = along;
            edge
        };
        for_each_dash(visible, (line, 0.0), |start, pixels| {
            let (start, end) = (start.max(0.0), (start + pixels).min(run.length));
            if end - start < stroke::SHORTEST_PIECE {
                return;
            }
            let (start, end) = (along(start), along(end));
            let [a, b, c, d] = [
                corner(left, start),
                corner(left, end),
                corner(right, end),
                corner(right, start),
            ];
            vertices.extend_from_slice(&[a, b, c, a, c, d]);
        });
        self.vertices = vertices;
    }

    /// The part of `run` that lies inside the current clip, or within `margin` device pixels of
    /// it, in device pixels from its start, or `None` if none of it does. The clip is the surface
    /// when no clip is around the run.
    fn visible(&self, run: &Run, margin: f64) -> Option<(f64, f64)> {
        let (mut start, mut end) = (0.0_f64, run.length);
        let clip = self.clip;
        let axes = [
            (run.from.0, run.direction.0, (clip.left, clip.right)),
            (run.from.1, run.direction.1, (clip.top, clip.bottom)),
        ];
        for (position, direction, (near, far)) in axes {
            // Where the run crosses each edge, in device pixels from its start. A run along an
            // axis crosses neither, and the division gives infinities whose signs keep it whole
            // or drop it.
            let crossing = |edge: f64| (edge - position) / direction;
            let (low, high) = (crossing(near - margin), crossing(far + margin));
            start = start.max(low.min(high));
            end = end.min(low.max(high));
        }
        (start < end).then_some((start, end))
    }

    /// Adds the outline of `rect` inside its snapped device-pixel edges, as wide as `line`.
    ///
    /// A solid outline is four bands along the edges, which meet at the corners. A dashed one runs
    /// clockwise from the top-left corner along the middle of those bands, as a polyline. A
    /// rectangle at most twice the line's width across either way has no inside left,
    /// and is filled in the line's colour. A rectangle with no area or with a field that isn't
    /// finite draws nothing, as in Canvas2D.
    fn push_inner_outline(&mut self, rect: Rect, line: Line) {
        let fields = [rect.x, rect.y, rect.width, rect.height];
        let has_area = rect.width != 0.0 && rect.height != 0.0;
        if !has_area || !fields.iter().all(|field| field.is_finite()) {
            return;
        }
        let (left, right) = self
            .grid
            .span(self.origin.0, f64::from(rect.x), f64::from(rect.width));
        let (top, bottom) =
            self.grid
                .span(self.origin.1, f64::from(rect.y), f64::from(rect.height));
        let bounds = Bounds {
            left,
            top,
            right,
            bottom,
        };
        if right - left <= 2.0 * line.width || bottom - top <= 2.0 * line.width {
            self.push_bounds(bounds, line.color);
            return;
        }
        if line.dash.is_solid() {
            self.push_outline_bands(bounds, line);
            return;
        }
        self.push_dashed_outline(bounds, line);
    }

    fn push_outline_bands(&mut self, bounds: Bounds, line: Line) {
        let Bounds {
            left,
            top,
            right,
            bottom,
        } = bounds;
        let width = line.width;
        let (inner_top, inner_bottom) = (top + width, bottom - width);
        for band in [
            Bounds {
                left,
                top,
                right,
                bottom: inner_top,
            },
            Bounds {
                left,
                top: inner_bottom,
                right,
                bottom,
            },
            Bounds {
                left,
                top: inner_top,
                right: left + width,
                bottom: inner_bottom,
            },
            Bounds {
                left: right - width,
                top: inner_top,
                right,
                bottom: inner_bottom,
            },
        ] {
            self.push_bounds(band, line.color);
        }
    }

    fn push_dashed_outline(&mut self, bounds: Bounds, line: Line) {
        let half = line.width / 2.0;
        let (left, top, right, bottom) = (
            bounds.left + half,
            bounds.top + half,
            bounds.right - half,
            bounds.bottom - half,
        );
        let around = [
            (left, top),
            (right, top),
            (right, bottom),
            (left, bottom),
            (left, top),
        ];
        let mut pen = Pen::new(line);
        self.push_dashes_along(&around, &mut pen);
        self.push_covered_once(&pen.corners, line.width, line.color);
    }

    /// Adds the straight line from `from` to `to` (in device pixels). One with no length, or
    /// with an end that isn't finite, has no direction, so it draws nothing.
    ///
    /// A horizontal or vertical one is a quad with sharp edges on every side. Its long edges lie
    /// on whole pixels, and its ends round to them, as the edges of a candle's body do where its
    /// wick meets it.
    fn push_segment(&mut self, from: (f64, f64), to: (f64, f64), line: Line) {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        if dx != 0.0 && dy != 0.0 {
            let mut corners = Vec::new();
            stroke::stroke(&[from, to], line.width, Ends::Faded, &mut corners);
            self.push_smooth(&corners, line.width, line.color);
            return;
        }
        // Without a length these are NaN, and `push_vertices` drops the quad.
        let length = (dx * dx + dy * dy).sqrt();
        let half = line.width / 2.0;
        let (nx, ny) = (-dy / length * half, dx / length * half);
        self.push_quad(
            [
                point_f32(from.0 + nx, from.1 + ny),
                point_f32(to.0 + nx, to.1 + ny),
                point_f32(to.0 - nx, to.1 - ny),
                point_f32(from.0 - nx, from.1 - ny),
            ],
            line.color,
        );
    }

    /// Adds a smooth shape whose triangles may overlap, so that each pixel takes the colour once
    /// ([`BlendStep`]). Overlaps don't show in an opaque colour, which draws directly.
    fn push_covered_once(&mut self, corners: &[Corner], width: f64, color: Color) {
        if color.a == u8::MAX {
            self.push_smooth(corners, width, color);
            return;
        }
        let Some(area) = bounds_of(corners).and_then(|bounds| bounds.intersect(self.clip)) else {
            return;
        };
        self.start_step(BlendStep::Erase);
        self.push_bounds(area, Color { a: 0, ..color });
        self.start_step(BlendStep::Cover);
        self.push_smooth(corners, width, color);
        // The surface's alpha holds the colour's own by now, so the colour itself is opaque.
        self.start_step(BlendStep::Reveal);
        self.push_bounds(
            area,
            Color {
                a: u8::MAX,
                ..color
            },
        );
        self.start_step(BlendStep::Direct);
    }

    fn start_step(&mut self, step: BlendStep) {
        self.step = step;
        self.start_batch();
    }

    /// Adds the triangles of a smooth shape, three `corners` each, in the coverage of a line
    /// `width` device pixels wide.
    fn push_smooth(&mut self, corners: &[Corner], width: f64, color: Color) {
        let half = to_f32(-width / 2.0);
        self.vertices.reserve(corners.len());
        for triangle in corners.as_chunks::<3>().0 {
            let vertices = triangle.map(|corner| Vertex {
                position: self.clip_space(corner.at),
                uv: [half, corner.across],
                color: [color.r, color.g, color.b, faded(color.a, corner.opacity)],
            });
            let is_placed = |vertex: &Vertex| vertex.position.iter().all(|at| at.is_finite());
            if vertices.iter().all(is_placed) {
                self.vertices.extend(vertices);
            }
        }
    }

    /// Adds two triangles filling `bounds` (in device pixels) in one solid colour.
    fn push_bounds(&mut self, bounds: Bounds, color: Color) {
        self.push_quad(
            [
                point_f32(bounds.left, bounds.top),
                point_f32(bounds.right, bounds.top),
                point_f32(bounds.right, bounds.bottom),
                point_f32(bounds.left, bounds.bottom),
            ],
            color,
        );
    }

    /// Adds two triangles filling the quad `corners` (in device pixels), listed in order around
    /// it, in one solid colour.
    fn push_quad(&mut self, [a, b, c, d]: [Point; 4], color: Color) {
        self.push_solid(&[a, b, c, a, c, d], color);
    }

    /// Adds the triangles whose corners are `corners` (in device pixels), three at a time, in one
    /// solid colour.
    fn push_solid(&mut self, corners: &[Point], color: Color) {
        let atlas_size = texels(self.text.atlas().size());
        let [x, y] = SOLID_TEXEL.map(|texel| (texels(texel) + 0.5) / atlas_size);
        let solid = Point::new(x, y);
        let placed = corners.iter().map(move |&corner| (corner, solid));
        self.push_vertices(placed, color);
    }

    /// Adds two triangles filling `rect` with the glyph whose `mask` is in the atlas.
    fn push_glyph(&mut self, rect: Rect, mask: AtlasRect, color: Color) {
        let atlas_size = texels(self.text.atlas().size());
        let in_atlas = Rect {
            x: texels(mask.x) / atlas_size,
            y: texels(mask.y) / atlas_size,
            width: texels(mask.width) / atlas_size,
            height: texels(mask.height) / atlas_size,
        };
        let [a, b, c, d] = corners(rect);
        let [atlas_a, atlas_b, atlas_c, atlas_d] = corners(in_atlas);
        let triangles = [
            (a, atlas_a),
            (b, atlas_b),
            (c, atlas_c),
            (a, atlas_a),
            (c, atlas_c),
            (d, atlas_d),
        ];
        self.push_vertices(triangles.into_iter(), color);
    }

    /// Adds triangles from `corners`, three at a time, each with the point of the atlas it
    /// samples. A shape with a corner that isn't finite has no place on the surface, so it draws
    /// nothing.
    fn push_vertices(
        &mut self,
        corners: impl Iterator<Item = (Point, Point)> + Clone,
        color: Color,
    ) {
        if !corners.clone().all(|(corner, _)| is_finite(corner)) {
            return;
        }
        let color = [color.r, color.g, color.b, color.a];
        for (corner, sample) in corners {
            let position = self.clip_space(corner);
            self.vertices.push(Vertex {
                position,
                uv: [sample.x, sample.y],
                color,
            });
        }
    }

    /// Where `point` (in device pixels) lies in clip space.
    fn clip_space(&self, point: Point) -> [f32; 2] {
        [
            point.x / self.width * 2.0 - 1.0,
            1.0 - point.y / self.height * 2.0,
        ]
    }
}

/// Lays the dashes of `run` that are in `visible` with `pen`.
fn push_dashes(run: &Run, visible: (f64, f64), pen: &mut Pen) {
    for_each_dash(visible, (pen.line, pen.phase), |offset, pixels| {
        if pixels == 0.0 && (0.0..run.length).contains(&offset) {
            pen.finish_dash();
            pen.push_dot(run.at(offset));
        } else {
            pen.extend_dash(run, (offset, offset + pixels));
        }
    });
}

/// Calls `draw` with the start and the length, in device pixels, of each dash of `line` in the
/// repeats of its pattern that reach between `start` and `end` device pixels from the start of a run,
/// where the pattern is `phase` pixels in. Only these are drawn, so a line that runs far off the
/// surface costs no more than one that stops near its edge.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "period is in device pixels (at least MIN_PERIOD logical pixels) and repeats is \
              capped at MAX_REPEATS"
)]
fn for_each_dash(
    (start, end): (f64, f64),
    (line, phase): (Line, f64),
    mut draw: impl FnMut(f64, f64),
) {
    let period = line.period();
    // The start of the repeat `start` lies in, in device pixels from the run's start. The
    // repeats from there cover up to `end` and at most one past it.
    let first = start - (start + phase) % period;
    let repeats = (((end - start) / period).ceil() as u32)
        .saturating_add(1)
        .min(MAX_REPEATS);
    for repeat in 0..repeats {
        let mut offset = first + f64::from(repeat) * period;
        for (index, &dash) in line.dash.lengths().iter().enumerate() {
            let pixels = f64::from(dash) * line.width;
            if index % 2 == 0 {
                draw(offset, pixels);
            }
            offset += pixels;
        }
    }
}

/// The whole pixels `corners` reach into, or `None` if there are no corners.
fn bounds_of(corners: &[Corner]) -> Option<Bounds> {
    let mut corners = corners
        .iter()
        .map(|corner| (f64::from(corner.at.x), f64::from(corner.at.y)));
    let (x, y) = corners.next()?;
    let mut bounds = Bounds {
        left: x,
        top: y,
        right: x,
        bottom: y,
    };
    for (x, y) in corners {
        bounds.left = bounds.left.min(x);
        bounds.top = bounds.top.min(y);
        bounds.right = bounds.right.max(x);
        bounds.bottom = bounds.bottom.max(y);
    }
    Some(Bounds {
        left: bounds.left.floor(),
        top: bounds.top.floor(),
        right: bounds.right.ceil(),
        bottom: bounds.bottom.ceil(),
    })
}

/// `alpha` times `opacity`, which is from 0 to 1.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the product is from 0 to 255"
)]
fn faded(alpha: u8, opacity: f32) -> u8 {
    (f32::from(alpha) * opacity + 0.5) as u8
}

/// `clip` as wgpu takes it. Its edges are whole device pixels inside the surface, at or above 0.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the edges are whole numbers from 0 to the surface's size, which is a u32"
)]
const fn scissor(clip: Bounds) -> Scissor {
    Scissor {
        x: clip.left as u32,
        y: clip.top as u32,
        width: (clip.right - clip.left) as u32,
        height: (clip.bottom - clip.top) as u32,
    }
}

fn is_finite(point: Point) -> bool {
    point.x.is_finite() && point.y.is_finite()
}

/// Whether two logical coordinates are exactly equal, which makes a line horizontal or vertical.
/// A line a hair off the axis keeps its scaled position.
#[expect(
    clippy::float_cmp,
    reason = "series emit axis-aligned lines with the same coordinate at both ends"
)]
fn same(a: f32, b: f32) -> bool {
    a == b
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "device positions and font sizes fit an f32 to well under a pixel"
)]
const fn to_f32(value: f64) -> f32 {
    value as f32
}

const fn point_f32(x: f64, y: f64) -> Point {
    Point::new(to_f32(x), to_f32(y))
}

/// The corners of `rect` from its top left, clockwise.
fn corners(rect: Rect) -> [Point; 4] {
    let (left, top) = (rect.x, rect.y);
    let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
    [
        Point::new(left, top),
        Point::new(right, top),
        Point::new(right, bottom),
        Point::new(left, bottom),
    ]
}

/// A position or size in the atlas, in texels, as an `f32`.
#[expect(
    clippy::cast_precision_loss,
    reason = "the atlas is at most MAX_ATLAS_SIZE texels a side, far below 2^24, where f32 starts to round"
)]
const fn texels(count: u32) -> f32 {
    count as f32
}

#[cfg(test)]
mod dash_tests;

#[cfg(test)]
mod smooth_tests;

#[cfg(test)]
mod tests {
    use super::{Scissor, Surface, Triangles, VERTEX_SIZE, Vertex, texels, to_bytes, triangles};
    use crate::text::{MAX_ATLAS_SIZE, SOLID_TEXEL, Text};
    use achart_draw::theme::{
        ColorToken, FontToken, Layer, LengthToken, Mode, Theme, Value, WeightToken,
    };
    use achart_draw::{Color, Command, Dash, DashPattern, Length, Paint, Point, Rect, Stroke};

    const RED: Paint = Paint::Color(Color::rgb(255, 0, 0));
    const SEE_THROUGH: Paint = Paint::Color(Color {
        r: 1,
        g: 2,
        b: 3,
        a: 4,
    });

    fn surface(width: f32, height: f32, scale_factor: f64) -> Surface {
        Surface {
            width,
            height,
            scale_factor,
        }
    }

    /// The triangles for `commands` in the default theme, with text laid out into a fresh
    /// atlas.
    fn draw(commands: &[Command], width: f32, height: f32) -> Vec<Vertex> {
        clipped(commands, width, height).vertices
    }

    /// The triangles and batches for `commands`, as [`draw`] makes them.
    fn clipped(commands: &[Command], width: f32, height: f32) -> Triangles {
        triangles(
            commands,
            &Theme::default(),
            surface(width, height, 1.0),
            &mut Text::new(MAX_ATLAS_SIZE).unwrap(),
        )
    }

    fn text(content: &str, origin: Point) -> Command {
        Command::Text {
            origin,
            content: String::from(content),
            size: Length::Pixels(12.0),
            color: SEE_THROUGH,
            font: FontToken::Ui.into(),
            weight: WeightToken::Text.into(),
        }
    }

    fn positions(vertices: &[Vertex]) -> Vec<[f32; 2]> {
        vertices.iter().map(|vertex| vertex.position).collect()
    }

    fn fill(rect: Rect) -> Command {
        Command::FillRects {
            color: RED,
            rects: vec![rect],
        }
    }

    #[test]
    fn a_shadow_draws_as_its_bands_filled_from_the_outside_in() {
        let theme = Theme::default();
        let area = Rect {
            x: 20.0,
            y: 20.0,
            width: 40.0,
            height: 30.0,
        };
        let shadow = Command::Shadow {
            rect: area,
            radius: LengthToken::LargeRadius.into(),
            color: ColorToken::Shadow.into(),
            offset: LengthToken::ShadowOffset.into(),
            blur: Length::Pixels(3.0),
        };
        let bands = achart_draw::shadow::bands(
            area,
            theme.length(LengthToken::LargeRadius),
            theme.length(LengthToken::ShadowOffset),
            3.0,
            theme.color(ColorToken::Shadow),
        );
        let fills: Vec<Command> = bands
            .into_iter()
            .map(|band| Command::FillTriangles {
                color: band.color.into(),
                triangles: band.triangles,
            })
            .collect();
        assert_eq!(fills.len(), 3, "a band for each pixel of blur");
        let drawn = draw(&[shadow], 100.0, 100.0);
        assert!(!drawn.is_empty());
        assert_eq!(drawn, draw(&fills, 100.0, 100.0));
    }

    #[test]
    fn a_rect_becomes_two_triangles_in_clip_space() {
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: 50.0,
            height: 25.0,
        };
        let vertices = draw(&[fill(rect)], 100.0, 100.0);
        let (left, top, right, bottom) = (-1.0, 1.0, 0.0, 0.5);
        assert_eq!(
            positions(&vertices),
            [
                [left, top],
                [right, top],
                [right, bottom],
                [left, top],
                [right, bottom],
                [left, bottom],
            ],
            "the top-left quarter of the width, y flipped"
        );
        assert!(
            vertices
                .iter()
                .all(|vertex| vertex.color == [255, 0, 0, 255]),
            "every corner has the fill colour"
        );
    }

    #[test]
    fn positions_scale_with_the_surface() {
        let rect = Rect {
            x: 100.0,
            y: 50.0,
            width: 100.0,
            height: 50.0,
        };
        let vertices = draw(&[fill(rect)], 200.0, 100.0);
        assert_eq!(
            vertices.first().map(|vertex| vertex.position),
            Some([0.0, 0.0]),
            "the top-left corner is the centre of the surface"
        );
        assert_eq!(
            vertices.get(2).map(|vertex| vertex.position),
            Some([1.0, -1.0]),
            "the bottom-right corner is the bottom-right of the surface"
        );
    }

    #[test]
    fn a_segment_is_a_quad_as_wide_as_the_stroke() {
        let stroke = Stroke {
            color: SEE_THROUGH,
            width: Length::Pixels(4.0),
            dash: Dash::SOLID,
        };
        // On a 256 pixel surface every position below is exact in f32.
        let horizontal = Command::Segments {
            stroke,
            segments: vec![[Point::new(64.0, 128.0), Point::new(192.0, 128.0)]],
        };
        let vertices = draw(&[horizontal], 256.0, 256.0);
        // From x 64 to 192 and y 126 to 130 in pixels.
        let (left, right, above, below) = (-0.5, 0.5, 0.015_625, -0.015_625);
        assert_eq!(
            positions(&vertices),
            [
                [left, below],
                [right, below],
                [right, above],
                [left, below],
                [right, above],
                [left, above],
            ],
            "a horizontal line widens up and down"
        );
        assert!(
            vertices.iter().all(|vertex| vertex.color == [1, 2, 3, 4]),
            "the stroke colour, alpha included"
        );

        let vertical = Command::Segments {
            stroke,
            segments: vec![[Point::new(128.0, 64.0), Point::new(128.0, 192.0)]],
        };
        let xs: Vec<f32> = positions(&draw(&[vertical], 256.0, 256.0))
            .iter()
            .map(|[x, _]| *x)
            .collect();
        let (left, right) = (-0.015_625, 0.015_625);
        assert_eq!(
            xs,
            [left, left, right, left, right, right],
            "a vertical line widens left and right"
        );
    }

    #[test]
    fn a_triangle_draws_with_a_fading_band_around_it() {
        let triangle = [
            Point::new(32.0, 32.0),
            Point::new(64.0, 32.0),
            Point::new(32.0, 64.0),
        ];
        let off_surface = [
            Point::new(0.0, 0.0),
            Point::new(f32::NAN, 0.0),
            Point::new(0.0, 25.0),
        ];
        let command = Command::FillTriangles {
            color: SEE_THROUGH,
            triangles: vec![triangle, off_surface],
        };
        let vertices = draw(&[command], 128.0, 128.0);
        assert_eq!(
            vertices.len(),
            3 + 3 * 6 + 2 * 3,
            "with a band along each side"
        );
        let (left, top, ..) = device_bounds(&vertices[..3], 128.0);
        assert_eq!((left, top), (32.5, 32.5), "half a pixel inside its sides");
        let (left, top, ..) = device_bounds(&vertices, 128.0);
        assert_eq!((left, top), (31.5, 31.5), "and a band half a pixel outside");
        assert!(
            vertices.iter().all(|vertex| vertex.color == [1, 2, 3, 4]),
            "every corner has the fill colour"
        );
    }

    #[test]
    fn a_polyline_needs_two_points() {
        let lone = Command::Polyline {
            stroke: Stroke {
                color: RED,
                width: Length::Pixels(2.0),
                dash: Dash::SOLID,
            },
            points: vec![Point::new(1.0, 1.0)],
        };
        assert!(draw(&[lone], 100.0, 100.0).is_empty(), "one point");
    }

    /// The bands of a rectangle outline from x 64 to 192 and y 64 to 128, 4 pixels wide.
    fn outline_bands() -> Vec<Command> {
        [
            [64.0, 64.0, 128.0, 4.0],
            [64.0, 124.0, 128.0, 4.0],
            [64.0, 68.0, 4.0, 56.0],
            [188.0, 68.0, 4.0, 56.0],
        ]
        .map(|[x, y, width, height]| {
            fill(Rect {
                x,
                y,
                width,
                height,
            })
        })
        .to_vec()
    }

    #[test]
    fn a_rect_outline_is_four_bands_inside_the_edges() {
        let stroke = Stroke {
            color: RED,
            width: Length::Pixels(4.0),
            dash: Dash::SOLID,
        };
        let bands = draw(&outline_bands(), 256.0, 256.0);
        for (rect, case) in [
            ([64.0, 64.0, 128.0, 64.0], "from the top left"),
            ([192.0, 128.0, -128.0, -64.0], "from the bottom right"),
        ] {
            let [x, y, width, height] = rect;
            let outline = Command::StrokeRects {
                stroke,
                rects: vec![Rect {
                    x,
                    y,
                    width,
                    height,
                }],
            };
            assert_eq!(draw(&[outline], 256.0, 256.0), bands, "{case}");
        }
    }

    #[test]
    fn a_dashed_rect_outline_runs_around_the_middle_of_its_bands() {
        let stroke = Stroke {
            color: RED,
            width: Length::Pixels(4.0),
            dash: DashPattern::new(&[4.0, 3.0]).unwrap().into(),
        };
        let outline = Command::StrokeRects {
            stroke,
            rects: vec![Rect {
                x: 64.0,
                y: 64.0,
                width: 128.0,
                height: 64.0,
            }],
        };
        let around = Command::Polyline {
            stroke,
            points: [
                (66.0, 66.0),
                (190.0, 66.0),
                (190.0, 126.0),
                (66.0, 126.0),
                (66.0, 66.0),
            ]
            .map(|(x, y)| Point::new(x, y))
            .to_vec(),
        };
        let drawn = draw(&[outline], 256.0, 256.0);
        assert!(!drawn.is_empty(), "dashes to draw");
        assert_eq!(
            drawn,
            draw(&[around], 256.0, 256.0),
            "clockwise from the top left"
        );
    }

    #[test]
    fn a_rect_too_small_for_its_outline_is_filled() {
        let stroke = Stroke {
            color: RED,
            width: Length::Pixels(4.0),
            dash: Dash::SOLID,
        };
        for (width, height) in [(8.0, 64.0), (64.0, 8.0)] {
            let rect = Rect {
                x: 64.0,
                y: 64.0,
                width,
                height,
            };
            let outline = Command::StrokeRects {
                stroke,
                rects: vec![rect],
            };
            assert_eq!(
                draw(&[outline], 256.0, 256.0),
                draw(&[fill(rect)], 256.0, 256.0),
                "{width} by {height}"
            );
        }
    }

    #[test]
    fn a_rect_outline_with_no_area_or_width_draws_nothing() {
        let rect = |width, height| Rect {
            x: 10.0,
            y: 10.0,
            width,
            height,
        };
        for (width, rects) in [
            (
                2.0,
                vec![
                    rect(0.0, 20.0),
                    rect(20.0, 0.0),
                    rect(f32::NAN, 20.0),
                    rect(20.0, f32::NAN),
                ],
            ),
            (
                2.0,
                vec![
                    rect(f32::INFINITY, 20.0),
                    rect(20.0, f32::NEG_INFINITY),
                    Rect {
                        x: f32::NEG_INFINITY,
                        ..rect(20.0, 20.0)
                    },
                    Rect {
                        y: f32::INFINITY,
                        ..rect(20.0, 20.0)
                    },
                ],
            ),
            (0.0, vec![rect(20.0, 20.0)]),
            (f32::NAN, vec![rect(20.0, 20.0)]),
            (f32::INFINITY, vec![rect(20.0, 20.0)]),
        ] {
            let outline = Command::StrokeRects {
                stroke: Stroke {
                    color: RED,
                    width: Length::Pixels(width),
                    dash: Dash::SOLID,
                },
                rects,
            };
            assert!(draw(&[outline], 100.0, 100.0).is_empty(), "width {width}");
        }
    }

    #[test]
    fn segments_without_a_direction_draw_nothing() {
        let stroke = Stroke {
            color: RED,
            width: Length::Pixels(2.0),
            dash: Dash::SOLID,
        };
        let here = Point::new(5.0, 5.0);
        let commands = [Command::Segments {
            stroke,
            segments: vec![
                [here, here],
                [here, Point::new(f32::INFINITY, 5.0)],
                [here, Point::new(f32::NAN, 5.0)],
            ],
        }];
        assert!(
            draw(&commands, 100.0, 100.0).is_empty(),
            "segments with no length or no direction"
        );
    }

    #[test]
    #[expect(
        clippy::float_cmp,
        reason = "texel positions are whole numbers over a power of two, exact in f32"
    )]
    fn solid_shapes_sample_the_solid_texel() {
        let square = fill(Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        let mut text_layout = Text::new(MAX_ATLAS_SIZE).unwrap();
        // The second pass checks the UVs follow the atlas once it has grown.
        for _ in 0..2 {
            let size = texels(text_layout.atlas().size());
            let vertices = triangles(
                core::slice::from_ref(&square),
                &Theme::default(),
                surface(100.0, 100.0, 1.0),
                &mut text_layout,
            )
            .vertices;
            let [x, y] = SOLID_TEXEL.map(|texel| (texels(texel) + 0.5) / size);
            for vertex in vertices {
                assert_eq!(
                    vertex.uv,
                    [x, y],
                    "the centre of the solid texel in a {size} atlas"
                );
            }
            assert!(text_layout.atlas_mut().grow());
        }
    }

    #[test]
    #[expect(
        clippy::float_cmp,
        reason = "texel positions are whole numbers over a power of two, exact in f32"
    )]
    fn each_glyph_is_a_quad_showing_its_mask() {
        let mut text_layout = Text::new(MAX_ATLAS_SIZE).unwrap();
        // The atlas has grown, so the UVs must be fractions of its new size. A full row comes
        // first, so the glyphs' masks start below the top of the atlas.
        let atlas = text_layout.atlas_mut();
        atlas.grow();
        let atlas_size = atlas.size();
        let wide = atlas_size - 2;
        atlas.insert(wide, 3, &vec![0; (wide * 3) as usize]);
        let origin = Point::new(8.0, 40.0);
        let glyphs = text_layout.layout(origin, "Hi", 12.0);
        let glyph = glyphs[1];
        assert!(glyph.mask.x > 0 && glyph.mask.y > 0, "{:?}", glyph.mask);
        // Laid out again, the glyphs come from the same masks.
        let vertices = triangles(
            &[text("Hi", origin)],
            &Theme::default(),
            surface(128.0, 128.0, 1.0),
            &mut text_layout,
        )
        .vertices;
        assert_eq!(vertices.len(), 6 * glyphs.len(), "two triangles a glyph");
        assert!(
            vertices.iter().all(|vertex| vertex.color == [1, 2, 3, 4]),
            "the text colour, alpha included"
        );
        // The i, after the H at the start of the row.
        let top_left = vertices[6];
        let size = texels(atlas_size);
        assert_eq!(
            top_left.uv,
            [texels(glyph.mask.x) / size, texels(glyph.mask.y) / size],
            "the top left of the glyph's mask"
        );
        assert_eq!(
            top_left.position,
            [glyph.rect.x / 64.0 - 1.0, 1.0 - glyph.rect.y / 64.0],
            "the top left of the glyph's quad"
        );
        let bottom_right = vertices[8].uv;
        let mask_end = [
            texels(glyph.mask.x + glyph.mask.width) / size,
            texels(glyph.mask.y + glyph.mask.height) / size,
        ];
        assert_eq!(bottom_right, mask_end, "the bottom right of the mask");
    }

    #[test]
    fn text_draws_in_order_with_shapes() {
        let square = fill(Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        let commands = [square.clone(), text("l", Point::new(0.0, 20.0)), square];
        let vertices = draw(&commands, 100.0, 100.0);
        let colors: Vec<[u8; 4]> = vertices
            .iter()
            .step_by(6)
            .map(|vertex| vertex.color)
            .collect();
        assert_eq!(
            colors,
            [[255, 0, 0, 255], [1, 2, 3, 4], [255, 0, 0, 255]],
            "square, glyph, square"
        );
    }

    #[test]
    fn text_without_ink_draws_nothing() {
        assert!(draw(&[text("   ", Point::new(5.0, 5.0))], 100.0, 100.0).is_empty());
    }

    #[test]
    fn surfaces_with_no_area_draw_nothing() {
        let rect = fill(Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        let surfaces = [
            (0.0, 100.0),
            (100.0, 0.0),
            (-1.0, 100.0),
            (100.0, -1.0),
            (f32::INFINITY, 100.0),
            (100.0, f32::INFINITY),
            (f32::NAN, 100.0),
            (100.0, f32::NAN),
        ];
        for (width, height) in surfaces {
            assert!(
                draw(core::slice::from_ref(&rect), width, height).is_empty(),
                "a {width} by {height} surface"
            );
        }
    }

    #[test]
    fn nothing_draws_where_a_corner_isnt_finite() {
        let unplaced = [
            fill(Rect {
                x: f32::NAN,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            }),
            fill(Rect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: f32::INFINITY,
            }),
            Command::Segments {
                stroke: Stroke {
                    color: RED,
                    width: Length::Pixels(f32::NAN),
                    dash: Dash::SOLID,
                },
                segments: vec![[Point::new(5.0, 5.0), Point::new(50.0, 50.0)]],
            },
        ];
        for command in unplaced {
            assert!(
                draw(core::slice::from_ref(&command), 100.0, 100.0).is_empty(),
                "{command:?} has a corner that isn't finite"
            );
        }
    }

    #[test]
    fn tokens_take_the_themes_values() {
        let commands = [
            Command::FillRects {
                color: ColorToken::Up.into(),
                rects: vec![Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 10.0,
                    height: 10.0,
                }],
            },
            Command::Segments {
                stroke: Stroke {
                    color: ColorToken::Down.into(),
                    width: LengthToken::LineWidth.into(),
                    dash: Dash::SOLID,
                },
                segments: vec![[Point::new(32.0, 64.0), Point::new(96.0, 64.0)]],
            },
        ];
        let light = Theme::new(Mode::Light);
        let mut wide = Layer::new("wide");
        wide.set(LengthToken::LineWidth, Value::try_from(8.0).unwrap());
        let theme = light.with(wide);
        let vertices = triangles(
            &commands,
            &theme,
            surface(128.0, 128.0, 1.0),
            &mut Text::new(MAX_ATLAS_SIZE).unwrap(),
        )
        .vertices;
        let [up, down] = [ColorToken::Up, ColorToken::Down].map(|token| {
            let color = light.color(token);
            [color.r, color.g, color.b, color.a]
        });
        assert_eq!(vertices.len(), 12, "two quads");
        assert!(
            vertices[..6].iter().all(|vertex| vertex.color == up),
            "the rectangle has the light mode's up colour"
        );
        assert!(
            vertices[6..].iter().all(|vertex| vertex.color == down),
            "the segment has its down colour"
        );
        // From y 60 to 68 in pixels.
        let ys: Vec<f32> = vertices[6..]
            .iter()
            .map(|vertex| vertex.position[1])
            .collect();
        assert_eq!(
            ys,
            [-0.0625, -0.0625, 0.0625, -0.0625, 0.0625, 0.0625],
            "the segment is 8 pixels wide, as the theme says"
        );
    }

    #[test]
    fn commands_draw_in_order() {
        let at = |x: f32| {
            fill(Rect {
                x,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            })
        };
        let vertices = draw(&[at(0.0), at(50.0)], 100.0, 100.0);
        let lefts: Vec<f32> = vertices
            .iter()
            .step_by(6)
            .map(|vertex| vertex.position[0])
            .collect();
        assert_eq!(lefts, [-1.0, 0.0], "the first command comes first");
    }

    #[test]
    fn bytes_match_the_vertex_layout() {
        let vertex = Vertex {
            position: [1.5, -2.0],
            uv: [0.25, 0.75],
            color: [1, 2, 3, 4],
        };
        let mut expected = Vec::new();
        for value in [1.5_f32, -2.0, 0.25, 0.75] {
            expected.extend_from_slice(&value.to_le_bytes());
        }
        expected.extend_from_slice(&[1, 2, 3, 4]);
        assert_eq!(
            to_bytes(&[vertex, vertex]),
            [&expected[..], &expected[..]].concat()
        );
        assert_eq!(
            expected.len(),
            VERTEX_SIZE,
            "a vertex is four f32s and four bytes"
        );
    }

    fn clip(offset: Point, rect: Rect, commands: Vec<Command>) -> Command {
        Command::Clip {
            offset,
            rect,
            commands,
        }
    }

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn scissor(x: u32, y: u32, width: u32, height: u32) -> Scissor {
        Scissor {
            x,
            y,
            width,
            height,
        }
    }

    /// Each batch's vertex range and scissor.
    fn batches(triangles: &Triangles) -> Vec<(core::ops::Range<usize>, Scissor)> {
        triangles
            .batches
            .iter()
            .map(|batch| (batch.vertices.clone(), batch.scissor))
            .collect()
    }

    #[test]
    fn a_list_without_clips_is_one_batch_over_the_surface() {
        let square = fill(rect(0.0, 0.0, 10.0, 10.0));
        let drawn = clipped(&[square.clone(), square], 100.5, 50.0);
        assert_eq!(
            batches(&drawn),
            [(0..12, scissor(0, 0, 100, 50))],
            "the whole pixels of the surface"
        );
        assert!(
            clipped(&[], 100.0, 50.0).batches.is_empty(),
            "no vertices, no batch"
        );
    }

    #[test]
    fn a_clip_moves_what_it_holds_and_scissors_it() {
        let square = fill(rect(0.0, 0.0, 10.0, 10.0));
        let commands = [
            square.clone(),
            clip(
                Point::new(32.0, 64.0),
                rect(0.0, 0.0, 40.0, 20.0),
                vec![square.clone()],
            ),
            square.clone(),
        ];
        let drawn = clipped(&commands, 128.0, 128.0);
        assert_eq!(
            batches(&drawn),
            [
                (0..6, scissor(0, 0, 128, 128)),
                (6..12, scissor(32, 64, 40, 20)),
                (12..18, scissor(0, 0, 128, 128)),
            ],
            "the clip's own batch between the surface's"
        );
        assert_eq!(
            drawn.vertices.get(6).map(|vertex| vertex.position),
            Some([-0.5, 0.0]),
            "the square's top left, moved to (32, 64)"
        );
        assert_eq!(
            drawn.vertices.get(12).map(|vertex| vertex.position),
            Some([-1.0, 1.0]),
            "the square after the clip isn't moved"
        );
    }

    #[test]
    fn nested_clips_add_their_offsets_and_intersect() {
        let square = fill(rect(0.0, 0.0, 10.0, 10.0));
        let inner = clip(
            Point::new(5.0, 10.0),
            rect(-100.0, 0.0, 1000.0, 10.0),
            vec![square.clone()],
        );
        let outer = clip(
            Point::new(20.0, 30.0),
            rect(0.0, 0.0, 40.0, 40.0),
            vec![inner, square],
        );
        let drawn = clipped(&[outer], 128.0, 128.0);
        assert_eq!(
            batches(&drawn),
            [
                (0..6, scissor(20, 40, 40, 10)),
                (6..12, scissor(20, 30, 40, 40)),
            ],
            "the inner clip within the outer one's sides, then the outer clip again"
        );
        assert_eq!(
            drawn.vertices.first().map(|vertex| vertex.position),
            Some([25.0 / 64.0 - 1.0, 1.0 - 40.0 / 64.0]),
            "the inner square at (25, 40)"
        );
    }

    #[test]
    fn clip_edges_round_to_whole_pixels_and_may_reach_back() {
        let square = fill(rect(0.0, 0.0, 10.0, 10.0));
        let cases = [
            (
                rect(10.4, 10.6, 20.2, 9.8),
                scissor(10, 11, 21, 9),
                "rounded",
            ),
            (
                rect(30.0, 40.0, -20.0, -10.0),
                scissor(10, 30, 20, 10),
                "reaching back",
            ),
            (
                rect(-50.0, 90.0, 100.0, 60.0),
                scissor(0, 90, 50, 10),
                "cut by the surface",
            ),
        ];
        for (area, expected, case) in cases {
            let drawn = clipped(
                &[clip(Point::new(0.0, 0.0), area, vec![square.clone()])],
                100.0,
                100.0,
            );
            assert_eq!(batches(&drawn), [(0..6, expected)], "{case}");
        }
    }

    #[test]
    fn a_clip_with_no_area_or_no_place_draws_nothing() {
        let square = fill(rect(0.0, 0.0, 10.0, 10.0));
        let origin = Point::new(0.0, 0.0);
        let cases = [
            (origin, rect(10.0, 10.0, 0.0, 10.0), "no width"),
            (
                origin,
                rect(10.0, 10.0, 10.0, 0.4),
                "less than half a pixel high",
            ),
            (origin, rect(100.0, 0.0, 10.0, 10.0), "right of the surface"),
            (origin, rect(0.0, -20.0, 10.0, 10.0), "above the surface"),
            (
                origin,
                rect(0.0, 0.0, f32::INFINITY, 10.0),
                "infinitely wide",
            ),
            (origin, rect(f32::NAN, 0.0, 10.0, 10.0), "a NaN side"),
            (
                Point::new(0.0, f32::NAN),
                rect(0.0, 0.0, 10.0, 10.0),
                "a NaN offset",
            ),
        ];
        for (offset, area, case) in cases {
            let drawn = clipped(&[clip(offset, area, vec![square.clone()])], 100.0, 100.0);
            assert_eq!(drawn, Triangles::default(), "{case}");
        }
        let nested = clip(
            origin,
            rect(0.0, 0.0, 50.0, 50.0),
            vec![clip(origin, rect(60.0, 0.0, 10.0, 10.0), vec![square])],
        );
        assert_eq!(
            clipped(&[nested], 100.0, 100.0),
            Triangles::default(),
            "inside clips that don't overlap"
        );
    }

    #[test]
    fn clips_next_to_each_other_with_one_scissor_share_a_batch() {
        let square = fill(rect(0.0, 0.0, 10.0, 10.0));
        let area = rect(0.0, 0.0, 50.0, 50.0);
        let origin = Point::new(0.0, 0.0);
        let commands = [
            clip(origin, area, vec![square.clone()]),
            clip(origin, area, vec![square.clone()]),
            clip(origin, rect(0.0, 0.0, 0.0, 50.0), vec![square.clone()]),
            clip(origin, area, vec![]),
            square,
        ];
        let drawn = clipped(&commands, 100.0, 100.0);
        assert_eq!(
            batches(&drawn),
            [
                (0..12, scissor(0, 0, 50, 50)),
                (12..18, scissor(0, 0, 100, 100)),
            ],
            "both squares in the clip, then the last one on the surface"
        );
    }

    #[test]
    fn text_in_a_clip_lands_where_the_clip_moves_it() {
        let origin = Point::new(8.0, 40.0);
        let mut text_layout = Text::new(MAX_ATLAS_SIZE).unwrap();
        let glyphs = text_layout.layout(Point::new(18.5, 60.0), "H", 12.0);
        let moved = clip(
            Point::new(10.5, 20.0),
            rect(0.0, 0.0, 100.0, 100.0),
            vec![text("H", origin)],
        );
        let vertices = triangles(
            &[moved],
            &Theme::default(),
            surface(128.0, 128.0, 1.0),
            &mut text_layout,
        )
        .vertices;
        let glyph = glyphs[0].rect;
        assert_eq!(
            vertices.first().map(|vertex| vertex.position),
            Some([glyph.x / 64.0 - 1.0, 1.0 - glyph.y / 64.0]),
            "laid out at (18.5, 60)"
        );
    }

    /// The device pixel bounding box `(left, top, right, bottom)` of `vertices` on a `size` by
    /// `size` physical surface.
    fn device_bounds(vertices: &[Vertex], size: f32) -> (f32, f32, f32, f32) {
        let mut bounds = (
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        );
        for vertex in vertices {
            let x = f32::midpoint(vertex.position[0], 1.0) * size;
            let y = (1.0 - vertex.position[1]) / 2.0 * size;
            bounds.0 = bounds.0.min(x);
            bounds.1 = bounds.1.min(y);
            bounds.2 = bounds.2.max(x);
            bounds.3 = bounds.3.max(y);
        }
        bounds
    }

    fn draw_scaled(commands: &[Command], size: f32, scale_factor: f64) -> Triangles {
        triangles(
            commands,
            &Theme::default(),
            surface(size, size, scale_factor),
            &mut Text::new(MAX_ATLAS_SIZE).unwrap(),
        )
    }

    #[test]
    fn fill_rects_snap_to_device_pixels_at_each_scale() {
        let command = Command::FillRects {
            color: RED,
            rects: vec![
                rect(10.25, 5.0, 3.0, 0.125),
                rect(20.0, 0.0, -4.0, 2.0),
                rect(1.0, 1.0, 0.0, 2.0),
                rect(1.0, 1.0, 2.0, 0.0),
                rect(f32::NAN, 1.0, 2.0, 2.0),
                rect(1.0, 1.0, 2.0, f32::INFINITY),
            ],
        };
        let cases = [
            (1.0, [(10.0, 5.0, 13.0, 6.0), (16.0, 0.0, 20.0, 2.0)]),
            (1.5, [(15.0, 8.0, 20.0, 9.0), (24.0, 0.0, 30.0, 3.0)]),
            (2.0, [(21.0, 10.0, 27.0, 11.0), (32.0, 0.0, 40.0, 4.0)]),
        ];
        for (scale, expected) in cases {
            let vertices = draw_scaled(core::slice::from_ref(&command), 256.0, scale).vertices;
            assert_eq!(vertices.len(), 12, "two drawable rects at scale {scale}");
            assert_eq!(
                device_bounds(&vertices[..6], 256.0),
                expected[0],
                "thin rect at scale {scale}"
            );
            assert_eq!(
                device_bounds(&vertices[6..], 256.0),
                expected[1],
                "negative-width rect at scale {scale}"
            );
        }
    }

    #[test]
    fn axis_aligned_segments_snap_and_scale_like_canvas() {
        let stroke = Stroke {
            color: RED,
            width: Length::Pixels(1.0),
            dash: Dash::SOLID,
        };
        let command = Command::Segments {
            stroke,
            segments: vec![
                [Point::new(0.25, 10.25), Point::new(50.0, 10.25)],
                [Point::new(7.0, 0.0), Point::new(7.0, 30.0)],
                [Point::new(1.25, 2.5), Point::new(3.0, 4.0)],
                [Point::new(f32::NAN, 1.0), Point::new(2.0, 2.0)],
                [Point::new(1.0, 1.0), Point::new(2.0, f32::INFINITY)],
            ],
        };
        // (scale, horizontal y bounds, vertical x bounds).
        let cases = [
            (1.0, (10.0, 11.0), (7.0, 8.0)),
            (1.5, (14.0, 16.0), (10.0, 12.0)),
            (2.0, (20.0, 22.0), (13.0, 15.0)),
        ];
        for (scale, horiz_y, vert_x) in cases {
            let vertices = draw_scaled(core::slice::from_ref(&command), 256.0, scale).vertices;
            assert_eq!(
                vertices.len(),
                6 + 6 + 18,
                "three valid segments at scale {scale}, the sloped one with fading ends"
            );
            let h = device_bounds(&vertices[..6], 256.0);
            assert_eq!((h.1, h.3), horiz_y, "horizontal band at scale {scale}");
            let v = device_bounds(&vertices[6..12], 256.0);
            assert_eq!((v.0, v.2), vert_x, "vertical band at scale {scale}");
        }
        // A 1.5-logical-px line at scale 2 covers 3 device pixels centred on a pixel centre.
        let wide = Command::Segments {
            stroke: Stroke {
                width: Length::Pixels(1.5),
                ..stroke
            },
            segments: vec![[Point::new(0.0, 10.0), Point::new(20.0, 10.0)]],
        };
        let bounds = device_bounds(&draw_scaled(&[wide], 256.0, 2.0).vertices, 256.0);
        assert_eq!((bounds.1, bounds.3), (19.0, 22.0), "3 device pixels");
    }

    #[test]
    fn polylines_snap_axis_aligned_pieces_and_break_at_non_finite_points() {
        let stroke = Stroke {
            color: RED,
            width: Length::Pixels(1.0),
            dash: Dash::SOLID,
        };
        let command = Command::Polyline {
            stroke,
            points: vec![
                Point::new(0.25, 10.25),
                Point::new(20.0, 10.25),
                Point::new(20.0, 30.5),
                Point::new(f32::NAN, 0.0),
                Point::new(60.0, 1.0),
                Point::new(64.0, 5.0),
            ],
        };
        // At scale 2, 1 logical px is 2 device px: horizontal y=10.25 snaps to centre 21 (20..22),
        // vertical x=20 snaps to centre 40 (39..41), and the diagonal after NaN scales to (120,2)..(128,10).
        let vertices = draw_scaled(&[command], 256.0, 2.0).vertices;
        assert_eq!(
            vertices.len(),
            3 * 6 + 4 * 6,
            "three segments across the NaN break, with four ends"
        );
        // Each is half a pixel wider on either side, where the shader covers nothing.
        let first = device_bounds(&vertices[..6], 256.0);
        assert_eq!((first.1, first.3), (19.5, 22.5), "horizontal piece");
        let second = device_bounds(&vertices[12..18], 256.0);
        assert_eq!((second.0, second.2), (38.5, 41.5), "vertical piece");
    }

    #[test]
    fn zero_or_invalid_stroke_widths_draw_nothing() {
        for width in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            let stroke = Stroke {
                color: RED,
                width: Length::Pixels(width),
                dash: Dash::SOLID,
            };
            let commands = [
                Command::Segments {
                    stroke,
                    segments: vec![[Point::new(0.0, 10.0), Point::new(20.0, 10.0)]],
                },
                Command::Polyline {
                    stroke,
                    points: vec![Point::new(0.0, 10.0), Point::new(20.0, 10.0)],
                },
                Command::StrokeRects {
                    stroke,
                    rects: vec![rect(0.0, 10.0, 20.0, 20.0)],
                },
            ];
            assert!(
                draw_scaled(&commands, 256.0, 2.0).vertices.is_empty(),
                "width {width}"
            );
        }
    }

    #[test]
    fn stroke_rects_and_triangles_scale_with_scale_factor() {
        let stroke = Stroke {
            color: RED,
            width: Length::Pixels(1.0),
            dash: Dash::SOLID,
        };
        let outline = Command::StrokeRects {
            stroke,
            rects: vec![rect(10.1, 20.1, 20.0, 19.8)],
        };
        // At scale 2, edges snap to (20, 40)..(60, 80) and the 2-device-px top band covers y 40..42.
        let vertices = draw_scaled(&[outline], 256.0, 2.0).vertices;
        assert_eq!(vertices.len(), 24, "four outline bands");
        assert_eq!(
            device_bounds(&vertices[..6], 256.0),
            (20.0, 40.0, 60.0, 42.0),
            "top band is 2 device pixels tall"
        );
        // A 3-logical-px rect (6 device px) still has an inside for a 2-device-px outline;
        // a 2-logical-px rect (4 device px) is filled.
        let narrow = Command::StrokeRects {
            stroke,
            rects: vec![rect(10.0, 10.0, 3.0, 20.0), rect(20.0, 10.0, 2.0, 20.0)],
        };
        assert_eq!(
            draw_scaled(&[narrow], 256.0, 2.0).vertices.len(),
            24 + 6,
            "outlined rect plus filled narrow rect"
        );
        // Triangles scale directly without edge snapping.
        let tri = Command::FillTriangles {
            color: RED,
            triangles: vec![[
                Point::new(1.25, 2.5),
                Point::new(10.0, 2.5),
                Point::new(1.25, 8.75),
            ]],
        };
        let verts = draw_scaled(&[tri], 256.0, 2.0).vertices;
        let (left, top, ..) = device_bounds(&verts, 256.0);
        assert_eq!(
            (left + 0.5, top + 0.5),
            (2.5, 5.0),
            "the scaled corner, inside the fading band"
        );
    }

    #[test]
    fn nested_clips_snap_to_device_pixels_at_scale_2() {
        let stroke = Stroke {
            color: RED,
            width: Length::Pixels(1.0),
            dash: Dash::SOLID,
        };
        let inner = clip(
            Point::new(0.5, 0.25),
            rect(0.0, 0.0, 5.0, 5.0),
            vec![Command::Segments {
                stroke,
                segments: vec![[Point::new(0.0, 1.0), Point::new(4.0, 1.0)]],
            }],
        );
        let outer = clip(
            Point::new(10.25, 0.0),
            rect(0.1, 0.0, 20.0, 10.0),
            vec![fill(rect(0.0, 0.0, 3.0, 2.0)), inner],
        );
        let drawn = draw_scaled(&[outer], 256.0, 2.0);
        assert_eq!(
            batches(&drawn),
            [
                (0..6, scissor(21, 0, 40, 20)),
                (6..12, scissor(22, 1, 10, 10)),
            ],
            "snapped device-pixel scissors at scale 2"
        );
        assert_eq!(
            device_bounds(&drawn.vertices[..6], 256.0),
            (21.0, 0.0, 27.0, 4.0),
            "outer clip rect"
        );
        let line_bounds = device_bounds(&drawn.vertices[6..12], 256.0);
        assert_eq!(
            (line_bounds.1, line_bounds.3),
            (2.0, 4.0),
            "inner clip line centred at device y 3"
        );
    }

    #[test]
    fn text_shapes_at_scaled_size_and_invalid_scale_falls_back_to_1() {
        let mut direct = Text::new(MAX_ATLAS_SIZE).unwrap();
        let expected = direct.layout(Point::new(20.0, 80.0), "H", 24.0);
        let mut from_mesh = Text::new(MAX_ATLAS_SIZE).unwrap();
        let verts = triangles(
            &[text("H", Point::new(10.0, 40.0))],
            &Theme::default(),
            surface(256.0, 256.0, 2.0),
            &mut from_mesh,
        )
        .vertices;
        let glyph = expected[0].rect;
        assert_eq!(
            device_bounds(&verts, 256.0),
            (
                glyph.x,
                glyph.y,
                glyph.x + glyph.width,
                glyph.y + glyph.height
            ),
            "text shaped at 24 device px at (20, 80)"
        );
        let one_x = draw_scaled(&[text("H", Point::new(10.0, 40.0))], 256.0, 1.0).vertices;
        let b1 = device_bounds(&one_x, 256.0);
        let b2 = device_bounds(&verts, 256.0);
        assert!(
            (b2.2 - b2.0) > 1.5 * (b1.2 - b1.0),
            "glyph is rasterised larger at scale 2: {b2:?} vs {b1:?}"
        );
        assert_eq!(
            draw_scaled(&[fill(rect(10.0, 10.0, 5.0, 5.0))], 256.0, 0.0).vertices,
            draw_scaled(&[fill(rect(10.0, 10.0, 5.0, 5.0))], 256.0, 1.0).vertices,
            "zero scale falls back to 1.0"
        );
    }

    #[test]
    fn half_finite_segments_and_polyline_breaks_do_not_draw_or_snap_diagonals() {
        let stroke = Stroke {
            color: RED,
            width: Length::Pixels(1.0),
            dash: Dash::SOLID,
        };
        let bad_segments = Command::Segments {
            stroke,
            segments: vec![
                [Point::new(f32::NAN, 10.0), Point::new(50.0, 10.0)],
                [Point::new(10.0, 10.0), Point::new(50.0, f32::NAN)],
            ],
        };
        assert!(draw_scaled(&[bad_segments], 256.0, 1.0).vertices.is_empty());
        let poly = |points: Vec<Point>| {
            draw_scaled(&[Command::Polyline { stroke, points }], 256.0, 1.0).vertices
        };
        // Half-finite breaks beside a diagonal must not trigger axis snapping on either axis.
        let (a0, a1) = (Point::new(10.3, 10.3), Point::new(20.7, 20.3));
        let base_a = poly(vec![a0, a1]);
        assert_eq!(poly(vec![a0, a1, Point::new(f32::NAN, a1.y)]), base_a);
        assert_eq!(poly(vec![Point::new(f32::NAN, a0.y), a0, a1]), base_a);
        let (b0, b1) = (Point::new(10.3, 10.3), Point::new(20.3, 20.7));
        let base_b = poly(vec![b0, b1]);
        assert_eq!(poly(vec![b0, b1, Point::new(b1.x, f32::NAN)]), base_b);
        assert_eq!(poly(vec![Point::new(b0.x, f32::NAN), b0, b1]), base_b);
    }

    #[test]
    fn polyline_axis_snapping_after_index_two_uses_next_point() {
        let stroke = Stroke {
            color: RED,
            width: Length::Pixels(1.0),
            dash: Dash::SOLID,
        };
        // points[2] -> points[3] is horizontal at y = 25.3 with non-integer x = 20.3.
        // At scale 2, y snaps to 51.0 (band 50..52) while x must stay 40.6, not snap to 41.0.
        let cmd = Command::Polyline {
            stroke,
            points: vec![
                Point::new(1.3, 2.3),
                Point::new(10.3, 12.3),
                Point::new(20.3, 25.3),
                Point::new(40.3, 25.3),
            ],
        };
        let verts = draw_scaled(&[cmd], 256.0, 2.0).vertices;
        assert_eq!(verts.len(), 3 * 6 + 2 * 6, "three segments and two ends");
        // The corners where the last segment starts lie on either side of its point, and its
        // fading end lies around the last point.
        let middle = |corners: [usize; 2]| {
            let (left, top, right, bottom) = device_bounds(&corners.map(|at| verts[at]), 256.0);
            (f32::midpoint(left, right), f32::midpoint(top, bottom))
        };
        let [last_piece_start, fading_end] = [[18, 23], [24, 26]];
        let (start_x, start_y) = middle(last_piece_start);
        assert!((start_x - 40.6).abs() < 1e-3, "x unsnapped: {start_x}");
        let (end_x, end_y) = middle(fading_end);
        assert!((end_x - 80.6).abs() < 1e-3, "x unsnapped: {end_x}");
        for y in [start_y, end_y] {
            assert!((y - 51.0).abs() < 1e-3, "horizontal segment snapped: {y}");
        }
    }

    #[test]
    fn extreme_normal_scale_factors_drop_overflowing_strokes_and_stay_finite() {
        let stroke = Stroke {
            color: RED,
            width: Length::Pixels(2.0),
            dash: Dash::SOLID,
        };
        let theme = Theme::default();
        let mut text_cache = Text::new(MAX_ATLAS_SIZE).unwrap();
        let mesh = super::Mesh {
            width: 256.0,
            height: 256.0,
            grid: crate::grid::Grid::new(f64::MAX),
            theme: &theme,
            text: &mut text_cache,
            origin: (0.0, 0.0),
            clip: super::Bounds {
                left: 0.0,
                top: 0.0,
                right: 256.0,
                bottom: 256.0,
            },
            step: super::BlendStep::Direct,
            vertices: Vec::new(),
            batch_starts: Vec::new(),
        };
        assert!(
            mesh.line(stroke).is_none(),
            "infinite device width is dropped instead of filling stroked rects"
        );
        let cmds = [
            Command::StrokeRects {
                stroke,
                rects: vec![rect(1.0, 1.0, 10.0, 10.0)],
            },
            fill(rect(1.0, 1.0, 10.0, 10.0)),
            Command::Segments {
                stroke,
                segments: vec![[Point::new(1.0, 1.0), Point::new(10.0, 1.0)]],
            },
            text("H", Point::new(1.0, 10.0)),
        ];
        assert!(
            draw_scaled(&cmds, 256.0, f64::MAX).vertices.is_empty(),
            "f64::MAX scale emits no non-finite geometry"
        );
        let tiny_verts = draw_scaled(&cmds, 256.0, f64::MIN_POSITIVE).vertices;
        assert!(
            tiny_verts
                .iter()
                .all(|v| v.position[0].is_finite() && v.position[1].is_finite()),
            "f64::MIN_POSITIVE scale emits only finite vertices"
        );
    }
}
