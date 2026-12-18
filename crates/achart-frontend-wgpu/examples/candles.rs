//! Candles from a random walk with a 20-bar moving average, drawn in a window, with trendlines.
//!
//! Run it with `cargo run -p achart-frontend-wgpu --example candles`. The graph runs once at the
//! start. Each frame builds the draw list for the window's size and hands it to the renderer.
//! Moving the pointer over a bar hit-tests it and shows its close in the window's title.
//!
//! The chart starts with one trendline, read from a saved state. Press `T`, then drag or click
//! twice to draw another. Drag a line or one of its ends to move it, press Delete to remove the
//! selected one, and Ctrl+Z and Ctrl+Y (or Ctrl+Shift+Z, or Cmd for Ctrl) to undo and redo.

use std::error::Error;
use std::sync::Arc;

use achart_core::{
    ChartId, ChartState, ColumnValues, Dataset, Drawing, DrawingPlacement, Graph, Node, NodeError,
    PaneId, Timestamp,
};
use achart_core::{NodeDescription, NodeFactory, NodeId};
use achart_draw::input::{Input, Key, KeyEvent, KeyState, PointerAction, PointerEvent};
use achart_draw::theme::{ColorToken, FontToken, LengthToken, Theme, WeightToken};
use achart_draw::{Command, Dash, Length, Paint, Point, Rect, Stroke};
use achart_frontend_wgpu::{InputTranslator, WindowRenderer};
use achart_indicators::Sma;
use achart_market_series::{CandleStyle, candles};
use achart_series::line;
use achart_sources::RandomWalk;
use achart_tools::{ChartPoint, Editor, Frame, Plot, Response, Tool, Trendline, TrendlineState};
use achart_view::{
    HitShape, LinearScale, SeriesId, Shape, Span, Target, TimeScale, Viewport, XScale, hit_test,
};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

/// A description for a node the example builds itself. Nothing builds it again from this.
fn describe(kind: &str) -> NodeDescription {
    NodeDescription {
        kind: kind.to_owned(),
        settings: Vec::new(),
        settings_version: 1,
    }
}

/// How many bars the walk makes, one a minute.
const BARS: i64 = 240;
/// One minute in nanoseconds, the unit of a [`Timestamp`].
const MINUTE: i64 = 60_000_000_000;
/// How many bars the moving average spans.
const AVERAGE_BARS: u32 = 20;
const AVERAGE_STROKE: Stroke = Stroke {
    color: Paint::Token(ColorToken::Line),
    width: Length::Token(LengthToken::LineWidth),
    dash: Dash::SOLID,
};
/// Pixels left free around the chart.
const MARGIN: f64 = 24.0;
/// The title above the chart, sized to fit the margin rather than by the theme.
const TITLE_SIZE: Length = Length::Pixels(14.0);
const TITLE_COLOR: Paint = Paint::Token(ColorToken::Text);
/// The window's title when the pointer isn't over a bar.
const TITLE: &str = "AChartEngine candles";
/// How many pixels from a bar the pointer may be and still pick it.
const HIT_TOLERANCE: f64 = 3.0;
/// How many pixels from a trendline or its end a press may be and still grab it.
const DRAWING_TOLERANCE: f64 = 6.0;
/// How many edits the user can undo.
const UNDO_STEPS: usize = 100;

type Failure = Box<dyn Error>;

fn main() -> Result<(), Failure> {
    let mut app = App {
        chart: Chart::simulate()?,
        editor: Editor::new(DRAWING_TOLERANCE),
        trendline: Trendline,
        shown: None,
        failure: None,
    };
    EventLoop::new()?.run_app(&mut app)?;
    app.failure.map_or(Ok(()), Err)
}

/// The graph, with the bars, their moving average and the trendlines.
struct Chart {
    graph: Graph,
    bars: Dataset,
    average: Dataset,
}

impl Chart {
    /// Runs a random walk into a moving average for [`BARS`] steps, and puts back the
    /// trendline [`saved_trendline`] saved.
    fn simulate() -> Result<Self, Failure> {
        // Any seed works. A fixed one draws the same chart on every run.
        let mut graph = Graph::with_seed(7);
        // Starts at 100, and each close is up to 1% away from the one before.
        let walk = RandomWalk::new(100.0, 0.01).ok_or("invalid walk")?;
        let walk = graph.add_node(Box::new(walk), describe("walk"));
        let sma = Sma::new("close", AVERAGE_BARS).ok_or("invalid average")?;
        let sma = graph.add_node(Box::new(sma), describe("sma"));
        graph.connect(walk.output(0), sma.input(0))?;
        // Each wake has the walk make one bar, at the time of the step that follows.
        for minute in 1..=BARS {
            graph.wake(walk);
            graph
                .step(Timestamp(minute * MINUTE))
                .map_err(|errors| format!("the graph failed: {errors:?}"))?;
        }
        let output = |port| graph.output(port).cloned().ok_or("no output");
        let (bars, average) = (output(walk.output(0))?, output(sma.output(0))?);
        // The chart and its one pane, which the drawings are on.
        graph.add_window(achart_core::WindowId(0));
        let chart = ChartState {
            symbol: "walk".to_owned(),
            timeframe: "1m".to_owned(),
            window: achart_core::WindowId(0),
        };
        if graph.add_chart(chart)? != CHART {
            return Err("the chart got another id".into());
        }
        graph.add_drawing(saved_trendline(&bars)?)?;
        // Building the chart isn't something to undo, so the history starts after it: a limit
        // of 0 drops every step so far, and the real limit comes back next.
        graph.set_undo_limit(0);
        graph.set_undo_limit(UNDO_STEPS);
        Ok(Self {
            graph,
            bars,
            average,
        })
    }

