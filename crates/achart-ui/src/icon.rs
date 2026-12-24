//! Small line drawings for buttons, list rows and fields, drawn in a square with theme tokens.

use alloc::vec::Vec;
use core::fmt;

use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Command, Dash, Length, Point, Rect, Stroke};

use crate::draw::whole;

/// A line drawing for a button, a list row or a field, or to stand alone as a
/// [`Widget::Icon`](crate::Widget::Icon), such as [`Icon::SEARCH`].
///
/// Each is drawn with `width.icon` lines in one colour inside a square, so it follows the theme.
/// It is `size.icon` square, on whole layout pixels.
#[derive(Clone, Copy)]
pub struct Icon(&'static Drawing);

/// An icon's drawing in a unit square, `(0, 0)` at its top left: lines through points, and
/// circles as a centre and a radius.
//
// Drawn to be sharp at 16 pixels on a screen of scale 1, where a line is one pixel wide. Level and
// upright lines run along the middles of pixels, at 1.5 or 7.5, and end on their edges or on
// another line. The middle of an icon is 7.5, not 8, so that a line down it covers one pixel and
// both sides match. Lines keep at least a pixel between them.
//
// Data rather than a `match` in code, so a plugin links only the drawings it names (#699).
struct Drawing {
    name: &'static str,
    lines: &'static [&'static [(f32, f32)]],
    circles: &'static [((f32, f32), f32)],
}

impl Icon {
    /// A magnifier: search.
    pub const SEARCH: Self = Self(&Drawing {
        name: "search",
        lines: &[&[g(10.0, 10.0), g(13.7, 13.7)]],
        circles: &[(g(6.5, 6.5), 5.0 / 16.0)],
    });
    /// A return arrow: something Enter runs, such as a command.
    pub const RUN: Self = Self(&Drawing {
        name: "run",
        lines: &[
            &[g(12.5, 3.0), g(12.5, 8.5), g(2.5, 8.5)],
            &[g(5.5, 5.5), g(2.5, 8.5), g(5.5, 11.5)],
        ],
        circles: &[],
    });
    /// Two candles: a market symbol.
    pub const SYMBOL: Self = Self(&Drawing {
        name: "symbol",
        lines: &[
            &[g(4.5, 2.0), g(4.5, 4.5)],
            &[
                g(2.5, 4.5),
                g(6.5, 4.5),
                g(6.5, 11.5),
                g(2.5, 11.5),
                g(2.5, 4.5),
            ],
            &[g(4.5, 11.5), g(4.5, 14.0)],
            &[g(10.5, 1.0), g(10.5, 3.5)],
            &[
                g(8.5, 3.5),
                g(12.5, 3.5),
                g(12.5, 9.5),
                g(8.5, 9.5),
                g(8.5, 3.5),
            ],
            &[g(10.5, 9.5), g(10.5, 12.0)],
        ],
        circles: &[],
    });
    /// A page with a folded corner: a file.
    pub const FILE: Self = Self(&Drawing {
        name: "file",
        lines: &[
            &[
                g(7.5, 1.5),
                g(3.5, 1.5),
                g(3.5, 13.5),
                g(11.5, 13.5),
                g(11.5, 5.5),
                g(7.5, 1.5),
            ],
            &[g(7.5, 1.5), g(7.5, 5.5), g(11.5, 5.5)],
        ],
        circles: &[],
    });
    /// A pane with a line across it: an indicator or plugin to add.
    pub const PANE: Self = Self(&Drawing {
        name: "pane",
        lines: &[
            &[
                g(1.5, 2.5),
                g(13.5, 2.5),
                g(13.5, 12.5),
                g(1.5, 12.5),
                g(1.5, 2.5),
            ],
            &[g(1.5, 8.5), g(13.5, 8.5)],
        ],
        circles: &[],
    });
    /// Two sliders: a setting.
    pub const SETTING: Self = Self(&Drawing {
        name: "setting",
        lines: &[
            &[g(1.0, 4.5), g(7.5, 4.5)],
            &[g(11.5, 4.5), g(14.0, 4.5)],
            &[g(1.0, 10.5), g(3.5, 10.5)],
            &[g(7.5, 10.5), g(14.0, 10.5)],
        ],
        circles: &[(g(9.5, 4.5), 2.0 / 16.0), (g(5.5, 10.5), 2.0 / 16.0)],
    });
    /// Two stacked layers: a workspace.
    pub const LAYERS: Self = Self(&Drawing {
        name: "layers",
        lines: &[
            &[
                g(7.5, 2.5),
                g(13.5, 5.5),
                g(7.5, 8.5),
                g(1.5, 5.5),
                g(7.5, 2.5),
            ],
            &[g(1.5, 9.5), g(7.5, 12.5), g(13.5, 9.5)],
        ],
        circles: &[],
    });
    /// A speech bubble: a question for an assistant.
    pub const CHAT: Self = Self(&Drawing {
        name: "chat",
        lines: &[&[
            g(1.5, 2.5),
            g(13.5, 2.5),
            g(13.5, 10.5),
            g(7.5, 10.5),
            g(4.5, 13.5),
            g(4.5, 10.5),
            g(1.5, 10.5),
            g(1.5, 2.5),
        ]],
        circles: &[],
    });
    /// A shield: a permission to review.
    pub const SHIELD: Self = Self(&Drawing {
        name: "shield",
        lines: &[&[
            g(7.5, 1.5),
            g(12.5, 3.5),
            g(12.5, 7.5),
            g(11.2, 10.6),
            g(7.5, 13.5),
            g(3.8, 10.6),
            g(2.5, 7.5),
            g(2.5, 3.5),
            g(7.5, 1.5),
        ]],
        circles: &[],
    });
    /// A triangle with an exclamation mark: a problem.
    pub const WARNING: Self = Self(&Drawing {
        name: "warning",
        lines: &[
            &[g(7.5, 1.5), g(13.8, 12.5), g(1.2, 12.5), g(7.5, 1.5)],
            &[g(7.5, 5.0), g(7.5, 8.0)],
            &[g(7.5, 10.0), g(7.5, 11.0)],
        ],
        circles: &[],
    });

