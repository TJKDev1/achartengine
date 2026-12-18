//! Candles from a random walk with their volume profile along the right edge, drawn in a window.
//!
//! Run it with `cargo run -p achart-frontend-wgpu --example volume_profile`. The graph runs once
//! at the start. Each frame builds the draw list for the window's size and hands it to the
//! renderer.

use std::error::Error;
use std::sync::Arc;

use achart_core::NodeDescription;
use achart_core::{ColumnValues, Dataset, Graph, Timestamp};
use achart_draw::theme::{ColorToken, FontToken, Theme, WeightToken};
use achart_draw::{Command, Length, Paint, Point};
use achart_frontend_wgpu::WindowRenderer;
use achart_market_series::{CandleStyle, ProfileStyle, candles, volume_profile};
use achart_sources::RandomWalk;
use achart_transforms::VolumeProfile;
use achart_view::{LinearScale, Span, TimeScale, XScale};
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
/// The height of a profile row, in price.
const ROW_SIZE: f64 = 0.25;
/// How much of the chart's width the longest profile bar takes.
const PROFILE_WIDTH: f64 = 0.3;
/// Pixels left free around the chart.
const MARGIN: f64 = 24.0;
/// Where the title starts, in the top margin and in line with the chart's left edge.
const TITLE_LEFT: f32 = 24.0;
const TITLE_BASELINE: f32 = 17.0;
/// The title above the chart, sized to fit the margin rather than by the theme.
const TITLE_SIZE: Length = Length::Pixels(14.0);
const TITLE_COLOR: Paint = Paint::Token(ColorToken::Text);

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

/// The bars and their volume profile.
struct Chart {
    bars: Dataset,
    profile: Dataset,
}

impl Chart {
    /// Runs a random walk into a volume profile for [`BARS`] steps.
    fn simulate() -> Result<Self, Failure> {
        // Any seed works. A fixed one draws the same chart on every run.
        let mut graph = Graph::with_seed(7);
        // Starts at 100, and each close is up to 1% away from the one before.
        let walk = RandomWalk::new(100.0, 0.01).ok_or("invalid walk")?;
        let walk = graph.add_node(Box::new(walk), describe("walk"));
        let profile = VolumeProfile::new(ROW_SIZE).ok_or("invalid row size")?;
        let profile = graph.add_node(Box::new(profile), describe("profile"));
        graph.connect(walk.output(0), profile.input(0))?;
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
            profile: output(profile.output(0))?,
        })
    }

    /// The draw list for a window of `size`: every bar fits across, every price from top to
    /// bottom, and the profile's longest bar reaches [`PROFILE_WIDTH`] of the way in from the
    /// right. A window too small for the margins, or a profile with no volume, gets an empty
    /// list.
    fn draw_list(&self, size: LogicalSize<u32>) -> Result<Vec<Command>, Failure> {
        let (width, height) = (f64::from(size.width), f64::from(size.height));
        if width <= 2.0 * MARGIN || height <= 2.0 * MARGIN {
            return Ok(Vec::new());
        }
        let Some(ColumnValues::Timestamp(times)) = self.bars.key().map(|key| &key.values) else {
            return Err("the bars aren't keyed by time".into());
        };
        let (Some(first), Some(last)) = (times.first(), times.last()) else {
            return Ok(Vec::new());
        };
        let (left, right) = (MARGIN, width - MARGIN);
        // Half a bar of room at each end, so the outer candles aren't cut in half.
        let x = TimeScale::new(
            Timestamp(first.0 - MINUTE / 2),
            Timestamp(last.0 + MINUTE / 2),
            Span::new(left, right),
        )?;
        let y = LinearScale::new(self.prices()?, Span::new(height - MARGIN, MARGIN))?;
        // Volume 0 at the right edge, and the most traded row PROFILE_WIDTH of the way left.
        let peak_volume = largest(column(&self.profile, "volume")?);
        if !(peak_volume.is_finite() && peak_volume > 0.0) {
            return Ok(Vec::new());
        }
        let volume = LinearScale::new(
            Span::new(0.0, peak_volume),
            Span::new(right, right - PROFILE_WIDTH * (right - left)),
        )?;
        let mut commands = volume_profile(&self.profile, &y, &volume, ProfileStyle::default())?;
        commands.extend(candles(
            &self.bars,
            &XScale::Time(x),
            &y,
            CandleStyle::default(),
        )?);
        commands.push(self.title()?);
        Ok(commands)
    }

    /// The name of the chart and the price that traded the most, in the top margin.
    fn title(&self) -> Result<Command, Failure> {
        let volumes = column(&self.profile, "volume")?;
        let lows = column(&self.profile, "low")?;
        let busiest = volumes
            .iter()
            .zip(lows)
            .max_by(|a, b| a.0.total_cmp(b.0))
            .map(|(_, &low)| low)
            .ok_or("no profile")?;
        Ok(Command::Text {
            origin: Point::new(TITLE_LEFT, TITLE_BASELINE),
            content: format!(
                "Volume profile, rows of {ROW_SIZE}    most traded {busiest:.2} to {:.2}",
                busiest + ROW_SIZE
            ),
            size: TITLE_SIZE,
            color: TITLE_COLOR,
            font: FontToken::Ui.into(),
            weight: WeightToken::Text.into(),
        })
    }

    /// The lowest low to the highest high.
    fn prices(&self) -> Result<Span, Failure> {
        let low = smallest(column(&self.bars, "low")?);
        Ok(Span::new(low, largest(column(&self.bars, "high")?)))
    }
}

/// The `f64` column of `dataset` called `name`.
fn column<'a>(dataset: &'a Dataset, name: &str) -> Result<&'a [f64], Failure> {
    let Some(ColumnValues::F64(values)) = dataset.column(name).map(|column| &column.values) else {
        return Err(format!("no {name} column").into());
    };
    Ok(values)
}

/// The largest of `values`, or negative infinity if there are none.
fn largest(values: &[f64]) -> f64 {
    values.iter().copied().fold(f64::NEG_INFINITY, f64::max)
}

/// The smallest of `values`, or infinity if there are none.
fn smallest(values: &[f64]) -> f64 {
    values.iter().copied().fold(f64::INFINITY, f64::min)
}

/// A window and the renderer drawing into it.
struct Shown {
    window: Arc<Window>,
    renderer: WindowRenderer,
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
        let attributes = Window::default_attributes().with_title("AChartEngine volume profile");
        let window = Arc::new(event_loop.create_window(attributes)?);
        let size = window.inner_size();
        let mut renderer = WindowRenderer::new(
            event_loop.owned_display_handle(),
            Arc::clone(&window),
            size.width,
            size.height,
        )?;
        renderer.set_scale_factor(window.scale_factor());
        Ok(Shown { window, renderer })
    }

    fn redraw(&mut self) -> Result<(), Failure> {
        if let Some(shown) = &mut self.shown {
            let size = shown
                .window
                .inner_size()
                .to_logical(shown.renderer.scale_factor());
            let commands = self.chart.draw_list(size)?;
            shown.renderer.draw(&Theme::default(), &commands)?;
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
        reason = "the example handles three of winit's events and ignores the rest"
    )]
    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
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
