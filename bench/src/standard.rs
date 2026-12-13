//! The standard chart's graph (ADR 0070): a source of bars, an SMA of 20 and an EMA of 50 of
//! their close, in a native or a plugin build.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use achart_abi::Settings;
use achart_core::{
    Change, Context, Dataset, Graph, Input, Node, NodeDescription, NodeError, NodeId, Schema,
    Timestamp,
};
use achart_indicators::{Ema, Sma};
use achart_sources::bars_schema;

use crate::plugins::{Compiled, Plugin};
use crate::rows;
use crate::{Error, SEED, encode};

/// The SMA's period.
pub const SMA_PERIOD: u32 = 20;
/// The EMA's period.
pub const EMA_PERIOD: u32 = 50;

/// Which code computes the standard chart's indicators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Build {
    /// The SMA and EMA nodes of `achart-indicators`, and the native series.
    Native,
    /// The SMA and EMA plugins on wasmtime, and the candle and line series plugins, which
    /// [`frame`](crate::frame) draws the price pane with. The source stays native until the
    /// SDK builds sources, and the volume bars until volume is built as a plugin.
    Plugin,
}

impl Build {
    /// The build's name in benchmark ids.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Plugin => "plugin",
        }
    }
}

/// The standard chart's graph, stepped once so every output holds its rows.
#[derive(Debug)]
pub struct StandardGraph {
    /// The graph.
    pub graph: Graph,
    /// The source of bars: `time`, `open`, `high`, `low`, `close` and `volume`.
    pub source: NodeId,
    /// The SMA of the close, in column `sma`.
    pub sma: NodeId,
    /// The EMA of the close, in column `ema`.
    pub ema: NodeId,
    /// The changes the source sends in the next step.
    pub feed: Feed,
    /// The plugins of the plugin build, so a scenario can read their memory.
    pub plugins: Vec<Compiled>,
    /// The time of the last step.
    now: Timestamp,
}

impl StandardGraph {
    /// The standard chart's graph with `rows` bars, in `build`, after its first step.
    ///
    /// # Errors
    ///
    /// If the plugins can't be built or started, or the step fails.
    pub fn new(build: Build, rows: usize) -> Result<Self, Error> {
        Self::with_bars(build, rows::bars(rows)?)
    }

    /// The standard chart's graph whose source starts with `bars`, after its first step. The
    /// plugin build compiles its plugins first.
    ///
    /// # Errors
    ///
    /// As [`new`](Self::new).
    pub fn with_bars(build: Build, bars: Dataset) -> Result<Self, Error> {
        let indicators = match build {
            Build::Native => Indicators::Native,
            Build::Plugin => Indicators::compiled()?,
        };
        Self::with_indicators(indicators, bars)
    }

    /// The standard chart's graph whose source starts with `bars` and whose SMA and EMA are
    /// `indicators`, after its first step.
    ///
    /// # Errors
    ///
    /// If a plugin fails to start, or the step fails.
    pub fn with_indicators(indicators: Indicators, bars: Dataset) -> Result<Self, Error> {
        let feed = Feed::default();
        feed.push(Change::Reset(bars));
        let mut graph = Graph::with_seed(SEED);
        let source = graph.add_node(Box::new(Source { feed: feed.clone() }), described("bars"));
        let (sma, ema, plugins) = match indicators {
            Indicators::Native => {
                let [sma, ema] = native_indicators()?;
                let sma = graph.add_node(sma, described("sma"));
                let ema = graph.add_node(ema, described("ema"));
                (sma, ema, Vec::new())
            }
            Indicators::Plugins { sma, ema } => {
                let sma_node = sma.node(&indicator_settings(SMA_PERIOD)?)?;
                let ema_node = ema.node(&indicator_settings(EMA_PERIOD)?)?;
                let sma_id = graph.add_node(sma_node, described("achart.sma"));
                let ema_id = graph.add_node(ema_node, described("achart.ema"));
                (sma_id, ema_id, vec![*sma, *ema])
            }
        };
        for node in [sma, ema] {
            graph
                .connect(source.output(0), node.input(0))
                .map_err(|error| Error::context("connecting the indicators", error))?;
        }
        let mut chart = Self {
            graph,
            source,
            sma,
            ema,
            feed,
            plugins,
            now: Timestamp(0),
        };
        chart.step()?;
        Ok(chart)
    }