    /// A plus: something to add.
    pub const PLUS: Self = Self(&Drawing {
        name: "plus",
        lines: &[&[g(7.5, 2.0), g(7.5, 13.0)], &[g(2.0, 7.5), g(13.0, 7.5)]],
        circles: &[],
    });
    /// A cross: close.
    pub const CLOSE: Self = Self(&Drawing {
        name: "close",
        lines: &[&[g(3.2, 3.2), g(11.8, 11.8)], &[g(11.8, 3.2), g(3.2, 11.8)]],
        circles: &[],
    });
    /// A sun: switch to the light theme.
    pub const SUN: Self = Self(&Drawing {
        name: "sun",
        lines: &[
            &[g(7.5, 1.0), g(7.5, 3.0)],
            &[g(7.5, 12.0), g(7.5, 14.0)],
            &[g(1.0, 7.5), g(3.0, 7.5)],
            &[g(12.0, 7.5), g(14.0, 7.5)],
            &[g(4.4, 4.4), g(2.9, 2.9)],
            &[g(4.4, 10.6), g(2.9, 12.1)],
            &[g(10.6, 4.4), g(12.1, 2.9)],
            &[g(10.6, 10.6), g(12.1, 12.1)],
        ],
        circles: &[(g(7.5, 7.5), 3.0 / 16.0)],
    });
    /// A crescent moon: switch to the dark theme.
    pub const MOON: Self = Self(&Drawing {
        name: "moon",
        lines: &[&[
            g(13.5, 8.0),
            g(12.9, 10.2),
            g(11.5, 12.0),
            g(9.6, 13.1),
            g(7.3, 13.5),
            g(5.1, 13.0),
            g(3.3, 11.7),
            g(2.0, 9.9),
            g(1.5, 7.7),
            g(1.9, 5.4),
            g(3.0, 3.5),
            g(4.8, 2.1),
            g(7.0, 1.5),
            g(6.1, 3.5),
            g(6.2, 5.8),
            g(7.3, 7.7),
            g(9.2, 8.8),
            g(11.5, 8.9),
            g(13.5, 8.0),
        ]],
        circles: &[],
    });
    /// A chevron pointing down: something that opens below.
    pub const CHEVRON_DOWN: Self = Self(&Drawing {
        name: "chevron-down",
        lines: &[&[g(3.5, 5.5), g(7.5, 9.5), g(11.5, 5.5)]],
        circles: &[],
    });
    /// A chevron pointing right: something that opens a level of its own.
    pub const CHEVRON_RIGHT: Self = Self(&Drawing {
        name: "chevron-right",
        lines: &[&[g(5.5, 3.5), g(9.5, 7.5), g(5.5, 11.5)]],
        circles: &[],
    });
    /// A tick: what is chosen, such as a dropdown's option.
    pub const TICK: Self = Self(&Drawing {
        name: "tick",
        lines: &[&[g(3.0, 8.0), g(6.0, 11.0), g(12.0, 4.0)]],
        circles: &[],
    });
    /// An arrow pointing left: back to what was shown before.
    pub const BACK: Self = Self(&Drawing {
        name: "back",
        lines: &[
            &[g(12.5, 7.5), g(2.5, 7.5)],
            &[g(6.5, 3.5), g(2.5, 7.5), g(6.5, 11.5)],
        ],
        circles: &[],
    });
    /// An arrow turning back: put a value back as it was.
    pub const RESET: Self = Self(&Drawing {
        name: "reset",
        lines: &[
            &[g(2.5, 3.5), g(2.5, 6.5), g(5.5, 6.5)],
            &[
                g(2.6, 6.5),
                g(2.9, 5.6),
                g(4.0, 4.0),
                g(5.6, 2.9),
                g(7.5, 2.5),
                g(9.4, 2.9),
                g(11.0, 4.0),
                g(12.1, 5.6),
                g(12.5, 7.5),
                g(12.1, 9.4),
                g(11.0, 11.0),
                g(9.4, 12.1),
                g(7.5, 12.5),
                g(5.6, 12.1),
                g(4.0, 11.0),
            ],
        ],
        circles: &[],
    });
    /// Three dots in a row: more actions.
    pub const MORE: Self = Self(&Drawing {
        name: "more",
        // Fills the dots' middles, which a circle's line may not reach on a dense screen.
        lines: &[
            &[g(2.0, 7.5), g(3.0, 7.5)],
            &[g(7.0, 7.5), g(8.0, 7.5)],
            &[g(12.0, 7.5), g(13.0, 7.5)],
        ],
        circles: &[
            (g(2.5, 7.5), 0.7 / 16.0),
            (g(7.5, 7.5), 0.7 / 16.0),
            (g(12.5, 7.5), 0.7 / 16.0),
        ],
    });
    /// An eye: shown.
    pub const EYE: Self = Self(&Drawing {
        name: "eye",
        lines: &[
            &[
                g(1.3, 7.5),
                g(2.3, 5.9),
                g(3.8, 4.6),
                g(5.6, 3.8),
                g(7.5, 3.5),
                g(9.4, 3.8),
                g(11.2, 4.6),
                g(12.7, 5.9),
                g(13.7, 7.5),
                g(12.7, 9.1),
                g(11.2, 10.4),
                g(9.4, 11.2),
                g(7.5, 11.5),
                g(5.6, 11.2),
                g(3.8, 10.4),
                g(2.3, 9.1),
                g(1.3, 7.5),
            ],
            &[g(7.0, 7.5), g(8.0, 7.5)],
        ],
        circles: &[(g(7.5, 7.5), 0.8 / 16.0)],
    });
    /// A five-pointed star: a favourite.
    pub const STAR: Self = Self(&Drawing {
        name: "star",
        lines: &[&[
            g(7.5, 1.5),
            g(9.5, 5.5),
            g(13.5, 6.0),
            g(10.5, 9.0),
            g(11.5, 13.3),
            g(7.5, 11.0),
            g(3.5, 13.3),
            g(4.5, 9.0),
            g(1.5, 6.0),
            g(5.5, 5.5),
            g(7.5, 1.5),
        ]],
        circles: &[],
    });
    /// A pushpin, its head above a needle: pinned, such as a source the palette starts first.
    pub const PIN: Self = Self(&Drawing {
        name: "pin",
        lines: &[
            &[
                g(5.5, 1.5),
                g(9.5, 1.5),
                g(9.5, 5.5),
                g(11.5, 8.5),
                g(3.5, 8.5),
                g(5.5, 5.5),
                g(5.5, 1.5),
            ],
            &[g(7.5, 8.5), g(7.5, 14.0)],
        ],
        circles: &[],
    });
    /// A pointer: the drawing tool that selects.
    pub const CURSOR: Self = Self(&Drawing {
        name: "cursor",
        lines: &[&[
            g(3.5, 1.5),
            g(11.5, 9.5),
            g(7.5, 9.5),
            g(3.5, 13.5),
            g(3.5, 1.5),
        ]],
        circles: &[],
    });
    /// A line between two handles: a trend line.
    pub const TREND_LINE: Self = Self(&Drawing {
        name: "trend-line",
        lines: &[&[g(3.8, 11.2), g(11.2, 3.8)]],
        circles: &[(g(2.7, 12.3), 1.5 / 16.0), (g(12.3, 2.7), 1.5 / 16.0)],
    });
    /// A level line: a horizontal line, or a window's minimise button.
    pub const HORIZONTAL_LINE: Self = Self(&Drawing {
        name: "horizontal-line",
        lines: &[&[g(1.0, 7.5), g(14.0, 7.5)]],
        circles: &[],
    });
    /// Four level lines, unevenly spaced: Fibonacci retracements.
    pub const FIBONACCI: Self = Self(&Drawing {
        name: "fibonacci",
        lines: &[
            &[g(1.0, 1.5), g(14.0, 1.5)],
            &[g(1.0, 5.5), g(14.0, 5.5)],
            &[g(1.0, 8.5), g(14.0, 8.5)],
            &[g(1.0, 13.5), g(14.0, 13.5)],
        ],
        circles: &[],
    });
    /// A rectangle: the rectangle tool, or a window's maximise button.
    pub const RECTANGLE: Self = Self(&Drawing {
        name: "rectangle",
        lines: &[&[
            g(1.5, 3.5),
            g(13.5, 3.5),
            g(13.5, 11.5),
            g(1.5, 11.5),
            g(1.5, 3.5),
        ]],
        circles: &[],
    });
    /// A capital T: a text note.
    pub const TEXT: Self = Self(&Drawing {
        name: "text",
        lines: &[
            &[g(2.5, 5.0), g(2.5, 2.5), g(12.5, 2.5), g(12.5, 5.0)],
            &[g(7.5, 2.5), g(7.5, 12.5)],
            &[g(5.0, 12.5), g(10.0, 12.5)],
        ],
        circles: &[],
    });
    /// A pencil: freehand drawing.
    pub const BRUSH: Self = Self(&Drawing {
        name: "brush",
        lines: &[
            &[
                g(1.5, 13.5),
                g(1.5, 10.5),
                g(10.5, 1.5),
                g(13.5, 4.5),
                g(4.5, 13.5),
                g(1.5, 13.5),
            ],
            &[g(8.0, 4.0), g(11.0, 7.0)],
        ],
        circles: &[],
    });
    /// A ruler: measure.
    pub const RULER: Self = Self(&Drawing {
        name: "ruler",
        lines: &[
            &[
                g(1.5, 4.5),
                g(13.5, 4.5),
                g(13.5, 10.5),
                g(1.5, 10.5),
                g(1.5, 4.5),
            ],
            &[g(4.5, 4.5), g(4.5, 7.0)],
            &[g(7.5, 4.5), g(7.5, 8.0)],
            &[g(10.5, 4.5), g(10.5, 7.0)],
        ],
        circles: &[],
    });
    /// A horseshoe magnet: snap to prices.
    pub const MAGNET: Self = Self(&Drawing {
        name: "magnet",
        lines: &[
            &[
                g(1.5, 1.5),
                g(1.5, 7.5),
                g(1.8, 9.4),
                g(2.6, 11.0),
                g(4.0, 12.4),
                g(5.6, 13.2),
                g(7.5, 13.5),
                g(9.4, 13.2),
                g(11.0, 12.4),
                g(12.4, 11.0),
                g(13.2, 9.4),
                g(13.5, 7.5),
                g(13.5, 1.5),
                g(9.5, 1.5),
                g(9.5, 7.5),
                g(9.2, 8.5),
                g(8.5, 9.2),
                g(7.5, 9.5),
                g(6.5, 9.2),
                g(5.8, 8.5),
                g(5.5, 7.5),
                g(5.5, 1.5),
                g(1.5, 1.5),
            ],
            &[g(1.5, 4.5), g(5.5, 4.5)],
            &[g(9.5, 4.5), g(13.5, 4.5)],
        ],
        circles: &[],
    });

