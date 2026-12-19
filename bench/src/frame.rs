//! Frames of the standard chart: a pan or zoom, a crosshair move, and a crosshair move over a
//! 2 by 2 layout of linked charts (ADR 0070).
//!
//! A frame runs as the host runs one, from the input event to the frame handed to the wgpu
//! frontend: [`SeriesInstances::before_frame`](achart_chart::SeriesInstances::before_frame)
//! readies the series, [`ChartView::input`] moves the viewport or the pointer, and
//! [`ChartView::draw`] fits each axis, draws the series that changed and the rest from their
//! last lists, and adds the axes, the legends and the crosshair. The frontend's work on the
//! draw list follows. With [`Output::Gpu`] the frontend draws into a texture on the GPU and the
//! frame stops at `Queue::submit`, as criterion times it on the Mac. With [`Output::Cpu`] it
//! stops at the frontend's triangles and vertex bytes, which is what Valgrind counts, since it
//! has no GPU.
//!
//! A crosshair move calls no series (ADR 0065): every series draws from its last list.

use achart_chart::{ChartView, Inspected, Size};
use achart_core::ChartId;
use achart_draw::Command;
use achart_draw::Point;
use achart_draw::input::{
    Button, Input, Modifiers, PointerAction, PointerEvent, WheelDelta, WheelEvent,
};
use achart_draw::text::Measure;
use achart_draw::theme::{Mode, Theme};
use achart_frontend_wgpu::{Tessellator, TextureRenderer};
use achart_view::{Area, Chart, Span};

use crate::Error;
use crate::chart::StandardChart;
use crate::standard::Build;

/// One chart's window, in pixels: a plot about 2,000 by 1,000 pixels at a scale factor of 1,
/// with the chart's axes and legends around it (ADR 0070).
pub const CHART_SIZE: Size = Size::new(2_064, 1_048);
/// The window of the 2 by 2 layout.
const LAYOUT_SIZE: Size = Size::new(2 * CHART_SIZE.width, 2 * CHART_SIZE.height);
/// How far a pan frame drags the view, and a crosshair move moves the pointer, in pixels.
const MOVE_PIXELS: f32 = 10.0;

/// A frame's input: a drag that pans, or a turn of the wheel that zooms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    /// Drags the view 10 pixels, to the left and back in turn, so the rows in view stay the
    /// same.
    Pan,
    /// Turns the wheel one notch in, then one out, in the middle of the chart.
    Zoom,
}

impl Gesture {
    /// The gesture's name in benchmark ids.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Pan => "pan",
            Self::Zoom => "zoom",
        }
    }
}

/// Where a frame stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// At the wgpu frontend's triangles and vertex bytes, on the CPU.
    Cpu,
    /// At `Queue::submit`, after the frontend drew into a texture on the GPU.
    Gpu,
}

/// The wgpu frontend a frame is handed to.
#[derive(Debug)]
pub enum Frontend {
    /// Its CPU side alone.
    Cpu(Tessellator),
    /// A texture renderer on the GPU.
    Gpu(TextureRenderer),
}

impl Frontend {
    /// A frontend for `output`, drawing a window of size `window`.
    ///
    /// # Errors
    ///
    /// If the font doesn't load, or with [`Output::Gpu`] the GPU doesn't open.
    pub fn new(output: Output, window: Size) -> Result<Self, Error> {
        let failed = |error| Error::context("frontend", error);
        Ok(match output {
            Output::Cpu => Self::Cpu(Tessellator::new().map_err(failed)?),
            Output::Gpu => {
                Self::Gpu(TextureRenderer::new(window.width, window.height).map_err(failed)?)
            }
        })
    }

    /// Hands `commands` to the frontend for a window of size `window`, in `theme`. Returns the
    /// number of vertex bytes the CPU side made, or with the GPU the number of commands drawn.
    ///
    /// # Errors
    ///
    /// If the GPU can't draw the list.
    pub fn hand_over(
        &mut self,
        theme: &Theme,
        commands: &[Command],
        window: Size,
    ) -> Result<usize, Error> {
        match self {
            Self::Cpu(tessellator) => Ok(tessellator
                .vertex_bytes(theme, commands, window.width, window.height)
                .len()),
            Self::Gpu(renderer) => renderer
                .draw(theme, commands)
                .map(|()| commands.len())
                .map_err(|error| Error::context("drawing", error)),
        }
    }
}

