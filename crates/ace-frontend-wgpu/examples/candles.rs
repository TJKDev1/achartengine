//! Candles from a random walk with a 20-bar moving average, drawn in a window.
//!
//! Run it with `cargo run -p ace-frontend-wgpu --example candles`. The graph runs once at the
//! start. Each frame builds the draw list for the window's size and hands it to the renderer.

use std::error::Error;
use std::sync::Arc;

use ace_core::{ColumnValues, Dataset, Graph, LinearScale, Recomputed, Span, TimeScale, Timestamp};
use ace_draw::{Color, Command, Stroke};
use ace_frontend_wgpu::WindowRenderer;
use ace_indicators::Sma;
use ace_series::{CandleStyle, candles, line};
use ace_sources::RandomWalk;
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

/// How many bars the walk makes, one a minute.
const BARS: i64 = 240;
const MINUTE: i64 = 60_000_000_000;
const BACKGROUND: Color = Color::rgb(19, 23, 34);
const AVERAGE: Stroke = Stroke {
    color: Color::rgb(41, 98, 255),
    width: 2.0,
};
/// Pixels left free around the chart.
const MARGIN: f64 = 24.0;

type Failure = Box<dyn Error>;

fn main() -> Result<(), Failure> {
    let mut app = App {
        chart: Chart::simulate()?,
        open: None,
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
        let mut graph = Graph::with_seed(7);
        let walk = RandomWalk::new(100.0, 0.01).ok_or("invalid walk")?;
        let walk = graph.add_node(Box::new(walk));
        let sma = Sma::new("close", 20).ok_or("invalid average")?;
        let sma = graph.add_node(Box::new(Recomputed::new(sma)));
        graph.connect(walk.output(0), sma.input(0))?;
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

    /// The draw list for a window of `size`: every bar fits across, and every price from top
    /// to bottom. A window too small for the margins gets an empty list.
    fn draw_list(&self, size: PhysicalSize<u32>) -> Result<Vec<Command>, Failure> {
        let (width, height) = (f64::from(size.width), f64::from(size.height));
        let Some(ColumnValues::Timestamp(times)) = self.bars.key().map(|key| &key.values) else {
            return Err("the bars aren't keyed by time".into());
        };
        let (Some(first), Some(last)) = (times.first(), times.last()) else {
            return Ok(Vec::new());
        };
        if width <= 2.0 * MARGIN || height <= 2.0 * MARGIN {
            return Ok(Vec::new());
        }
        // Half a bar of room at each end, so the outer candles aren't cut in half.
        let x = TimeScale::new(
            Timestamp(first.0 - MINUTE / 2),
            Timestamp(last.0 + MINUTE / 2),
            Span::new(MARGIN, width - MARGIN),
        )?;
        let y = LinearScale::new(self.prices()?, Span::new(height - MARGIN, MARGIN))?;
        let mut commands = candles(&self.bars, &x, &y, CandleStyle::default())?;
        commands.extend(line(&self.average, "sma", &x, &y, AVERAGE)?);
        Ok(commands)
    }

    /// The lowest low to the highest high.
    fn prices(&self) -> Result<Span, Failure> {
        let low = self
            .column("low")?
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min);
        let high = self
            .column("high")?
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        Ok(Span::new(low, high))
    }

    fn column(&self, name: &str) -> Result<&[f64], Failure> {
        let Some(ColumnValues::F64(values)) = self.bars.column(name).map(|column| &column.values)
        else {
            return Err(format!("the bars have no {name} column").into());
        };
        Ok(values)
    }
}

struct App {
    chart: Chart,
    open: Option<(Arc<Window>, WindowRenderer)>,
    failure: Option<Failure>,
}

impl App {
    fn open(event_loop: &ActiveEventLoop) -> Result<(Arc<Window>, WindowRenderer), Failure> {
        let attributes = Window::default_attributes().with_title("AChartEngine candles");
        let window = Arc::new(event_loop.create_window(attributes)?);
        let size = window.inner_size();
        let renderer = WindowRenderer::new(Arc::clone(&window), size.width, size.height)?;
        Ok((window, renderer))
    }

    fn redraw(&mut self) -> Result<(), Failure> {
        if let Some((window, renderer)) = &mut self.open {
            let commands = self.chart.draw_list(window.inner_size())?;
            renderer.draw(BACKGROUND, &commands)?;
        }
        Ok(())
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, failure: Failure) {
        self.failure = Some(failure);
        event_loop.exit();
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.open.is_some() {
            return;
        }
        match Self::open(event_loop) {
            Ok(open) => self.open = Some(open),
            Err(failure) => self.fail(event_loop, failure),
        }
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "the example handles three of winit's events and ignores the rest"
    )]
    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some((window, renderer)) = &mut self.open {
                    renderer.resize(size.width, size.height);
                    window.request_redraw();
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
