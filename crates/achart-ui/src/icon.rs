//! Small line drawings for list rows and fields, drawn in a square with theme tokens.

use alloc::vec;
use alloc::vec::Vec;

use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Command, Dash, Length, Point, Rect, Stroke};

/// A line drawing a list row may start with, or a field may show before its text.
///
/// Each is drawn with thin lines in one colour inside a square, so it follows the theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    /// A magnifier: search.
    Search,
    /// A return arrow: something Enter runs, such as a command.
    Run,
    /// Two candles: a market symbol.
    Symbol,
    /// A page with a folded corner: a file.
    File,
    /// A pane with a line across it: an indicator or plugin to add.
    Pane,
    /// A gear: a setting.
    Setting,
    /// Two stacked layers: a workspace.
    Layers,
    /// A speech bubble: a question for an assistant.
    Chat,
    /// A shield: a permission to review.
    Shield,
    /// A triangle with an exclamation mark: a problem.
    Warning,
}

/// The cosine and sine of 45 degrees.
pub(crate) const COS_45: f32 = core::f32::consts::FRAC_1_SQRT_2;

/// A unit circle as `(cos, sin)` in 16 steps of 22.5 degrees, back to where it starts. The
/// values are written out because the crate has no float maths library and std's sine and
/// cosine aren't deterministic across platforms.
pub(crate) const CIRCLE: [(f32, f32); 17] = [
    (1.0, 0.0),
    (0.923_880, 0.382_683),
    (COS_45, COS_45),
    (0.382_683, 0.923_880),
    (0.0, 1.0),
    (-0.382_683, 0.923_880),
    (-COS_45, COS_45),
    (-0.923_880, 0.382_683),
    (-1.0, 0.0),
    (-0.923_880, -0.382_683),
    (-COS_45, -COS_45),
    (-0.382_683, -0.923_880),
    (0.0, -1.0),
    (0.382_683, -0.923_880),
    (COS_45, -COS_45),
    (0.923_880, -0.382_683),
    (1.0, 0.0),
];

/// The magnifier's lens: its centre, across and down from the top left, and its radius, as
/// fractions of the square.
const LENS_CENTRE: f32 = 0.42;
const LENS_RADIUS: f32 = 0.3;
/// Where the magnifier's handle ends, across and down: short of the corner, so the stroke
/// stays inside the square.
const HANDLE_END: f32 = 0.9;
/// The gear's hub radius, and where its eight teeth start and end, from its centre.
const HUB_RADIUS: f32 = 0.2;
const TOOTH_INNER: f32 = 0.3;
const TOOTH_OUTER: f32 = 0.42;

/// A drawing in a unit square, `(0, 0)` at its top left: lines through points, and circles as
/// a centre and a radius.
struct Sketch {
    lines: Vec<Vec<(f32, f32)>>,
    circles: Vec<((f32, f32), f32)>,
}

