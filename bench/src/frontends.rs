//! Each frontend's work on one kind of draw command: the wgpu frontend's triangles and vertex
//! bytes, and the Canvas2D frontend's calls into its `Recorder` (ADR 0070).
//!
//! Each list holds as many shapes as the standard chart draws of that kind on a plot 2,000
//! pixels wide, so the numbers compare with a frame's.

use achart_draw::theme::{ColorToken, FontToken, LengthToken, Mode, Theme, WeightToken};
use achart_draw::{Command, Dash, DashPattern, Paint, Point, Rect, Stroke};
use achart_frontend_canvas::{Recorder, Surface};
use achart_frontend_wgpu::Tessellator;

use crate::Error;
use crate::frame::CHART_SIZE;

/// A kind of draw command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 2,000 filled rectangles, as candle bodies.
    FillRects,
    /// 2,000 filled triangles, as markers.
    FillTriangles,
    /// 4,000 segments, as wicks.
    Segments,
    /// A polyline of 8,000 points, as a line at its level of detail.
    Polyline,
    /// The same polyline in dashes, in a pattern of its own that no theme changes.
    PolylineInDashes,
    /// The crosshair's two lines across the whole chart.
    CrosshairLines,
    /// The same two lines in dashes.
    CrosshairLinesInDashes,
    /// 2,000 rectangle outlines, as candle borders.
    StrokeRects,
    /// 100 text runs, as axis labels and a legend.
    Text,
}

impl Kind {
    /// Every kind.
    pub const ALL: [Self; 9] = [
        Self::FillRects,
        Self::FillTriangles,
        Self::Segments,
        Self::Polyline,
        Self::PolylineInDashes,
        Self::CrosshairLines,
        Self::CrosshairLinesInDashes,
        Self::StrokeRects,
        Self::Text,
    ];

    /// The kind's name in benchmark ids.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::FillRects => "fill_rects",
            Self::FillTriangles => "fill_triangles",
            Self::Segments => "segments",
            Self::Polyline => "polyline",
            Self::PolylineInDashes => "polyline_in_dashes",
            Self::CrosshairLines => "crosshair_lines",
            Self::CrosshairLinesInDashes => "crosshair_lines_in_dashes",
            Self::StrokeRects => "stroke_rects",
            Self::Text => "text",
        }
    }

    /// The kind's draw list.
    #[must_use]
    pub fn commands(self) -> Vec<Command> {
        let command = match self {
            Self::FillRects => Command::FillRects {
                color: ColorToken::CandleUpBody.into(),
                rects: columns(2_000).map(body).collect(),
            },
            Self::FillTriangles => Command::FillTriangles {
                color: ColorToken::Up.into(),
                triangles: columns(2_000)
                    .map(|x| {
                        let y = wave(x);
                        [
                            Point::new(x, y),
                            Point::new(x - 3.0, y + 6.0),
                            Point::new(x + 3.0, y + 6.0),
                        ]
                    })
                    .collect(),
            },
            Self::Segments => Command::Segments {
                stroke: stroke(Dash::SOLID),
                segments: columns(4_000)
                    .map(|x| [Point::new(x, wave(x) - 20.0), Point::new(x, wave(x) + 20.0)])
                    .collect(),
            },
            Self::Polyline => polyline(Dash::SOLID),
            Self::PolylineInDashes => polyline(dashes()),
            Self::CrosshairLines => crosshair_lines(Dash::SOLID),
            Self::CrosshairLinesInDashes => crosshair_lines(dashes()),
            Self::StrokeRects => Command::StrokeRects {
                stroke: stroke(Dash::SOLID),
                rects: columns(2_000).map(body).collect(),
            },
            Self::Text => {
                return columns(100)
                    .map(|x| Command::Text {
                        origin: Point::new(x, wave(x)),
                        content: format!("{:.2}", 100.0 + f64::from(x) / 7.0),
                        size: LengthToken::TextXs.into(),
                        color: ColorToken::AxisText.into(),
                        font: FontToken::Ui.into(),
                        weight: WeightToken::Text.into(),
                    })
                    .collect();
            }
        };
        vec![command]
    }
}

