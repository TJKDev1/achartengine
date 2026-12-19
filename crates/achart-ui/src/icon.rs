//! Small line drawings for list rows and fields, drawn in a square with theme tokens.

use alloc::vec::Vec;
use core::fmt;

use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Command, Dash, Length, Point, Rect, Stroke};

/// A line drawing a list row may start with, or a field may show before its text.
///
/// Each is drawn with thin lines in one colour inside a square, so it follows the theme. An
/// icon is a handle to its drawing, kept as static data rather than code, so a plugin's build
/// links only the drawings it names: a widget tree is built at run time, and drawing one icon
/// from a `match` over the whole set would link every drawing into every plugin that draws any.
#[derive(Clone, Copy)]
pub struct Icon(&'static Drawing);

/// An icon's drawing in a unit square, `(0, 0)` at its top left: lines through points, and
/// circles as a centre and a radius.
struct Drawing {
    name: &'static str,
    lines: &'static [&'static [(f32, f32)]],
    circles: &'static [((f32, f32), f32)],
}

impl Icon {
    /// A magnifier: search.
    pub const SEARCH: Self = Self(&Drawing {
        name: "search",
        lines: &[&[(LENS_RIM, LENS_RIM), (HANDLE_END, HANDLE_END)]],
        circles: &[((LENS_CENTRE, LENS_CENTRE), LENS_RADIUS)],
    });
    /// A return arrow: something Enter runs, such as a command.
    pub const RUN: Self = Self(&Drawing {
        name: "run",
        lines: &[
            &[(0.85, 0.2), (0.85, 0.62), (0.18, 0.62)],
            &[(0.4, 0.4), (0.18, 0.62), (0.4, 0.84)],
        ],
        circles: &[],
    });
    /// Two candles: a market symbol.
    pub const SYMBOL: Self = Self(&Drawing {
        name: "symbol",
        lines: &[
            &[(0.3, 0.12), (0.3, 0.88)],
            &[(0.2, 0.3), (0.4, 0.3), (0.4, 0.7), (0.2, 0.7), (0.2, 0.3)],
            &[(0.7, 0.18), (0.7, 0.78)],
            &[
                (0.6, 0.34),
                (0.8, 0.34),
                (0.8, 0.6),
                (0.6, 0.6),
                (0.6, 0.34),
            ],
        ],
        circles: &[],
    });
    /// A page with a folded corner: a file.
    pub const FILE: Self = Self(&Drawing {
        name: "file",
        lines: &[
            &[
                (0.6, 0.1),
                (0.2, 0.1),
                (0.2, 0.9),
                (0.8, 0.9),
                (0.8, 0.3),
                (0.6, 0.1),
            ],
            &[(0.6, 0.1), (0.6, 0.3), (0.8, 0.3)],
        ],
        circles: &[],
    });
    /// A pane with a line across it: an indicator or plugin to add.
    pub const PANE: Self = Self(&Drawing {
        name: "pane",
        lines: &[
            &[
                (0.12, 0.15),
                (0.88, 0.15),
                (0.88, 0.85),
                (0.12, 0.85),
                (0.12, 0.15),
            ],
            &[(0.12, 0.6), (0.88, 0.6)],
        ],
        circles: &[],
    });
    /// A gear: a setting.
    pub const SETTING: Self = Self(&Drawing {
        name: "setting",
        // Eight teeth, 45 degrees apart from the right, as `CIRCLE`'s even steps.
        lines: &[
            &tooth(1.0, 0.0),
            &tooth(COS_45, COS_45),
            &tooth(0.0, 1.0),
            &tooth(-COS_45, COS_45),
            &tooth(-1.0, 0.0),
            &tooth(-COS_45, -COS_45),
            &tooth(0.0, -1.0),
            &tooth(COS_45, -COS_45),
        ],
        circles: &[((0.5, 0.5), HUB_RADIUS)],
    });
    /// Two stacked layers: a workspace.
    pub const LAYERS: Self = Self(&Drawing {
        name: "layers",
        lines: &[
            &[
                (0.1, 0.38),
                (0.5, 0.18),
                (0.9, 0.38),
                (0.5, 0.58),
                (0.1, 0.38),
            ],
            &[(0.1, 0.62), (0.5, 0.82), (0.9, 0.62)],
        ],
        circles: &[],
    });
    /// A speech bubble: a question for an assistant.
    pub const CHAT: Self = Self(&Drawing {
        name: "chat",
        lines: &[&[
            (0.12, 0.15),
            (0.88, 0.15),
            (0.88, 0.68),
            (0.45, 0.68),
            (0.25, 0.88),
            (0.28, 0.68),
            (0.12, 0.68),
            (0.12, 0.15),
        ]],
        circles: &[],
    });
    /// A shield: a permission to review.
    pub const SHIELD: Self = Self(&Drawing {
        name: "shield",
        lines: &[&[
            (0.5, 0.08),
            (0.86, 0.22),
            (0.8, 0.6),
            (0.5, 0.92),
            (0.2, 0.6),
            (0.14, 0.22),
            (0.5, 0.08),
        ]],
        circles: &[],
    });
    /// A triangle with an exclamation mark: a problem.
    pub const WARNING: Self = Self(&Drawing {
        name: "warning",
        lines: &[
            &[(0.5, 0.1), (0.92, 0.86), (0.08, 0.86), (0.5, 0.1)],
            &[(0.5, 0.38), (0.5, 0.6)],
            &[(0.5, 0.7), (0.5, 0.74)],
        ],
        circles: &[],
    });

