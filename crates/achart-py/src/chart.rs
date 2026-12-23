//! A chart of bars and indicators, built and drawn as the desktop and web hosts build theirs,
//! in plain Rust that the Python class wraps.

use core::fmt;

use achart_abi::SettingsCodec as _;
use achart_chart::{ChartView, SeriesInstances};
use achart_core::{
    AxisId, ChartId, ChartState, Graph, NodeDescription, NodeId, OutputPort, PaneId, Placement,
    Series, Settings, Timestamp, WindowId,
};
use achart_draw::theme::{Mode, Theme};
use achart_indicators::Sma;
use achart_market_series::Candles;
use achart_render_cpu::{CpuMeasure, Image, RenderError, Size};
use achart_series::Line;
use achart_sources::{CsvBars, CsvError};
use achart_view::{ChartRange, PaneLayout};

use crate::kinds::{CANDLES, CSV, Kinds, LINE, SMA};

/// The pane every series goes in: the one pane of a new chart's [`PaneLayout`].
const PANE: PaneId = PaneId(0);
/// The axis every series is scaled on: the one axis of [`PANE`].
const AXIS: AxisId = AxisId(1);

/// The time every step runs at. Nothing here reads the time, and a fixed one keeps the graph
/// the same from run to run.
const NOW: Timestamp = Timestamp(0);

/// Bars as candles in one pane, with each SMA added to it drawn as a line over them.
#[derive(Debug)]
pub struct Chart {
    graph: Graph,
    /// The graph's chart the series are placed in.
    id: ChartId,
    /// The CSV reader's node.
    csv_node: NodeId,
}

impl Chart {
    /// A chart of the bars in `text`, CSV as [`CsvBars`] reads it.
    ///
    /// # Errors
    ///
    /// [`ChartError::Csv`] if the text isn't bars, and [`ChartError::Graph`] if the graph
    /// refuses the chart or its series, which a new graph doesn't.
    pub fn from_csv(text: &str) -> Result<Self, ChartError> {
        let bars = CsvBars::parse(text).map_err(ChartError::Csv)?;
        let mut graph = Graph::new();
        let csv_node = graph.add_node(Box::new(bars), description(CSV, &Settings::new(), 1)?);
        let window = WindowId(1);
        if !graph.add_window(window) {
            return Err(ChartError::Graph(format!("the graph has {window} already")));
        }
        let state = ChartState {
            symbol: String::new(),
            timeframe: String::new(),
            window,
        };
        let id = graph.add_chart(state).map_err(graph_error)?;
        let mut chart = Self {
            graph,
            id,
            csv_node,
        };
        let candles = Candles::SETTINGS.defaults();
        chart.add_series(
            CANDLES,
            Candles::SETTINGS.version,
            &candles,
            csv_node.output(0),
        )?;
        chart.step()?;
        Ok(chart)
    }

    /// Adds the simple moving average of the bars' closes over `period` bars, drawn as a line.
    ///
    /// # Errors
    ///
    /// [`ChartError::Period`] if `period` isn't from 1 to 10,000, and [`ChartError::Graph`] if the
    /// graph refuses the node or the series, or the average fails.
    pub fn add_sma(&mut self, period: u32) -> Result<(), ChartError> {
        let sma = Sma::new("close", period).ok_or(ChartError::Period)?;
        let settings = Sma::SETTINGS.defaults().with("period", i64::from(period));
        let node = self.graph.add_node(
            Box::new(sma),
            description(SMA, &settings, Sma::SETTINGS.version)?,
        );
        self.graph
            .connect(self.csv_node.output(0), node.input(0))
            .map_err(graph_error)?;
        let line = Line::SETTINGS.defaults().with("column", "sma");
        self.add_series(LINE, Line::SETTINGS.version, &line, node.output(0))?;
        self.step()
    }

