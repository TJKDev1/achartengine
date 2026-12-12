//! Turning draw commands into triangles the GPU can fill.
//!
//! Every shape becomes triangles, filled triangles as they are and everything else as quads split
//! in two, so the whole draw list draws with one pipeline and one draw call. A line is a quad
//! around each segment, as wide as the stroke. Polylines have no joins yet, which shows as a
//! notch at the corners of thick lines.
//!
//! Every vertex also points into the glyph atlas, and the pipeline multiplies the alpha of its
//! colour by the coverage there. A glyph's quad points at the glyph's mask. A solid shape points
//! at the atlas's one fully covered texel, so it keeps its colour.

use achart_draw::theme::Theme;
use achart_draw::{Color, Command, Point, Rect, Stroke};

use crate::text::{AtlasRect, SOLID_TEXEL, Text};

/// One corner of a triangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Vertex {
    /// The position in clip space: -1 to 1 from left to right and from bottom to top.
    pub(crate) position: [f32; 2],
    /// Where the vertex samples the atlas: 0 to 1 from left to right and from top to bottom.
    pub(crate) uv: [f32; 2],
    /// The colour as sRGB bytes with straight alpha, as in [`Color`].
    pub(crate) color: [u8; 4],
}

/// The size of a [`Vertex`] in the vertex buffer: four `f32`s and four bytes.
pub(crate) const VERTEX_SIZE: usize = 20;

/// The triangles that draw `commands` on a surface `width` by `height` pixels, three vertices
/// each, in drawing order, with the colours and lengths `theme` gives their tokens. A surface
/// with no area gets no triangles. Text is laid out with `text`, which adds the glyphs it hasn't
/// drawn before to its atlas.
pub(crate) fn triangles(
    commands: &[Command],
    theme: &Theme,
    width: f32,
    height: f32,
    text: &mut Text,
) -> Vec<Vertex> {
    let has_area = width > 0.0 && height > 0.0;
    if !has_area {
        return Vec::new();
    }
    let mut mesh = Mesh {
        width,
        height,
        theme,
        text,
        vertices: Vec::new(),
    };
    for command in commands {
        mesh.push_command(command);
    }
    mesh.vertices
}

/// The bytes of `vertices` laid out as the pipeline reads them.
pub(crate) fn to_bytes(vertices: &[Vertex]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(vertices.len().saturating_mul(VERTEX_SIZE));
    for vertex in vertices {
        for value in vertex.position.into_iter().chain(vertex.uv) {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(&vertex.color);
    }
    bytes
}

/// A stroke with its tokens resolved.
#[derive(Clone, Copy)]
struct Line {
    color: Color,
    /// In pixels.
    width: f32,
}

/// Triangles being built for a surface of a given size.
struct Mesh<'t> {
    width: f32,
    height: f32,
    theme: &'t Theme,
    text: &'t mut Text,
    vertices: Vec<Vertex>,
}

impl Mesh<'_> {
    /// Adds the triangles for `command`. Its tokens are resolved once, however many shapes it
    /// has.
    fn push_command(&mut self, command: &Command) {
        match command {
            Command::FillRects { color, rects } => {
                let fill = self.theme.paint(*color);
                for rect in rects {
                    self.push_quad(corners(*rect), fill);
                }
            }
            Command::FillTriangles { color, triangles } => {
                let fill = self.theme.paint(*color);
                for &[a, b, c] in triangles {
                    self.push_solid(&[a, b, c], fill);
                }
            }
            Command::Segments { stroke, segments } => {
                let line = self.line(*stroke);
                for [from, to] in segments {
                    self.push_segment(*from, *to, line);
                }
            }
            Command::Polyline { stroke, points } => {
                let line = self.line(*stroke);
                for pair in points.windows(2) {
                    if let [from, to] = pair {
                        self.push_segment(*from, *to, line);
                    }
                }
            }
            Command::Text {
                origin,
                content,
                size,
                color,
            } => {
                let (pixels, fill) = (self.theme.pixels(*size), self.theme.paint(*color));
                for glyph in self.text.layout(*origin, content, pixels) {
                    self.push_glyph(glyph.rect, glyph.mask, fill);
                }
            }
        }
    }

    /// The colour and width of `stroke` in the theme.
    fn line(&self, stroke: Stroke) -> Line {
        Line {
            color: self.theme.paint(stroke.color),
            width: self.theme.pixels(stroke.width),
        }
    }

    /// Adds a quad as wide as `line`, centred on the line from `from` to `to`.
    ///
    /// A segment with no length, or with an end that isn't finite, has no direction to widen it
    /// in. Dividing by its length then gives NaN corners, which [`Self::push_vertices`] drops,
    /// so it draws nothing.
    fn push_segment(&mut self, from: Point, to: Point, line: Line) {
        let (dx, dy) = (to.x - from.x, to.y - from.y);
        let length = (dx * dx + dy * dy).sqrt();
        let half = line.width / 2.0;
        let (nx, ny) = (-dy / length * half, dx / length * half);
        self.push_quad(
            [
                Point::new(from.x + nx, from.y + ny),
                Point::new(to.x + nx, to.y + ny),
                Point::new(to.x - nx, to.y - ny),
                Point::new(from.x - nx, from.y - ny),
            ],
            line.color,
        );
    }

    /// Adds two triangles filling the quad `corners`, listed in order around it, in one solid
    /// colour.
    fn push_quad(&mut self, [a, b, c, d]: [Point; 4], color: Color) {
        self.push_solid(&[a, b, c, a, c, d], color);
    }

    /// Adds the triangles whose corners are `corners`, three at a time, in one solid colour.
    fn push_solid(&mut self, corners: &[Point], color: Color) {
        let atlas_size = texels(self.text.atlas().size());
        let [x, y] = SOLID_TEXEL.map(|texel| (texels(texel) + 0.5) / atlas_size);
        let solid = Point::new(x, y);
        self.push_vertices(corners.iter().map(|&corner| (corner, solid)), color);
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
        let finite = |(point, _): (Point, Point)| point.x.is_finite() && point.y.is_finite();
        if !corners.clone().all(finite) {
            return;
        }
        let color = [color.r, color.g, color.b, color.a];
        for (corner, sample) in corners {
            let position = [
                corner.x / self.width * 2.0 - 1.0,
                1.0 - corner.y / self.height * 2.0,
            ];
            self.vertices.push(Vertex {
                position,
                uv: [sample.x, sample.y],
                color,
            });
        }
    }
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
mod tests {
    use super::{VERTEX_SIZE, Vertex, texels, to_bytes, triangles};
    use crate::text::{MAX_ATLAS_SIZE, SOLID_TEXEL, Text};
    use achart_draw::theme::{ColorToken, Layer, LengthToken, Mode, Theme, Value};
    use achart_draw::{Color, Command, Length, Paint, Point, Rect, Stroke};

