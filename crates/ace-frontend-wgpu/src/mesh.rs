//! Turning draw commands into triangles the GPU can fill.
//!
//! Every shape becomes one or more quads, each split into two triangles, so the whole draw list
//! draws with one pipeline and one draw call. A line is a quad around each segment, as wide as
//! the stroke. Polylines have no joins yet, which shows as a notch at the corners of thick lines.

use ace_draw::{Color, Command, Point, Rect, Stroke};

/// One corner of a triangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Vertex {
    /// The position in clip space: -1 to 1 from left to right and from bottom to top.
    pub(crate) position: [f32; 2],
    /// The colour as sRGB bytes with straight alpha, as in [`Color`].
    pub(crate) color: [u8; 4],
}

/// The size of a [`Vertex`] in the vertex buffer: two `f32`s and four bytes.
pub(crate) const VERTEX_SIZE: u64 = 12;

/// The triangles that draw `commands` on a surface `width` by `height` pixels, three vertices
/// each, in drawing order. Text isn't drawn yet. A surface with no area gets no triangles.
pub(crate) fn triangles(commands: &[Command], width: f32, height: f32) -> Vec<Vertex> {
    let mut mesh = Mesh {
        width,
        height,
        vertices: Vec::new(),
    };
    if width > 0.0 && height > 0.0 {
        for command in commands {
            mesh.add(command);
        }
    }
    mesh.vertices
}

/// The bytes of `vertices` laid out as the pipeline reads them.
pub(crate) fn to_bytes(vertices: &[Vertex]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(vertices.len().saturating_mul(12));
    for vertex in vertices {
        let [x, y] = vertex.position;
        bytes.extend_from_slice(&x.to_le_bytes());
        bytes.extend_from_slice(&y.to_le_bytes());
        bytes.extend_from_slice(&vertex.color);
    }
    bytes
}

/// Triangles being built for a surface of a given size.
struct Mesh {
    width: f32,
    height: f32,
    vertices: Vec<Vertex>,
}

impl Mesh {
    fn add(&mut self, command: &Command) {
        match command {
            Command::FillRects { color, rects } => {
                for rect in rects {
                    self.rect(*rect, *color);
                }
            }
            Command::Segments { stroke, segments } => {
                for [from, to] in segments {
                    self.segment(*from, *to, *stroke);
                }
            }
            Command::Polyline { stroke, points } => {
                for pair in points.windows(2) {
                    if let [from, to] = pair {
                        self.segment(*from, *to, *stroke);
                    }
                }
            }
            // Text needs shaping and a glyph atlas, which come later (#84).
            Command::Text { .. } => {}
        }
    }

    fn rect(&mut self, rect: Rect, color: Color) {
        let (left, top) = (rect.x, rect.y);
        let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
        self.quad(
            [
                Point::new(left, top),
                Point::new(right, top),
                Point::new(right, bottom),
                Point::new(left, bottom),
            ],
            color,
        );
    }

    /// A quad as wide as the stroke, centred on the line from `from` to `to`. A segment with no
    /// length has no direction to widen it in, so it draws nothing.
    fn segment(&mut self, from: Point, to: Point, stroke: Stroke) {
        let (dx, dy) = (to.x - from.x, to.y - from.y);
        let length = (dx * dx + dy * dy).sqrt();
        if !(length > 0.0 && length.is_finite()) {
            return;
        }
        let half = stroke.width / 2.0;
        let (nx, ny) = (-dy / length * half, dx / length * half);
        self.quad(
            [
                Point::new(from.x + nx, from.y + ny),
                Point::new(to.x + nx, to.y + ny),
                Point::new(to.x - nx, to.y - ny),
                Point::new(from.x - nx, from.y - ny),
            ],
            stroke.color,
        );
    }