    /// Three candles: a candlestick chart. [`Icon::SYMBOL`] has two, for a market symbol.
    pub const CANDLES: Self = Self(&Drawing {
        name: "candles",
        lines: &[
            &[g(2.5, 3.0), g(2.5, 5.5)],
            &[
                g(1.5, 5.5),
                g(3.5, 5.5),
                g(3.5, 10.5),
                g(1.5, 10.5),
                g(1.5, 5.5),
            ],
            &[g(2.5, 10.5), g(2.5, 13.0)],
            &[g(7.5, 1.0), g(7.5, 3.5)],
            &[
                g(6.5, 3.5),
                g(8.5, 3.5),
                g(8.5, 8.5),
                g(6.5, 8.5),
                g(6.5, 3.5),
            ],
            &[g(7.5, 8.5), g(7.5, 11.0)],
            &[g(12.5, 4.0), g(12.5, 6.5)],
            &[
                g(11.5, 6.5),
                g(13.5, 6.5),
                g(13.5, 11.5),
                g(11.5, 11.5),
                g(11.5, 6.5),
            ],
            &[g(12.5, 11.5), g(12.5, 14.0)],
        ],
        circles: &[],
    });
    /// A line that rises, dips and rises again: a line chart.
    pub const LINE: Self = Self(&Drawing {
        name: "line",
        lines: &[&[g(1.2, 10.8), g(5.5, 6.5), g(8.5, 9.5), g(13.8, 4.2)]],
        circles: &[],
    });