    /// Draws the chart on a surface of `size` in the base theme's `mode`.
    ///
    /// It lays out and draws the chart as a host draws a frame, measuring its labels as
    /// `achart-render-cpu` draws them, and renders the list.
    ///
    /// # Errors
    ///
    /// [`ChartError::Render`] if the size can't be rendered, [`ChartError::Draw`] if the chart
    /// can't be scaled to it, and [`ChartError::Series`] if a series fails to draw.
    pub fn render(&mut self, size: Size, mode: Mode) -> Result<Image, ChartError> {
        let theme = Theme::new(mode);
        let measure = CpuMeasure::new(size.scale).map_err(ChartError::Render)?;
        let layout = achart_view::Chart {
            range: ChartRange::All,
            panes: PaneLayout::default(),
            link: None,
        };
        let mut series = SeriesInstances::new();
        series.before_frame(&mut self.graph, &mut Kinds, &[self.id]);
        let commands = ChartView::new()
            .draw_measured(
                (&self.graph, &mut series),
                (self.id, &layout),
                achart_chart::Size::new(size.width, size.height),
                (&theme, &measure),
            )
            .map_err(|error| ChartError::Draw(error.to_string()))?;
        if let Some(problem) = series.take_problems().first() {
            return Err(ChartError::Series(problem.kind.to_string()));
        }
        achart_render_cpu::render(&commands, &theme, size).map_err(ChartError::Render)
    }

    /// Adds a series of `kind` with `settings` reading `input`, placed in the chart's pane.
    fn add_series(
        &mut self,
        kind: &str,
        version: u32,
        settings: &Settings,
        input: OutputPort,
    ) -> Result<(), ChartError> {
        let series = Series {
            kind: kind.to_owned(),
            settings_version: Some(version),
            settings: encode(settings)?,
            inputs: vec![input],
            owner: None,
            placements: vec![Placement {
                chart: self.id,
                pane: PANE,
                axis: AXIS,
            }],
        };
        self.graph.add_series(series).map_err(graph_error)?;
        Ok(())
    }

    /// Updates the nodes, so a new one computes its rows.
    fn step(&mut self) -> Result<(), ChartError> {
        self.graph.step(NOW).map_err(|errors| {
            let messages: Vec<String> = errors.iter().map(ToString::to_string).collect();
            ChartError::Graph(messages.join("; "))
        })
    }
}

/// Why a chart couldn't be built or drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChartError {
    /// The CSV text isn't bars.
    Csv(CsvError),
    /// An average over 0 bars.
    Period,
    /// The graph refused a change or a node failed, with the graph's message.
    Graph(String),
    /// The chart couldn't be laid out on the surface, with the chart's message.
    Draw(String),
    /// A series failed to draw, with its message.
    Series(String),
    /// The draw list couldn't be rendered.
    Render(RenderError),
}

impl fmt::Display for ChartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Csv(error) => write!(f, "can't read the bars: {error}"),
            Self::Period => write!(f, "an average needs a period from 1 to 10000 bars"),
            Self::Graph(message) => write!(f, "can't build the chart: {message}"),
            Self::Draw(message) | Self::Series(message) => {
                write!(f, "can't draw the chart: {message}")
            }
            Self::Render(error) => write!(f, "can't render the chart: {error}"),
        }
    }
}

impl std::error::Error for ChartError {}

/// The description of a node of `kind` with `settings`, written for `settings_version`, as a
/// workspace would save it.
fn description(
    kind: &str,
    settings: &Settings,
    settings_version: u32,
) -> Result<NodeDescription, ChartError> {
    Ok(NodeDescription {
        kind: kind.to_owned(),
        settings: encode(settings)?,
        settings_version,
    })
}

fn encode(settings: &Settings) -> Result<Vec<u8>, ChartError> {
    settings
        .encode()
        .map_err(|error| ChartError::Graph(error.to_string()))
}

fn graph_error(error: impl fmt::Display) -> ChartError {
    ChartError::Graph(error.to_string())
}

#[cfg(test)]
mod tests;
