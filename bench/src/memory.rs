//! The memory a plugin standard chart of 100,000 rows takes, for DHAT (ADR 0070).
//!
//! DHAT counts the heap at its peak. wasmtime maps each instance's linear memory itself, which
//! DHAT doesn't see, so the scenario also returns the size of every instance's memory.

use achart_core::Dataset;
use achart_draw::Command;
use achart_draw::theme::{Mode, Theme};

use crate::Error;
use crate::chart::{Kinds, SeriesModules, StandardChart};
use crate::frame::{CHART_SIZE, Frontend, Output, Shown};
use crate::rows;
use crate::standard::{Indicators, StandardGraph};

/// The rows of the memory scenario's chart.
pub const ROWS: usize = 100_000;

/// The plugins of the plugin standard chart, compiled, and its bars, ready to build it.
#[derive(Debug)]
pub struct PluginChart {
    indicators: Indicators,
    series: SeriesModules,
    bars: Dataset,
}

/// The plugin standard chart after its first frame, kept so that what it holds is freed after
/// the count, and the bytes of its plugins' linear memories.
#[derive(Debug)]
pub struct Drawn {
    /// The chart, with its graph and its series' instances.
    pub chart: StandardChart,
    /// The view of it.
    pub shown: Shown,
    /// The first frame's draw list.
    pub commands: Vec<Command>,
    /// The frontend that drew it, with its glyph atlas.
    pub frontend: Frontend,
    /// The bytes of the plugins' linear memories, as wasmtime holds them.
    pub linear_memory_bytes: usize,
}

impl PluginChart {
    /// `rows` bars, and the SMA, EMA, candle and line plugins compiled.
    ///
    /// # Errors
    ///
    /// If the bars can't be made or the plugins built or compiled.
    pub fn new(rows: usize) -> Result<Self, Error> {
        Ok(Self {
            indicators: Indicators::compiled()?,
            series: SeriesModules::compiled()?,
            bars: rows::bars(rows)?,
        })
    }

    /// Builds the chart's graph, steps it, starts its series, and draws its first frame.
    ///
    /// # Errors
    ///
    /// If the graph can't be built, stepped or drawn.
    pub fn run(self) -> Result<Drawn, Error> {
        let graph = StandardGraph::with_indicators(self.indicators, self.bars)?;
        let mut chart = StandardChart::with(graph, Kinds::plugins(self.series), 1)?;
        let mut shown = Shown::whole(&chart)?;
        let commands = shown.draw(&mut chart)?;
        let mut frontend = Frontend::new(Output::Cpu, CHART_SIZE)?;
        frontend.hand_over(&Theme::new(Mode::Dark), &commands, CHART_SIZE)?;
        let indicators: usize = chart
            .graph
            .plugins
            .iter()
            .map(crate::plugins::Compiled::linear_memory_bytes)
            .sum();
        let linear_memory_bytes = indicators + chart.linear_memory_bytes();
        Ok(Drawn {
            chart,
            shown,
            commands,
            frontend,
            linear_memory_bytes,
        })
    }
}