    /// Two triangles covering the quad with corners `a`, `b`, `c`, `d` in order around it.
    fn quad(&mut self, [a, b, c, d]: [Point; 4], color: Color) {
        let color = [color.r, color.g, color.b, color.a];
        for corner in [a, b, c, a, c, d] {
            let position = [
                corner.x / self.width * 2.0 - 1.0,
                1.0 - corner.y / self.height * 2.0,
            ];
            self.vertices.push(Vertex { position, color });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Vertex, to_bytes, triangles};
    use ace_draw::{Color, Command, Point, Rect, Stroke};

    const RED: Color = Color::rgb(255, 0, 0);
    const SEE_THROUGH: Color = Color {
        r: 1,
        g: 2,
        b: 3,
        a: 4,
    };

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
        let vertices = triangles(&[fill(rect)], 100.0, 100.0);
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
        let vertices = triangles(&[fill(rect)], 200.0, 100.0);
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
            width: 4.0,
        };
        // On a 256 pixel surface every position below is exact in f32.
        let horizontal = Command::Segments {
            stroke,
            segments: vec![[Point::new(64.0, 128.0), Point::new(192.0, 128.0)]],
        };
        let vertices = triangles(&[horizontal], 256.0, 256.0);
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
        let xs: Vec<f32> = positions(&triangles(&[vertical], 256.0, 256.0))
            .iter()
            .map(|[x, _]| *x)
            .collect();
        assert_eq!(
            xs,
            [
                -0.015_625, -0.015_625, 0.015_625, -0.015_625, 0.015_625, 0.015_625
            ],
            "a vertical line widens left and right"
        );
    }

    #[test]
    fn a_polyline_draws_each_pair_of_points() {
        let stroke = Stroke {
            color: RED,
            width: 2.0,
        };
        let points = vec![
            Point::new(0.0, 0.0),
            Point::new(10.0, 0.0),
            Point::new(10.0, 10.0),
        ];
        let polyline = triangles(
            &[Command::Polyline {
                stroke,
                points: points.clone(),
            }],
            100.0,
            100.0,
        );
        let pairs = triangles(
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
        assert!(triangles(&[lone], 100.0, 100.0).is_empty(), "one point");
    }

    #[test]
    fn nothing_draws_what_has_no_size() {
        let stroke = Stroke {
            color: RED,
            width: 2.0,
        };
        let here = Point::new(5.0, 5.0);
        let commands = [
            Command::Segments {
                stroke,
                segments: vec![
                    [here, here],
                    [here, Point::new(f32::INFINITY, 5.0)],
                    [here, Point::new(f32::NAN, 5.0)],
                ],
            },
            Command::Text {
                origin: here,
                content: String::from("not yet"),
                size: 12.0,
                color: RED,
            },
        ];
        assert!(
            triangles(&commands, 100.0, 100.0).is_empty(),
            "segments with no length or direction, and text"
        );

        let rect = fill(Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        let surfaces = [(0.0, 100.0), (100.0, 0.0), (-1.0, 100.0), (100.0, -1.0)];
        for (width, height) in surfaces {
            assert!(
                triangles(core::slice::from_ref(&rect), width, height).is_empty(),
                "a {width} by {height} surface"
            );
        }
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
        let vertices = triangles(&[at(0.0), at(50.0)], 100.0, 100.0);
        let lefts: Vec<f32> = vertices.iter().step_by(6).map(|v| v.position[0]).collect();
        assert_eq!(lefts, [-1.0, 0.0], "the first command comes first");
    }

    #[test]
    fn bytes_match_the_vertex_layout() {
        let vertex = Vertex {
            position: [1.5, -2.0],
            color: [1, 2, 3, 4],
        };
        let mut expected = Vec::new();
        expected.extend_from_slice(&1.5_f32.to_le_bytes());
        expected.extend_from_slice(&(-2.0_f32).to_le_bytes());
        expected.extend_from_slice(&[1, 2, 3, 4]);
        assert_eq!(
            to_bytes(&[vertex, vertex]),
            [&expected[..], &expected[..]].concat()
        );
        assert_eq!(expected.len(), 12, "VERTEX_SIZE");
        assert_eq!(super::VERTEX_SIZE, 12);
    }
}