    /// The draw list for a window of `size`, with the drawings `editor` draws on top. A
    /// window too small for the margins gets an empty list.
    fn draw_list(
        &self,
        size: LogicalSize<u32>,
        editor: &Editor,
        tools: &[&dyn Tool],
    ) -> Result<Vec<Command>, Failure> {
        let Some((x, y)) = self.scales(size)? else {
            return Ok(Vec::new());
        };
        let on_x = XScale::Time(x);
        let mut commands = candles(&self.bars, &on_x, &y, CandleStyle::default())?;
        commands.extend(line(&self.average, "sma", &on_x, &y, AVERAGE_STROKE)?);
        let frame = frame(x, y);
        commands.extend(editor.draw(&self.graph, tools, &plot(&frame))?.commands);
        commands.push(self.title()?);
        Ok(commands)
    }

    /// The close of the bar whose range from low to high is within [`HIT_TOLERANCE`] pixels of
    /// `point`, in a window of `size`.
    fn close_at(&self, size: LogicalSize<u32>, point: Point) -> Result<Option<f64>, Failure> {
        let Some((x, y)) = self.scales(size)? else {
            return Ok(None);
        };
        let (times, highs, lows) = (
            times(&self.bars)?,
            self.column("high")?,
            self.column("low")?,
        );
        // Bars are a minute apart, so each gets a minute's width.
        let half_bar = (x.pixel_of(Timestamp(MINUTE)) - x.pixel_of(Timestamp(0))) / 2.0;
        let shapes: Vec<HitShape> = times
            .iter()
            .zip(highs.iter().zip(lows))
            .enumerate()
            .map(|(row, (&time, (&high, &low)))| HitShape {
                target: Target::Series {
                    series: SeriesId(0),
                    row,
                },
                shape: Shape::Rect(pixel_rect(
                    x.pixel_of(time) - half_bar,
                    y.pixel_of(high),
                    2.0 * half_bar,
                    y.pixel_of(low) - y.pixel_of(high),
                )),
            })
            .collect();
        let row = match hit_test(&shapes, point, HIT_TOLERANCE).map(|hit| hit.target) {
            Some(Target::Series { row, .. }) => row,
            Some(Target::Drawing(_) | Target::Handle { .. } | Target::Control(_)) | None => {
                return Ok(None);
            }
        };
        Ok(self.column("close")?.get(row).copied())
    }

    /// The scales for a window of `size`: a viewport that shows every bar, with the prices
    /// fitted from top to bottom. `None` when the window is too small for the margins.
    fn scales(&self, size: LogicalSize<u32>) -> Result<Option<(TimeScale, LinearScale)>, Failure> {
        let (width, height) = (f64::from(size.width), f64::from(size.height));
        if width <= 2.0 * MARGIN || height <= 2.0 * MARGIN {
            return Ok(None);
        }
        let times = times(&self.bars)?;
        let (Some(first), Some(last)) = (times.first(), times.last()) else {
            return Ok(None);
        };
        // Half a bar of room at each end, so the outer candles aren't cut in half.
        let viewport = Viewport::new(
            Timestamp(first.0 - MINUTE / 2),
            Timestamp(last.0 + MINUTE / 2),
        )?;
        let x = viewport.x_scale(Span::new(MARGIN, width - MARGIN))?;
        let prices = viewport
            .y_span(times, &[self.column("high")?, self.column("low")?])
            .ok_or("no prices in view")?;
        let y = LinearScale::new(prices, Span::new(height - MARGIN, MARGIN))?;
        Ok(Some((x, y)))
    }

    /// The name of the chart and the last close, in the top margin above the first bar.
    fn title(&self) -> Result<Command, Failure> {
        let close = self.column("close")?.last().ok_or("no bars")?;
        Ok(Command::Text {
            origin: Point::new(24.0, 17.0),
            content: format!("Random walk, SMA {AVERAGE_BARS}    close {close:.2}"),
            size: TITLE_SIZE,
            color: TITLE_COLOR,
            font: FontToken::Ui.into(),
            weight: WeightToken::Text.into(),
        })
    }

