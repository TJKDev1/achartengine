//! Candles from a random walk with a 20-bar moving average, drawn in a window.
//!
//! Run it with `cargo run -p achart-frontend-wgpu --example candles`. The graph runs once at the
//! start. Each frame builds the draw list for the window's size and hands it to the renderer.
//! Moving the pointer over a bar hit-tests it and shows its close in the window's title.

use std::error::Error;
use std::sync::Arc;

use achart_core::NodeDescription;
use achart_core::{ColumnValues, Dataset, Graph, Recomputed, Timestamp};
use achart_draw::input::{Input, PointerAction, PointerEvent};
use achart_draw::theme::{ColorToken, LengthToken, Theme};
use achart_draw::{Command, Length, Paint, Point, Rect, Stroke};
use achart_frontend_wgpu::{InputTranslator, WindowRenderer};
use achart_indicators::Sma;
use achart_market_series::{CandleStyle, candles};
use achart_series::line;
use achart_sources::RandomWalk;
use achart_view::{
    HitShape, LinearScale, SeriesId, Shape, Span, Target, TimeScale, Viewport, hit_test,
};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

/// A description for a node the example builds itself. Nothing builds it again from this.
fn describe(kind: &str) -> NodeDescription {
    NodeDescription {
        kind: kind.to_owned(),
        settings: Vec::new(),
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

type Failure = Box<dyn Error>;

fn main() -> Result<(), Failure> {
    let mut app = App {
        chart: Chart::simulate()?,
        shown: None,
        failure: None,
    };
    EventLoop::new()?.run_app(&mut app)?;
    app.failure.map_or(Ok(()), Err)
}

/// The bars and their moving average.
struct Chart {
    bars: Dataset,
    average: Dataset,
}

impl Chart {
    /// Runs a random walk into a moving average for [`BARS`] steps.
    fn simulate() -> Result<Self, Failure> {
        // Any seed works. A fixed one draws the same chart on every run.
        let mut graph = Graph::with_seed(7);
        // Starts at 100, and each close is up to 1% away from the one before.
        let walk = RandomWalk::new(100.0, 0.01).ok_or("invalid walk")?;
        let walk = graph.add_node(Box::new(walk), describe("walk"));
        let sma = Sma::new("close", AVERAGE_BARS).ok_or("invalid average")?;
        let sma = graph.add_node(Box::new(Recomputed::new(sma)), describe("sma"));
        graph.connect(walk.output(0), sma.input(0))?;
        // Each wake has the walk make one bar, at the time of the step that follows.
        for minute in 1..=BARS {
            graph.wake(walk);
            graph
                .step(Timestamp(minute * MINUTE))
                .map_err(|errors| format!("the graph failed: {errors:?}"))?;
        }
        let output = |port| graph.output(port).cloned().ok_or("no output");
        Ok(Self {
            bars: output(walk.output(0))?,
            average: output(sma.output(0))?,
        })
    }

    /// The draw list for a window of `size`. A window too small for the margins gets an empty
    /// list.
    fn draw_list(&self, size: PhysicalSize<u32>) -> Result<Vec<Command>, Failure> {
        let Some((x, y)) = self.scales(size)? else {
            return Ok(Vec::new());
        };
        let mut commands = candles(&self.bars, &x, &y, CandleStyle::default())?;
        commands.extend(line(&self.average, "sma", &x, &y, AVERAGE_STROKE)?);
        commands.push(self.title()?);
        Ok(commands)
    }

    /// The close of the bar whose range from low to high is within [`HIT_TOLERANCE`] pixels of
    /// `point`, in a window of `size`.
    fn close_at(&self, size: PhysicalSize<u32>, point: Point) -> Result<Option<f64>, Failure> {
        let Some((x, y)) = self.scales(size)? else {
            return Ok(None);
        };
        let (times, highs, lows) = (self.times()?, self.column("high")?, self.column("low")?);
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
            Some(Target::Drawing(_) | Target::Handle { .. }) | None => return Ok(None),
        };
        Ok(self.column("close")?.get(row).copied())
    }

    /// The scales for a window of `size`: a viewport that shows every bar, with the prices
    /// fitted from top to bottom. `None` when the window is too small for the margins.
    fn scales(&self, size: PhysicalSize<u32>) -> Result<Option<(TimeScale, LinearScale)>, Failure> {
        let (width, height) = (f64::from(size.width), f64::from(size.height));
        if width <= 2.0 * MARGIN || height <= 2.0 * MARGIN {
            return Ok(None);
        }
        let times = self.times()?;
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

    /// The bars' times.
    fn times(&self) -> Result<&[Timestamp], Failure> {
        let Some(ColumnValues::Timestamp(times)) = self.bars.key().map(|key| &key.values) else {
            return Err("the bars aren't keyed by time".into());
        };
        Ok(times)
    }

    /// The name of the chart and the last close, in the top margin above the first bar.
    fn title(&self) -> Result<Command, Failure> {
        let close = self.column("close")?.last().ok_or("no bars")?;
        Ok(Command::Text {
            origin: Point::new(24.0, 17.0),
            content: format!("Random walk, SMA {AVERAGE_BARS}    close {close:.2}"),
            size: TITLE_SIZE,
            color: TITLE_COLOR,
        })
    }

    /// The bars' `f64` column called `name`.
    fn column(&self, name: &str) -> Result<&[f64], Failure> {
        let Some(ColumnValues::F64(values)) = self.bars.column(name).map(|column| &column.values)
        else {
            return Err(format!("the bars have no {name} column").into());
        };
        Ok(values)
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

/// A window and the renderer drawing into it.
struct Shown {
    window: Arc<Window>,
    renderer: WindowRenderer,
    input: InputTranslator,
}

struct App {
    chart: Chart,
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
        let renderer = WindowRenderer::new(Arc::clone(&window), size.width, size.height)?;
        Ok(Shown {
            window,
            renderer,
            input: InputTranslator::new(),
        })
    }

    fn redraw(&mut self) -> Result<(), Failure> {
        if let Some(shown) = &mut self.shown {
            let commands = self.chart.draw_list(shown.window.inner_size())?;
            shown.renderer.draw(&Theme::default(), &commands)?;
        }
        Ok(())
    }

    /// Shows the close of the bar under the pointer in the window's title, or the plain title
    /// once the pointer has left the window (`point` is `None`).
    fn pointer_moved(&mut self, point: Option<Point>) -> Result<(), Failure> {
        let Some(shown) = &self.shown else {
            return Ok(());
        };
        let close = match point {
            Some(point) => self.chart.close_at(shown.window.inner_size(), point)?,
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
        let pointer = match input {
            Some(Input::Pointer(PointerEvent {
                action: PointerAction::Moved,
                point,
                ..
            })) => Some(Some(point)),
            Some(Input::Pointer(PointerEvent {
                action: PointerAction::Left,
                ..
            })) => Some(None),
            _ => None,
        };
        if let Some(point) = pointer
            && let Err(failure) = self.pointer_moved(point)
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
            WindowEvent::RedrawRequested => {
                if let Err(failure) = self.redraw() {
                    self.fail(event_loop, failure);
                }
            }
            _ => {}
        }
    }
}