/// The wgpu frontend's work on one kind of command: the triangles and the vertex bytes.
#[derive(Debug)]
pub struct WgpuMesh {
    commands: Vec<Command>,
    theme: Theme,
    tessellator: Tessellator,
}

impl WgpuMesh {
    /// The draw list of `kind`, and a tessellator whose atlas already holds its glyphs, as after
    /// the first frame.
    ///
    /// # Errors
    ///
    /// If the frontend's font doesn't load.
    pub fn new(kind: Kind) -> Result<Self, Error> {
        let mut mesh = Self {
            commands: kind.commands(),
            theme: Theme::new(Mode::Dark),
            tessellator: Tessellator::new().map_err(|error| Error::context("frontend", error))?,
        };
        mesh.run();
        Ok(mesh)
    }

    /// Builds the vertex bytes. Returns how many there are.
    pub fn run(&mut self) -> usize {
        let window = CHART_SIZE;
        self.tessellator
            .vertex_bytes(&self.theme, &self.commands, window.width, window.height)
            .len()
    }
}

/// The Canvas2D frontend's work on one kind of command: its calls, written down by a
/// `Recorder` as the browser's context would take them.
#[derive(Debug)]
pub struct CanvasPaint {
    commands: Vec<Command>,
    theme: Theme,
    recorder: Recorder,
}

impl CanvasPaint {
    /// The draw list of `kind`.
    #[must_use]
    pub fn new(kind: Kind) -> Self {
        Self {
            commands: kind.commands(),
            theme: Theme::new(Mode::Dark),
            recorder: Recorder::default(),
        }
    }

    /// Maps the draw list to calls. Returns how many there were.
    pub fn run(&mut self) -> usize {
        self.recorder.calls.clear();
        let surface = Surface {
            width: f64::from(CHART_SIZE.width),
            height: f64::from(CHART_SIZE.height),
            ratio: 1.0,
        };
        achart_frontend_canvas::draw(&self.commands, &self.theme, surface, &mut self.recorder);
        self.recorder.calls.len()
    }
}

/// `count` x positions spread over the plot's 2,000 pixels.
fn columns(count: u16) -> impl Iterator<Item = f32> {
    let step = 2_000.0 / f32::from(count);
    (0..count).map(move |column| 4.0 + f32::from(column) * step)
}

/// A height that moves up and down along the plot, so shapes don't line up.
fn wave(x: f32) -> f32 {
    500.0 + ((x * 7.0) % 400.0) - 200.0
}

/// A candle body around [`wave`] at `x`.
fn body(x: f32) -> Rect {
    Rect {
        x: x - 0.35,
        y: wave(x) - 8.0,
        width: 0.7,
        height: 16.0,
    }
}

fn polyline(dash: Dash) -> Command {
    Command::Polyline {
        stroke: stroke(dash),
        points: columns(8_000).map(|x| Point::new(x, wave(x))).collect(),
    }
}

/// A line down the chart and one across it, as the crosshair in its middle.
fn crosshair_lines(dash: Dash) -> Command {
    // The chart is a few thousand pixels at most, which an `f32` counts exactly.
    #[expect(clippy::cast_precision_loss, reason = "a chart's size fits an f32")]
    let (width, height) = (CHART_SIZE.width as f32, CHART_SIZE.height as f32);
    let (x, y) = (width / 2.0, height / 2.0);
    Command::Segments {
        stroke: Stroke {
            color: ColorToken::Crosshair.into(),
            width: LengthToken::ThinLineWidth.into(),
            dash,
        },
        segments: vec![
            [Point::new(x, 0.0), Point::new(x, height)],
            [Point::new(0.0, y), Point::new(width, y)],
        ],
    }
}

/// Dashes of 4 line widths, 4 apart.
fn dashes() -> Dash {
    DashPattern::new(&[4.0, 4.0]).map_or(Dash::SOLID, Dash::Pattern)
}

fn stroke(dash: Dash) -> Stroke {
    Stroke {
        color: Paint::Token(ColorToken::Line),
        width: LengthToken::LineWidth.into(),
        dash,
    }
}