    /// Every icon, in the order they are declared.
    pub const ALL: [Self; 34] = [
        Self::SEARCH,
        Self::RUN,
        Self::SYMBOL,
        Self::FILE,
        Self::PANE,
        Self::SETTING,
        Self::LAYERS,
        Self::CHAT,
        Self::SHIELD,
        Self::WARNING,
        Self::PLUS,
        Self::CLOSE,
        Self::SUN,
        Self::MOON,
        Self::CHEVRON_DOWN,
        Self::CHEVRON_RIGHT,
        Self::TICK,
        Self::BACK,
        Self::RESET,
        Self::MORE,
        Self::EYE,
        Self::STAR,
        Self::PIN,
        Self::CURSOR,
        Self::TREND_LINE,
        Self::HORIZONTAL_LINE,
        Self::FIBONACCI,
        Self::RECTANGLE,
        Self::TEXT,
        Self::BRUSH,
        Self::RULER,
        Self::MAGNET,
        Self::CANDLES,
        Self::LINE,
    ];

    /// The icon's name, such as `search`, unique in the set.
    #[must_use]
    pub const fn name(self) -> &'static str {
        self.0.name
    }

    /// The icon called `name`, such as the one a plugin's manifest names, or `None` if this
    /// version of the set has no such icon, as when the plugin was built with a newer one.
    ///
    /// It links every icon's drawing, so a plugin that knows its icons uses the constants.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|icon| icon.name() == name)
    }

    /// The commands that draw the icon in `square`, moved onto whole pixels, in `color` with
    /// `width.icon` lines.
    pub(crate) fn commands(self, square: Rect, color: ColorToken) -> Vec<Command> {
        // Between pixels, every line that isn't level or upright would blur.
        let side = whole(square.width);
        let left = whole(square.x + (square.width - side) / 2.0);
        let top = whole(square.y + (square.height - side) / 2.0);
        let at = |(x, y): (f32, f32)| Point::new(left + x * side, top + y * side);
        let stroke = Stroke {
            color: color.into(),
            width: Length::Token(LengthToken::IconLineWidth),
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

/// Icons are equal when their names are; each icon's name is unique.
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

/// A point on the 16-unit grid the icons are drawn on, as a fraction of the square.
const fn g(x: f32, y: f32) -> (f32, f32) {
    (x / 16.0, y / 16.0)
}