/// One chart on screen: the view, the layout's state of the chart, and its area of the window.
#[derive(Debug)]
pub struct Shown {
    view: ChartView,
    /// The graph's chart the view shows.
    id: ChartId,
    chart: Chart,
    area: Area,
}

impl Shown {
    /// A view of `standard`'s chart number `index`, in `area`, snapped to the candles.
    ///
    /// # Errors
    ///
    /// If `standard` has no such chart.
    pub fn new(standard: &StandardChart, index: usize, area: Area) -> Result<Self, Error> {
        let id = *standard
            .charts
            .get(index)
            .ok_or_else(|| Error::new("no such chart"))?;
        let mut view = ChartView::new();
        view.snap_to(Some(standard.candles));
        Ok(Self {
            view,
            id,
            chart: StandardChart::layout_chart()?,
            area,
        })
    }

    /// A view of `standard`'s first chart filling a window of [`CHART_SIZE`].
    ///
    /// # Errors
    ///
    /// If `standard` has no chart.
    pub fn whole(standard: &StandardChart) -> Result<Self, Error> {
        Self::new(standard, 0, CHART_SIZE.area())
    }

    /// Hands `input` to the view.
    fn input(&mut self, standard: &StandardChart, input: &Input) -> Result<(), Error> {
        self.view
            .input_in(
                &standard.graph.graph,
                (self.id, &mut self.chart),
                input,
                self.area,
            )
            .map(|_changed| ())
            .map_err(|error| Error::context("input", error))
    }

    /// The view's draw list.
    ///
    /// # Errors
    ///
    /// If the chart can't be drawn.
    pub fn draw(&mut self, standard: &mut StandardChart) -> Result<Vec<Command>, Error> {
        self.view
            .draw_in(
                &standard.graph.graph,
                &mut standard.series,
                (self.id, &self.chart),
                self.area,
            )
            .map_err(|error| Error::context("drawing the chart", error))
    }

    /// What drew `point` of the view's chart, drawn with `theme` and `measure`
    /// ([`ChartView::inspect`]).
    ///
    /// # Errors
    ///
    /// If the chart can't be drawn.
    pub fn inspect(
        &mut self,
        standard: &mut StandardChart,
        point: Point,
        (theme, measure): (&Theme, &dyn Measure),
    ) -> Result<Option<Inspected>, Error> {
        self.view
            .inspect(
                (&standard.graph.graph, &mut standard.series),
                (self.id, &self.chart),
                (self.area, point),
                (theme, measure),
            )
            .map_err(|error| Error::context("inspecting the chart", error))
    }

    /// The view's draw list, its labels measured with `measure` in `theme`.
    ///
    /// # Errors
    ///
    /// If the chart can't be drawn.
    pub fn draw_measured(
        &mut self,
        standard: &mut StandardChart,
        (theme, measure): (&Theme, &dyn Measure),
    ) -> Result<Vec<Command>, Error> {
        self.view
            .draw_in_measured(
                (&standard.graph.graph, &mut standard.series),
                (self.id, &self.chart),
                self.area,
                (theme, measure),
            )
            .map_err(|error| Error::context("drawing the chart", error))
    }

    /// The middle of the view's area.
    pub(crate) fn middle(&self) -> Point {
        Point::new(
            to_f32(f64::midpoint(self.area.x.min(), self.area.x.max())),
            to_f32(f64::midpoint(self.area.y.min(), self.area.y.max())),
        )
    }
}

/// A pan or zoom frame of the standard chart.
#[derive(Debug)]
pub struct Frame {
    standard: StandardChart,
    shown: Shown,
    gesture: Gesture,
    /// Whether the next frame pans left or zooms in.
    forward: bool,
    theme: Theme,
    frontend: Frontend,
}