    /// The bars' `f64` column called `name`.
    fn column(&self, name: &str) -> Result<&[f64], Failure> {
        column(&self.bars, name)
    }
}

/// A trendline as a workspace would have saved it: from the close of the 20th bar to the close
/// of the 200th.
fn saved_trendline(bars: &Dataset) -> Result<Drawing, Failure> {
    let (times, closes) = (times(bars)?, column(bars, "close")?);
    let point = |row: usize| -> Result<ChartPoint, Failure> {
        Ok(ChartPoint {
            time: *times.get(row).ok_or("too few bars")?,
            value: *closes.get(row).ok_or("too few bars")?,
        })
    };
    let state = TrendlineState {
        start: point(19)?,
        end: point(199)?,
        color: None,
    };
    Ok(Drawing {
        tool: Trendline::KIND.to_owned(),
        state: state.encode(),
        placement: DrawingPlacement {
            chart: CHART,
            pane: PANE,
            axis: None,
        },
    })
}

/// The times of `bars`.
fn times(bars: &Dataset) -> Result<&[Timestamp], Failure> {
    let Some(ColumnValues::Timestamp(times)) = bars.key().map(|key| &key.values) else {
        return Err("the bars aren't keyed by time".into());
    };
    Ok(times)
}

/// The `f64` column of `bars` called `name`.
fn column<'a>(bars: &'a Dataset, name: &str) -> Result<&'a [f64], Failure> {
    let Some(ColumnValues::F64(values)) = bars.column(name).map(|column| &column.values) else {
        return Err(format!("the bars have no {name} column").into());
    };
    Ok(values)
}

/// The example's one chart, which the graph keeps for the drawings.
const CHART: ChartId = ChartId(0);
/// The chart's one pane.
const PANE: PaneId = PaneId(0);

/// The chart's pane with `frame` as its main axis's, the one the drawings are on.
fn plot(frame: &Frame) -> Plot<'_> {
    Plot {
        chart: CHART,
        pane: PANE,
        frame,
        axes: &[],
    }
}

/// The frame drawings are placed in, from the chart's scales.
fn frame(x: TimeScale, y: LinearScale) -> Frame {
    Frame {
        x: x.into(),
        y: y.into(),
    }
}

/// A rectangle from `f64` pixels, which draw commands hold as `f32`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "pixel positions fit an f32 to well under a pixel"
)]
fn pixel_rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect {
        x: x as f32,
        y: y as f32,
        width: width as f32,
        height: height as f32,
    }
}

/// The factory for undo and redo. The history starts after the nodes were added, so an undo
/// only ever puts drawings back, and never builds a node.
struct NoNodes;

impl NodeFactory for NoNodes {
    fn build(
        &mut self,
        _node: NodeId,
        description: &NodeDescription,
    ) -> Result<Box<dyn Node>, NodeError> {
        Err(NodeError {
            message: format!("the example doesn't build {} nodes again", description.kind),
        })
    }
}

/// What a key press asks of the chart, apart from what the editor does with it.
#[derive(Clone, Copy)]
enum ChartCommand {
    /// Arm the trendline tool.
    DrawTrendline,
    /// Take back the latest edit.
    Undo,
    /// Make the latest undone edit again.
    Redo,
}

/// A window and the renderer drawing into it.
struct Shown {
    window: Arc<Window>,
    renderer: WindowRenderer,
    input: InputTranslator,
}

impl Shown {
    fn logical_size(&self) -> LogicalSize<u32> {
        self.window
            .inner_size()
            .to_logical(self.renderer.scale_factor())
    }
}

struct App {
    chart: Chart,
    editor: Editor,
    trendline: Trendline,
    /// The window, once the platform lets the app open one.
    shown: Option<Shown>,
    /// What stopped the app. winit's handlers can't return errors, so the first one is kept
    /// here, the event loop exits, and `main` returns it.
    failure: Option<Failure>,
}

impl App {
    fn open_window(event_loop: &ActiveEventLoop) -> Result<Shown, Failure> {
        let attributes = Window::default_attributes().with_title(TITLE);
        let window = Arc::new(event_loop.create_window(attributes)?);
        let size = window.inner_size();
        let scale_factor = window.scale_factor();
        let mut renderer = WindowRenderer::new(
            event_loop.owned_display_handle(),
            Arc::clone(&window),
            size.width,
            size.height,
        )?;
        renderer.set_scale_factor(scale_factor);
        Ok(Shown {
            window,
            renderer,
            input: InputTranslator::with_scale_factor(scale_factor),
        })
    }

