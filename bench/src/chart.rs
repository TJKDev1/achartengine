//! The standard chart as a host shows it: its graph with a window, a chart and the chart's four
//! series, the series' running instances, and the kinds that start them (ADR 0065, ADR 0070).
//!
//! The candles and the SMA and EMA lines sit in the price pane, and the volume bars in the
//! pane below. In the native build every series is native; in the plugin build the candles and
//! the lines are the candle and line plugins, and the volume bars stay native until volume is
//! built as a plugin.

use achart_abi::SettingsCodec as _;
use achart_chart::{NativeSeries, SeriesInstance, SeriesInstances, SeriesKinds};
use achart_core::settings::Settings;
use achart_core::{
    AxisId, Change, ChartId, ChartState, Dataset, PaneId, Placement, Schema, Series, SeriesId,
    WindowId,
};
use achart_market_series::Candles;
use achart_series::{Bound, Drawn, Histogram, Line, Series as _};
use achart_view::{
    AxisMargins, AxisScale, AxisSide, Chart, ChartRange, Frame, LinearScale, Pane, PaneLayout,
    SeriesFit, Span, Viewport, XScale, YAxis, YRange, YScale,
};

use crate::plugins::{Compiled, Plugin, SeriesPlugin};
use crate::standard::{Build, StandardGraph};
use crate::{Error, encode};

/// The kind of the candles, as the app names it.
pub const CANDLES: &str = "chart.candles";
/// The kind of a line.
pub const LINE: &str = "chart.line";
/// The kind of the volume bars.
pub const HISTOGRAM: &str = "chart.histogram";

/// The price pane and its axis.
const PRICE: (PaneId, AxisId) = (PaneId(0), AxisId(1));
/// The volume pane and its axis.
const VOLUME: (PaneId, AxisId) = (PaneId(2), AxisId(3));

/// The standard chart's graph, the charts that show it, and its series as a host runs them.
#[derive(Debug)]
pub struct StandardChart {
    /// The graph, with the window, the charts and the series.
    pub graph: StandardGraph,
    /// The charts that show the series, in the order they were added.
    pub charts: Vec<ChartId>,
    /// The series' instances.
    pub series: SeriesInstances,
    /// The candles, which the crosshair snaps to.
    pub candles: SeriesId,
    kinds: Kinds,
}

impl StandardChart {
    /// The standard chart of `rows` bars in `build`, shown by `charts` charts in one window,
    /// with its series bound and fed for the first frame.
    ///
    /// # Errors
    ///
    /// If the graph, a plugin or a series can't be set up.
    pub fn new(build: Build, rows: usize, charts: usize) -> Result<Self, Error> {
        let kinds = Kinds::new(build)?;
        Self::with(StandardGraph::new(build, rows)?, kinds, charts)
    }