impl Frame {
    /// The standard chart of `rows` bars in `build`, every bar in view, ready for `gesture`, its
    /// frames handed to `output`. The pointer rests in the middle of the chart, pressed for a
    /// pan, and two frames are drawn, one each way, so every series has drawn, the glyph atlas
    /// holds the labels' glyphs, and the view is back where it started.
    ///
    /// # Errors
    ///
    /// If the chart can't be built or drawn.
    pub fn new(build: Build, rows: usize, gesture: Gesture, output: Output) -> Result<Self, Error> {
        let standard = StandardChart::new(build, rows, 1)?;
        let shown = Shown::whole(&standard)?;
        let mut frame = Self {
            standard,
            shown,
            gesture,
            forward: true,
            theme: Theme::new(Mode::Dark),
            frontend: Frontend::new(output, CHART_SIZE)?,
        };
        let middle = frame.shown.middle();
        frame
            .shown
            .input(&frame.standard, &pointer(PointerAction::Moved, middle))?;
        if gesture == Gesture::Pan {
            let press = pointer(PointerAction::Pressed(Button::Primary), middle);
            frame.shown.input(&frame.standard, &press)?;
        }
        frame.run()?;
        frame.run()?;
        Ok(frame)
    }

    /// One frame: the gesture, the draw list and the frontend's work on it. Returns what
    /// [`Frontend::hand_over`] does.
    ///
    /// # Errors
    ///
    /// If the chart can't act on the input or draw.
    pub fn run(&mut self) -> Result<usize, Error> {
        let commands = self.draw()?;
        self.hand_over(&commands)
    }

    /// Hands `commands` to the frontend, as [`run`](Self::run) does, and returns what
    /// [`Frontend::hand_over`] does.
    ///
    /// # Errors
    ///
    /// If the GPU can't draw the list.
    pub fn hand_over(&mut self, commands: &[Command]) -> Result<usize, Error> {
        self.frontend.hand_over(&self.theme, commands, CHART_SIZE)
    }

    /// The gesture and the draw list [`run`](Self::run) hands to the frontend.
    ///
    /// # Errors
    ///
    /// If the chart can't act on the input or draw.
    pub fn draw(&mut self) -> Result<Vec<Command>, Error> {
        self.standard.before_frame();
        let middle = self.shown.middle();
        let input = match self.gesture {
            Gesture::Pan => pointer(PointerAction::Moved, moved(middle, self.forward)),
            Gesture::Zoom => wheel(if self.forward { 1.0 } else { -1.0 }, middle),
        };
        self.forward = !self.forward;
        self.shown.input(&self.standard, &input)?;
        self.shown.draw(&mut self.standard)
    }
}

/// A crosshair move over the standard chart, which redraws the crosshair and the legends over
/// what the series drew last.
#[derive(Debug)]
pub struct CrosshairMove {
    standard: StandardChart,
    shown: Shown,
    forward: bool,
    theme: Theme,
    frontend: Frontend,
}

impl CrosshairMove {
    /// The standard chart of `rows` bars in the native build, every bar in view, its frames
    /// handed to `output`. The crosshair moves twice first, one way and back.
    ///
    /// # Errors
    ///
    /// If the chart can't be built or drawn.
    pub fn new(rows: usize, output: Output) -> Result<Self, Error> {
        let standard = StandardChart::new(Build::Native, rows, 1)?;
        let shown = Shown::whole(&standard)?;
        let mut moves = Self {
            standard,
            shown,
            forward: true,
            theme: Theme::new(Mode::Dark),
            frontend: Frontend::new(output, CHART_SIZE)?,
        };
        moves.run()?;
        moves.run()?;
        Ok(moves)
    }

    /// Moves the pointer 10 pixels, to the left and back in turn, and draws the frame. Returns
    /// what [`Frontend::hand_over`] does.
    ///
    /// # Errors
    ///
    /// If the chart can't act on the input or draw.
    pub fn run(&mut self) -> Result<usize, Error> {
        let commands = self.draw()?;
        self.hand_over(&commands)
    }

    /// Hands `commands` to the frontend, as [`run`](Self::run) does, and returns what
    /// [`Frontend::hand_over`] does.
    ///
    /// # Errors
    ///
    /// If the GPU can't draw the list.
    pub fn hand_over(&mut self, commands: &[Command]) -> Result<usize, Error> {
        self.frontend.hand_over(&self.theme, commands, CHART_SIZE)
    }

    /// The move and the draw list [`run`](Self::run) hands to the frontend.
    ///
    /// # Errors
    ///
    /// If the chart can't act on the input or draw.
    pub fn draw(&mut self) -> Result<Vec<Command>, Error> {
        self.standard.before_frame();
        let to = moved(self.shown.middle(), self.forward);
        self.forward = !self.forward;
        self.shown
            .input(&self.standard, &pointer(PointerAction::Moved, to))?;
        self.shown.draw(&mut self.standard)
    }
}