    /// Wakes the source and steps the graph a nanosecond after the last step.
    ///
    /// # Errors
    ///
    /// The nodes' errors, joined.
    pub fn step(&mut self) -> Result<(), Error> {
        self.now = Timestamp(self.now.0 + 1);
        self.graph.wake(self.source);
        self.graph.step(self.now).map_err(|errors| {
            let messages: Vec<String> = errors.iter().map(ToString::to_string).collect();
            Error::context("the step", messages.join("; "))
        })
    }

    /// The source's bars.
    ///
    /// # Errors
    ///
    /// If the source has no output yet.
    pub fn bars(&self) -> Result<&Dataset, Error> {
        self.output(self.source)
    }

    /// The first output of `node`.
    ///
    /// # Errors
    ///
    /// If the node has no output yet.
    pub fn output(&self, node: NodeId) -> Result<&Dataset, Error> {
        self.graph
            .output(node.output(0))
            .ok_or_else(|| Error::new(format!("{node} has no output")))
    }
}

/// What computes the standard chart's SMA and EMA.
#[derive(Debug)]
pub enum Indicators {
    /// The native nodes.
    Native,
    /// The plugins, compiled.
    Plugins {
        /// The SMA plugin.
        sma: Box<Compiled>,
        /// The EMA plugin.
        ema: Box<Compiled>,
    },
}

impl Indicators {
    /// The SMA and EMA plugins, built and compiled.
    ///
    /// # Errors
    ///
    /// If a build fails or wasmtime refuses a module.
    pub fn compiled() -> Result<Self, Error> {
        Ok(Self::Plugins {
            sma: Box::new(Compiled::new(Plugin::Sma)?),
            ema: Box::new(Compiled::new(Plugin::Ema)?),
        })
    }
}

/// The SMA and EMA as native nodes.
fn native_indicators() -> Result<[Box<dyn Node>; 2], Error> {
    let sma = Sma::new("close", SMA_PERIOD).ok_or_else(|| Error::new("SMA period"))?;
    let ema = Ema::new("close", EMA_PERIOD).ok_or_else(|| Error::new("EMA period"))?;
    Ok([Box::new(sma), Box::new(ema)])
}

/// The settings of an SMA or EMA plugin of `period` over the close.
///
/// # Errors
///
/// Never for these settings; encoding returns a `Result`.
pub fn indicator_settings(period: u32) -> Result<Vec<u8>, Error> {
    encode(
        &Settings::new()
            .with("column", "close")
            .with("period", i64::from(period)),
    )
}

/// A node description for a node the scenarios build themselves.
#[must_use]
pub fn described(kind: &str) -> NodeDescription {
    NodeDescription {
        kind: kind.to_owned(),
        settings: Vec::new(),
        settings_version: 1,
    }
}

/// The changes a `Source` sends in its next update. Clones share them, so a scenario keeps
/// one to feed the source in the graph.
#[derive(Clone, Debug, Default)]
pub struct Feed {
    changes: Rc<RefCell<VecDeque<Change>>>,
}

impl Feed {
    /// Queues `change` for the source's next update.
    pub fn push(&self, change: Change) {
        self.changes.borrow_mut().push_back(change);
    }
}

/// A source of bars that sends what its [`Feed`] holds, standing in for the random-walk node so
/// a scenario can send a million bars in one step, or one bar to a million.
#[derive(Debug)]
struct Source {
    feed: Feed,
}

impl Node for Source {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let changes = self.feed.changes.borrow_mut().drain(..).collect();
        Ok(vec![changes])
    }
}