    /// The standard chart of `graph`, whose series `kinds` starts, shown by `charts` charts.
    ///
    /// # Errors
    ///
    /// As [`new`](Self::new).
    pub fn with(mut graph: StandardGraph, kinds: Kinds, charts: usize) -> Result<Self, Error> {
        let window = WindowId(1);
        graph.graph.add_window(window);
        let charts = (0..charts)
            .map(|index| {
                graph
                    .graph
                    .add_chart(ChartState {
                        symbol: format!("SYM{index}"),
                        timeframe: "1m".into(),
                        window,
                    })
                    .map_err(|error| Error::context("chart", error))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let candles = add_series(&mut graph, &charts)?;
        let mut chart = Self {
            graph,
            charts,
            series: SeriesInstances::new(),
            candles,
            kinds,
        };
        chart.before_frame();
        Ok(chart)
    }

    /// The bytes of linear memory of the series plugins' instances.
    #[must_use]
    pub fn linear_memory_bytes(&self) -> usize {
        self.kinds.linear_memory_bytes()
    }

    /// Gets the series ready for a frame, as the host does before any chart draws: starts and
    /// binds new ones and feeds them their changes.
    pub fn before_frame(&mut self) {
        self.series
            .before_frame(&mut self.graph.graph, &mut self.kinds, &self.charts);
    }

    /// The layout's state of a chart that shows every bar, in the standard chart's panes.
    ///
    /// # Errors
    ///
    /// Never; the panes' constructor returns a `Result`.
    pub fn layout_chart() -> Result<Chart, Error> {
        Ok(Chart {
            range: ChartRange::All,
            panes: standard_panes()?,
            link: None,
        })
    }
}

/// The standard chart's four series, placed on each of `charts`. Returns the candles.
fn add_series(graph: &mut StandardGraph, charts: &[ChartId]) -> Result<SeriesId, Error> {
    let settings = SeriesSettings::new();
    let placements = |(pane, axis): (PaneId, AxisId)| -> Vec<Placement> {
        charts
            .iter()
            .map(|&chart| Placement { chart, pane, axis })
            .collect()
    };
    let series = [
        (CANDLES, &settings.candles, graph.source, PRICE),
        (LINE, &settings.sma, graph.sma, PRICE),
        (LINE, &settings.ema, graph.ema, PRICE),
        (HISTOGRAM, &settings.volume, graph.source, VOLUME),
    ];
    let mut ids = Vec::new();
    for (kind, settings, node, place) in series {
        let id = graph
            .graph
            .add_series(Series {
                kind: kind.into(),
                settings_version: None,
                settings: encode(settings)?,
                inputs: vec![node.output(0)],
                owner: None,
                placements: placements(place),
            })
            .map_err(|error| Error::context("series", error))?;
        ids.push(id);
    }
    ids.first().copied().ok_or_else(|| Error::new("no candles"))
}

/// The settings each of the standard chart's series draws with: its defaults, with the column
/// each line and the volume bars read.
#[derive(Clone, Debug)]
pub struct SeriesSettings {
    /// The candles'.
    pub candles: Settings,
    /// The SMA line's.
    pub sma: Settings,
    /// The EMA line's.
    pub ema: Settings,
    /// The volume bars', coloured by each bar's direction.
    pub volume: Settings,
}

impl SeriesSettings {
    /// The settings of the standard chart's series.
    #[must_use]
    pub fn new() -> Self {
        let line = |column: &str| Line::SETTINGS.defaults().with("column", column);
        Self {
            candles: Candles::SETTINGS.defaults(),
            sma: line("sma"),
            ema: line("ema"),
            volume: Histogram::SETTINGS
                .defaults()
                .with("column", "volume")
                .with("colors", "by-bar"),
        }
    }
}

impl Default for SeriesSettings {
    fn default() -> Self {
        Self::new()
    }
}

/// The standard chart's panes: the price pane, three times as tall as the volume pane under
/// it, with axes 1 and 3.
///
/// # Errors
///
/// Never; the layout's constructor returns a `Result`.
pub fn standard_panes() -> Result<PaneLayout, Error> {
    let pane = |(id, axis): (PaneId, AxisId), height, side| Pane {
        id,
        height,
        axes: vec![YAxis {
            id: axis,
            side,
            y: YRange::Auto,
            scale: AxisScale::Linear,
            margins: AxisMargins::default(),
        }],
    };
    PaneLayout::new(vec![
        pane(PRICE, 3.0, AxisSide::Right),
        pane(VOLUME, 1.0, AxisSide::Hidden),
    ])
    .map_err(|error| Error::context("panes", error))
}

/// The frame the candles of every bar of `bars` draw on in a price pane of `width` by `height`
/// pixels, fitted as the candles' Bind asks, for a series measured on its own.
///
/// # Errors
///
/// If the bars have no time key or the scales can't be built.
pub fn price_frame(bars: &Dataset, width: f64, height: f64) -> Result<Frame, Error> {
    let times =
        achart_series::rows::time_key(bars).map_err(|error| Error::context("bars", error))?;
    let (Some(&first), Some(&last)) = (times.first(), times.last()) else {
        return Err(Error::new("no bars"));
    };
    let viewport = Viewport::new(first, last).map_err(|error| Error::context("viewport", error))?;
    let x = viewport
        .x_scale(Span::new(0.0, width))
        .map_err(|error| Error::context("time scale", error))?;
    let bound = Candles
        .bind(&SeriesSettings::new().candles)
        .map_err(|error| Error::context("binding the candles", error))?;
    let inputs = [Some(bars)];
    let fit = SeriesFit {
        fit: &bound.fit,
        inputs: &inputs,
    };
    let (low, high) = fit
        .extent(&viewport, AxisScale::Linear)
        .ok_or_else(|| Error::new("the candles fit nothing"))?;
    let y = LinearScale::new(Span::new(low, high), Span::new(height, 0.0))
        .map_err(|error| Error::context("price scale", error))?;
    Ok(Frame {
        x: XScale::Time(x),
        y: YScale::Linear(y),
    })
}

/// Starts the standard chart's series: native, or the candle and line plugins.
#[derive(Debug)]
pub struct Kinds {
    /// The candle and line plugins of the plugin build, or `None` for the native build.
    plugins: Option<SeriesModules>,
}

impl Kinds {
    /// The kinds of `build`, with the plugin build's modules compiled.
    ///
    /// # Errors
    ///
    /// If a plugin can't be built or compiled.
    pub fn new(build: Build) -> Result<Self, Error> {
        let plugins = match build {
            Build::Native => None,
            Build::Plugin => Some(SeriesModules::compiled()?),
        };
        Ok(Self { plugins })
    }

    /// The plugin build's kinds, from modules compiled before.
    #[must_use]
    pub const fn plugins(modules: SeriesModules) -> Self {
        Self {
            plugins: Some(modules),
        }
    }

    /// The bytes of linear memory of the series plugins' instances.
    #[must_use]
    pub fn linear_memory_bytes(&self) -> usize {
        self.plugins
            .as_ref()
            .map_or(0, SeriesModules::linear_memory_bytes)
    }
}

impl SeriesKinds for Kinds {
    fn start(&mut self, kind: &str) -> Option<Result<Box<dyn SeriesInstance>, String>> {
        let native = |series: Box<dyn achart_series::Series>| -> Box<dyn SeriesInstance> {
            Box::new(NativeSeries::new(series, decode))
        };
        let plugin = |compiled: &Compiled| -> Result<Box<dyn SeriesInstance>, String> {
            let series = compiled.series().map_err(|error| error.to_string())?;
            Ok(Box::new(PluginInstance(series)))
        };
        Some(match (kind, &self.plugins) {
            (CANDLES, Some(plugins)) => plugin(&plugins.candles),
            (LINE, Some(plugins)) => plugin(&plugins.line),
            (CANDLES, None) => Ok(native(Box::new(Candles))),
            (LINE, None) => Ok(native(Box::new(Line))),
            (HISTOGRAM, _) => Ok(native(Box::new(Histogram))),
            _ => return None,
        })
    }
}

/// The candle and line plugins, compiled.
#[derive(Debug)]
pub struct SeriesModules {
    /// The candle plugin.
    pub candles: Compiled,
    /// The line plugin.
    pub line: Compiled,
}

impl SeriesModules {
    /// Builds and compiles both plugins.
    ///
    /// # Errors
    ///
    /// If a build fails or wasmtime refuses a module.
    pub fn compiled() -> Result<Self, Error> {
        Ok(Self {
            candles: Compiled::new(Plugin::Candles)?,
            line: Compiled::new(Plugin::Line)?,
        })
    }

    /// The bytes of linear memory of the series' instances.
    #[must_use]
    pub fn linear_memory_bytes(&self) -> usize {
        self.candles.linear_memory_bytes() + self.line.linear_memory_bytes()
    }
}

/// Decodes a series' settings as the graph holds them, as the desktop host does.
fn decode(bytes: &[u8]) -> Result<Settings, String> {
    Settings::decode(bytes).map_err(|error| error.to_string())
}

/// A series plugin's instance, which keeps its own copy of its rows, as the desktop host runs
/// one.
#[derive(Debug)]
struct PluginInstance(SeriesPlugin);

impl SeriesInstance for PluginInstance {
    fn bind(&mut self, settings: &[u8], outputs: &[Schema]) -> Result<Bound, String> {
        // `SeriesInstances` works out whether the inputs changed and checks the outputs itself.
        let _binding = self
            .0
            .bind(settings, outputs)
            .map_err(|error| error.to_string())?;
        self.0
            .bound()
            .cloned()
            .ok_or_else(|| "the plugin bound nothing".to_owned())
    }

    fn check(&mut self, outputs: &[Schema]) {
        // The plugin draws only once its outputs fit; `SeriesInstances` reports those that don't.
        let _fit = self.0.check(outputs);
    }

    fn keeps_rows(&self) -> bool {
        true
    }

    fn feed(&mut self, changes: &[Vec<Change>]) -> Result<(), String> {
        self.0.feed(changes).map_err(|error| error.to_string())
    }

    fn draw(
        &mut self,
        settings: &[u8],
        _inputs: &[&Dataset],
        frame: &Frame,
    ) -> Result<Drawn, String> {
        self.0
            .draw(settings, frame)
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use achart_core::SeriesId;

    use super::StandardChart;
    use crate::frame::Shown;
    use crate::standard::Build;

    /// Draws the standard chart once in `build` and checks that each of its four series bound
    /// and drew, and that none had a problem.
    fn draws_every_series(build: Build) {
        let mut chart = StandardChart::new(build, 1_000, 1).unwrap();
        let mut shown = Shown::whole(&chart).unwrap();
        let commands = shown.draw(&mut chart).unwrap();
        let ids: Vec<SeriesId> = chart
            .graph
            .graph
            .series_in_order()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(ids.len(), 4, "{build:?}: four series");
        for id in ids {
            assert!(chart.series.bound(id).is_some(), "{build:?}: {id} bound");
        }
        assert_eq!(
            chart.series.take_problems(),
            Vec::new(),
            "{build:?}: no problems"
        );
        assert!(
            commands.len() > 4,
            "{build:?}: drew {} commands",
            commands.len()
        );
    }

    #[test]
    fn the_native_build_draws_every_series() {
        draws_every_series(Build::Native);
    }

    #[test]
    fn the_plugin_build_draws_every_series() {
        draws_every_series(Build::Plugin);
    }
}