    const RED: Paint = Paint::Color(Color::rgb(255, 0, 0));
    const SEE_THROUGH: Paint = Paint::Color(Color {
        r: 1,
        g: 2,
        b: 3,
        a: 4,
    });

    /// The triangles for `commands` in the default theme, with text laid out into a fresh
    /// atlas.
    fn draw(commands: &[Command], width: f32, height: f32) -> Vec<Vertex> {
        let theme = Theme::default();
        triangles(
            commands,
            &theme,
            width,
            height,
            &mut Text::new(MAX_ATLAS_SIZE).unwrap(),
        )
    }

    fn text(content: &str, origin: Point) -> Command {
        Command::Text {
            origin,
            content: String::from(content),
            size: Length::Pixels(12.0),
            color: SEE_THROUGH,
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
    fn a_triangle_becomes_three_vertices_in_clip_space() {
        let triangle = [
            Point::new(0.0, 0.0),
            Point::new(50.0, 0.0),
            Point::new(0.0, 25.0),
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
        let vertices = draw(&[command], 100.0, 100.0);
        assert_eq!(
            positions(&vertices),
            [[-1.0, 1.0], [0.0, 1.0], [-1.0, 0.5]],
            "the corners in order, y flipped, without the triangle that has a NaN corner"
        );
        assert!(
            vertices.iter().all(|vertex| vertex.color == [1, 2, 3, 4]),
            "every corner has the fill colour"
        );
    }

    #[test]
    fn a_polyline_draws_each_pair_of_points() {
        let stroke = Stroke {
            color: RED,
            width: Length::Pixels(2.0),
        };
        let points = vec![
            Point::new(0.0, 0.0),
            Point::new(10.0, 0.0),
            Point::new(10.0, 10.0),
        ];
        let polyline = draw(
            &[Command::Polyline {
                stroke,
                points: points.clone(),
            }],
            100.0,
            100.0,
        );
        let pairs = draw(
            &[Command::Segments {
                stroke,
                segments: vec![[points[0], points[1]], [points[1], points[2]]],
            }],
            100.0,
            100.0,
        );
        assert_eq!(polyline, pairs, "the same quads as its segments");

        let lone = Command::Polyline {
            stroke,
            points: vec![Point::new(1.0, 1.0)],
        };
        assert!(draw(&[lone], 100.0, 100.0).is_empty(), "one point");
    }

    #[test]
    fn segments_without_a_direction_draw_nothing() {
        let stroke = Stroke {
            color: RED,
            width: Length::Pixels(2.0),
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
                100.0,
                100.0,
                &mut text_layout,
            );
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
            128.0,
            128.0,
            &mut text_layout,
        );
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
        let surfaces = [(0.0, 100.0), (100.0, 0.0), (-1.0, 100.0), (100.0, -1.0)];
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
            128.0,
            128.0,
            &mut Text::new(MAX_ATLAS_SIZE).unwrap(),
        );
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
}