    fn redraw(&mut self) -> Result<(), Failure> {
        if let Some(shown) = &mut self.shown {
            let tools: [&dyn Tool; 1] = [&self.trendline];
            let size = shown.logical_size();
            let commands = self.chart.draw_list(size, &self.editor, &tools)?;
            shown.renderer.draw(&Theme::default(), &commands)?;
        }
        Ok(())
    }

    /// Acts on an input event: a chart command, else the editor's, else the title's.
    fn input(&mut self, input: &Input) -> Result<(), Failure> {
        let Some(size) = self.shown.as_ref().map(Shown::logical_size) else {
            return Ok(());
        };
        let used = match command(input) {
            Some(command) => self.run(command)?,
            None => self.edit(input, size)?,
        };
        if used {
            if let Some(shown) = &self.shown {
                shown.window.request_redraw();
            }
            return Ok(());
        }
        match input {
            Input::Pointer(PointerEvent {
                action: PointerAction::Moved,
                point,
                ..
            }) => self.pointer_moved(Some(*point)),
            Input::Pointer(PointerEvent {
                action: PointerAction::Left,
                ..
            }) => self.pointer_moved(None),
            Input::Pointer(_) | Input::Wheel(_) | Input::Key(_) | Input::Touch(_) => Ok(()),
        }
    }

    /// Passes `input` to the editor, and says whether it used it.
    fn edit(&mut self, input: &Input, size: LogicalSize<u32>) -> Result<bool, Failure> {
        let Some((x, y)) = self.chart.scales(size)? else {
            return Ok(false);
        };
        let tools: [&dyn Tool; 1] = [&self.trendline];
        let response =
            self.editor
                .handle(input, &mut self.chart.graph, &tools, &plot(&frame(x, y)))?;
        Ok(response == Response::Used)
    }

    /// Runs `command`, and says whether it changed anything.
    fn run(&mut self, command: ChartCommand) -> Result<bool, Failure> {
        Ok(match command {
            ChartCommand::DrawTrendline => {
                self.editor.arm(Trendline::KIND);
                false
            }
            ChartCommand::Undo => self.chart.graph.undo(&mut NoNodes)?.is_step(),
            ChartCommand::Redo => self.chart.graph.redo(&mut NoNodes)?.is_step(),
        })
    }

    /// Shows the close of the bar under the pointer in the window's title, or the plain title
    /// once the pointer has left the window (`point` is `None`).
    fn pointer_moved(&mut self, point: Option<Point>) -> Result<(), Failure> {
        let Some(shown) = &self.shown else {
            return Ok(());
        };
        let close = match point {
            Some(point) => self.chart.close_at(shown.logical_size(), point)?,
            None => None,
        };
        let title = match close {
            Some(close) => format!("{TITLE}: close {close:.2}"),
            None => TITLE.to_owned(),
        };
        shown.window.set_title(&title);
        Ok(())
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, failure: Failure) {
        self.failure = Some(failure);
        event_loop.exit();
    }
}

/// The chart command a key press asks for: `T` draws a trendline, Ctrl+Z undoes, and Ctrl+Y or
/// Ctrl+Shift+Z redoes. Cmd works as Ctrl, for macOS.
fn command(input: &Input) -> Option<ChartCommand> {
    let Input::Key(KeyEvent {
        key: Key::Character(text),
        state: KeyState::Pressed,
        modifiers,
        ..
    }) = input
    else {
        return None;
    };
    if modifiers.alt {
        return None;
    }
    let shortcut = modifiers.control || modifiers.meta;
    match (text.to_lowercase().as_str(), shortcut, modifiers.shift) {
        ("t", false, _) => Some(ChartCommand::DrawTrendline),
        ("z", true, false) => Some(ChartCommand::Undo),
        ("z", true, true) | ("y", true, _) => Some(ChartCommand::Redo),
        _ => None,
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.shown.is_some() {
            return;
        }
        match Self::open_window(event_loop) {
            Ok(shown) => self.shown = Some(shown),
            Err(failure) => self.fail(event_loop, failure),
        }
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "the example handles three of winit's window events and ignores the rest; input goes through the translator"
    )]
    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let input = self
            .shown
            .as_mut()
            .and_then(|shown| shown.input.translate(&event));
        if let Some(input) = input
            && let Err(failure) = self.input(&input)
        {
            self.fail(event_loop, failure);
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(shown) = &mut self.shown {
                    shown.renderer.resize(size.width, size.height);
                    shown.window.request_redraw();
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Some(shown) = &mut self.shown {
                    shown.renderer.set_scale_factor(scale_factor);
                    shown.input.set_scale_factor(scale_factor);
                    shown.window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                if let Err(failure) = self.redraw() {
                    self.fail(event_loop, failure);
                }
            }
            _ => {}
        }
    }
}