    /// The icon's name, such as `search`, unique in the set.
    #[must_use]
    pub const fn name(self) -> &'static str {
        self.0.name
    }

    /// The commands that draw the icon in `square`, in `color` with thin lines.
    pub(crate) fn commands(self, square: Rect, color: ColorToken) -> Vec<Command> {
        let at = |(x, y): (f32, f32)| {
            Point::new(square.x + x * square.width, square.y + y * square.height)
        };
        let stroke = Stroke {
            color: color.into(),
            width: Length::Token(LengthToken::ThinLineWidth),
            dash: Dash::SOLID,
        };
        let circles = self.0.circles.iter().map(|&((x, y), radius)| {
            CIRCLE
                .iter()
                .map(|(cos, sin)| at((x + radius * cos, y + radius * sin)))
                .collect()
        });
        let lines = self
            .0
            .lines
            .iter()
            .map(|line| line.iter().copied().map(at).collect());
        circles
            .chain(lines)
            .map(|points| Command::Polyline { stroke, points })
            .collect()
    }
}

/// Icons are the same when they have the same name, which each icon's is.
impl PartialEq for Icon {
    fn eq(&self, other: &Self) -> bool {
        self.name() == other.name()
    }
}

impl Eq for Icon {}

impl fmt::Debug for Icon {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Icon({})", self.name())
    }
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
/// Where the handle meets the lens, across and down: on the rim, 45 degrees down from the right.
const LENS_RIM: f32 = LENS_CENTRE + LENS_RADIUS * COS_45;
/// Where the magnifier's handle ends, across and down: short of the corner, so the stroke
/// stays inside the square.
const HANDLE_END: f32 = 0.9;
/// The gear's hub radius, and where its eight teeth start and end, from its centre.
const HUB_RADIUS: f32 = 0.2;
const TOOTH_INNER: f32 = 0.3;
const TOOTH_OUTER: f32 = 0.42;

/// A gear's tooth pointing at `(cos, sin)` from the centre of the square.
const fn tooth(cos: f32, sin: f32) -> [(f32, f32); 2] {
    [
        (0.5 + TOOTH_INNER * cos, 0.5 + TOOTH_INNER * sin),
        (0.5 + TOOTH_OUTER * cos, 0.5 + TOOTH_OUTER * sin),
    ]
}

/// A filled dot of `diameter` in `color`, centred on `centre`: a fan of triangles round the
/// unit circle.
#[cfg(feature = "row-parts")]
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