/// A crosshair move over one chart of a 2 by 2 layout of standard charts in one link group, so
/// the other three follow it (ADR 0051).
#[derive(Debug)]
pub struct LinkedCrosshairMove {
    standard: StandardChart,
    shown: Vec<Shown>,
    forward: bool,
    theme: Theme,
    frontend: Frontend,
}

impl LinkedCrosshairMove {
    /// Four charts of the standard chart's `rows` bars, with the pointer over the first, their
    /// frames handed to `output`. The four show the same graph, which leaves their work the
    /// same as with four symbols. The crosshair moves twice first, one way and back.
    ///
    /// # Errors
    ///
    /// If the charts can't be built or drawn.
    pub fn new(rows: usize, output: Output) -> Result<Self, Error> {
        let standard = StandardChart::new(Build::Native, rows, 4)?;
        let (width, height) = (f64::from(CHART_SIZE.width), f64::from(CHART_SIZE.height));
        let shown = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
            .into_iter()
            .enumerate()
            .map(|(index, (column, row))| {
                let (x, y) = (column * width, row * height);
                let area = Area {
                    x: Span::new(x, x + width),
                    y: Span::new(y, y + height),
                };
                Shown::new(&standard, index, area)
            })
            .collect::<Result<_, _>>()?;
        let mut moves = Self {
            standard,
            shown,
            forward: true,
            theme: Theme::new(Mode::Dark),
            frontend: Frontend::new(output, LAYOUT_SIZE)?,
        };
        moves.run()?;
        moves.run()?;
        Ok(moves)
    }

    /// Moves the pointer over the first chart, has the others follow its crosshair, and draws
    /// every chart. Returns what [`Frontend::hand_over`] does.
    ///
    /// # Errors
    ///
    /// If a chart can't act on the input or draw.
    pub fn run(&mut self) -> Result<usize, Error> {
        let commands = self.draw()?;
        self.hand_over(&commands)
    }

    /// Hands `commands` to the frontend, as [`run`](Self::run) does, and returns what
    /// [`Frontend::hand_over`] does.
    ///
    /// # Errors
    ///
    /// If the GPU can't draw the list.
    pub fn hand_over(&mut self, commands: &[Command]) -> Result<usize, Error> {
        self.frontend.hand_over(&self.theme, commands, LAYOUT_SIZE)
    }

    /// The move and the four charts' draw list [`run`](Self::run) hands to the frontend.
    ///
    /// # Errors
    ///
    /// If a chart can't act on the input or draw.
    pub fn draw(&mut self) -> Result<Vec<Command>, Error> {
        self.standard.before_frame();
        let Some((first, others)) = self.shown.split_first_mut() else {
            return Err(Error::new("no charts"));
        };
        let to = moved(first.middle(), self.forward);
        self.forward = !self.forward;
        first.input(&self.standard, &pointer(PointerAction::Moved, to))?;
        let time = first
            .view
            .crosshair_time(
                &self.standard.graph.graph,
                (first.id, &first.chart),
                first.area,
            )
            .map_err(|error| Error::context("crosshair", error))?;
        for other in others {
            other.view.follow(time);
        }
        let mut commands = Vec::new();
        for shown in &mut self.shown {
            commands.extend(shown.draw(&mut self.standard)?);
        }
        Ok(commands)
    }
}

/// The pointer `action` at `point`.
fn pointer(action: PointerAction, point: Point) -> Input {
    Input::Pointer(PointerEvent {
        action,
        point,
        modifiers: Modifiers::default(),
    })
}

/// The wheel turning `notches` at `point`, away from the user for a positive number, which
/// zooms in.
fn wheel(notches: f32, point: Point) -> Input {
    Input::Wheel(WheelEvent {
        point,
        delta: WheelDelta::Lines { x: 0.0, y: notches },
        modifiers: Modifiers::default(),
    })
}

/// `middle` moved 10 pixels to the left, or `middle` itself, for a pointer that moves one way
/// and back in turn.
fn moved(middle: Point, left: bool) -> Point {
    if left {
        Point::new(middle.x - MOVE_PIXELS, middle.y)
    } else {
        middle
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "pixel positions fit an f32 to well under a pixel"
)]
fn to_f32(value: f64) -> f32 {
    value as f32
}