impl Icon {
    #[expect(
        clippy::too_many_lines,
        reason = "a table: one arm per icon, each a few lines of points"
    )]
    fn sketch(self) -> Sketch {
        let lines = |lines: Vec<Vec<(f32, f32)>>| Sketch {
            lines,
            circles: Vec::new(),
        };
        match self {
            Self::Search => {
                let rim = LENS_CENTRE + LENS_RADIUS * COS_45;
                Sketch {
                    lines: vec![vec![(rim, rim), (HANDLE_END, HANDLE_END)]],
                    circles: vec![((LENS_CENTRE, LENS_CENTRE), LENS_RADIUS)],
                }
            }
            Self::Run => lines(vec![
                vec![(0.85, 0.2), (0.85, 0.62), (0.18, 0.62)],
                vec![(0.4, 0.4), (0.18, 0.62), (0.4, 0.84)],
            ]),
            Self::Symbol => lines(vec![
                vec![(0.3, 0.12), (0.3, 0.88)],
                vec![(0.2, 0.3), (0.4, 0.3), (0.4, 0.7), (0.2, 0.7), (0.2, 0.3)],
                vec![(0.7, 0.18), (0.7, 0.78)],
                vec![
                    (0.6, 0.34),
                    (0.8, 0.34),
                    (0.8, 0.6),
                    (0.6, 0.6),
                    (0.6, 0.34),
                ],
            ]),
            Self::File => lines(vec![
                vec![
                    (0.6, 0.1),
                    (0.2, 0.1),
                    (0.2, 0.9),
                    (0.8, 0.9),
                    (0.8, 0.3),
                    (0.6, 0.1),
                ],
                vec![(0.6, 0.1), (0.6, 0.3), (0.8, 0.3)],
            ]),
            Self::Pane => lines(vec![
                vec![
                    (0.12, 0.15),
                    (0.88, 0.15),
                    (0.88, 0.85),
                    (0.12, 0.85),
                    (0.12, 0.15),
                ],
                vec![(0.12, 0.6), (0.88, 0.6)],
            ]),
            Self::Setting => Sketch {
                lines: CIRCLE
                    .iter()
                    .step_by(2)
                    .take(8)
                    .map(|(cos, sin)| {
                        vec![
                            (0.5 + TOOTH_INNER * cos, 0.5 + TOOTH_INNER * sin),
                            (0.5 + TOOTH_OUTER * cos, 0.5 + TOOTH_OUTER * sin),
                        ]
                    })
                    .collect(),
                circles: vec![((0.5, 0.5), HUB_RADIUS)],
            },
            Self::Layers => lines(vec![
                vec![
                    (0.1, 0.38),
                    (0.5, 0.18),
                    (0.9, 0.38),
                    (0.5, 0.58),
                    (0.1, 0.38),
                ],
                vec![(0.1, 0.62), (0.5, 0.82), (0.9, 0.62)],
            ]),
            Self::Chat => lines(vec![vec![
                (0.12, 0.15),
                (0.88, 0.15),
                (0.88, 0.68),
                (0.45, 0.68),
                (0.25, 0.88),
                (0.28, 0.68),
                (0.12, 0.68),
                (0.12, 0.15),
            ]]),
            Self::Shield => lines(vec![vec![
                (0.5, 0.08),
                (0.86, 0.22),
                (0.8, 0.6),
                (0.5, 0.92),
                (0.2, 0.6),
                (0.14, 0.22),
                (0.5, 0.08),
            ]]),
            Self::Warning => lines(vec![
                vec![(0.5, 0.1), (0.92, 0.86), (0.08, 0.86), (0.5, 0.1)],
                vec![(0.5, 0.38), (0.5, 0.6)],
                vec![(0.5, 0.7), (0.5, 0.74)],
            ]),
        }
    }

    /// The commands that draw the icon in `square`, in `color` with thin lines.
    pub(crate) fn commands(self, square: Rect, color: ColorToken) -> Vec<Command> {
        let sketch = self.sketch();
        let at = |(x, y): (f32, f32)| {
            Point::new(square.x + x * square.width, square.y + y * square.height)
        };
        let stroke = Stroke {
            color: color.into(),
            width: Length::Token(LengthToken::ThinLineWidth),
            dash: Dash::SOLID,
        };
        let circles = sketch.circles.into_iter().map(|((x, y), radius)| {
            CIRCLE
                .iter()
                .map(|(cos, sin)| at((x + radius * cos, y + radius * sin)))
                .collect()
        });
        let lines = sketch
            .lines
            .into_iter()
            .map(|line| line.into_iter().map(at).collect());
        circles
            .chain(lines)
            .map(|points| Command::Polyline { stroke, points })
            .collect()
    }
}

/// A filled dot of `diameter` in `color`, centred on `centre`: a fan of triangles round the
/// unit circle.
pub(crate) fn dot(centre: Point, diameter: f32, color: ColorToken) -> Command {
    let radius = diameter / 2.0;
    let at = |(cos, sin): &(f32, f32)| Point::new(centre.x + radius * cos, centre.y + radius * sin);
    let triangles = CIRCLE
        .windows(2)
        .filter_map(|pair| match pair {
            [a, b] => Some([centre, at(a), at(b)]),
            _ => None,
        })
        .collect();
    Command::FillTriangles {
        color: color.into(),
        triangles,
    }
}
