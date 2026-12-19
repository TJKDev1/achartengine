//! Calls into plugins through wasmtime, as the desktop host makes them (ADR 0070).
//!
//! One call is the round trip: encoding the request, the call with fuel on, the plugin's work
//! and decoding its answer. The module is compiled and the instance started during setup.

use achart_abi::Settings;
use achart_core::{Change, Context, Dataset, Input, Node, Rng, Timestamp};
use achart_host::{PluginNode, Runtime};
use achart_host_wasmtime::WasmtimeRuntime;

use crate::plugins::{Compiled, Module, Plugin, Shared};
use crate::rows::Walk;
use crate::standard::{SMA_PERIOD, indicator_settings};
use crate::{Error, SEED, encode};

/// The rows each plugin has seen before the measured call.
const HISTORY: usize = 1_000;

/// How many calls a sink or source plugin takes before it is started again outside the
/// measurement, so its rows stay between 1,000 and about 100,000 however long a harness runs.
const CALLS_PER_START: usize = 100;

/// A role's hot call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// The SMA plugin's Update with one changed row: a new version of the last bar.
    Compute,
    /// The alert plugin's Update with one appended bar, which fires an alert.
    Sink,
    /// The random-walk test plugin's Update that appends 1,000 bars.
    Source,
}

impl Role {
    /// Every one.
    pub const ALL: [Self; 3] = [Self::Compute, Self::Sink, Self::Source];

    /// The role's name in benchmark ids.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Compute => "compute",
            Self::Sink => "sink",
            Self::Source => "source",
        }
    }
}

/// A plugin node that has seen 1,000 rows, ready for one more call.
#[derive(Debug)]
pub struct PluginCall {
    role: Role,
    compiled: Compiled,
    settings: Vec<u8>,
    node: PluginNode<Shared>,
    /// The bars on a compute or sink node's input.
    bars: Option<Dataset>,
    walk: Walk,
    rng: Rng,
    now: Timestamp,
    /// The calls since the node was started.
    calls: usize,
}

/// What one call sends: the change on a compute or sink plugin's input.
#[derive(Debug)]
pub struct CallInput {
    change: Option<Change>,
}

impl PluginCall {
    /// The plugin for `role`, compiled and started, after it has seen 1,000 rows.
    ///
    /// # Errors
    ///
    /// If the plugin can't be built, started or updated.
    pub fn new(role: Role) -> Result<Self, Error> {
        let (plugin, settings) = match role {
            Role::Compute => (Plugin::Sma, indicator_settings(SMA_PERIOD)?),
            Role::Sink => (Plugin::Alert, alert_settings()?),
            Role::Source => (Plugin::RandomWalk, walk_settings()?),
        };
        let compiled = Compiled::new(plugin)?;
        let node = compiled.plugin_node(&settings)?;
        let mut call = Self {
            role,
            compiled,
            settings,
            node,
            bars: None,
            walk: Walk::new()?,
            rng: Rng::new(SEED),
            now: Timestamp(0),
            calls: 0,
        };
        call.start()?;
        Ok(call)
    }

    /// Prepares the next call's input, outside the measurement: a new version of the last bar
    /// for the compute plugin, and the next bar for the sink, each applied to the bars on the
    /// node's input. A sink or source that has taken
    /// 100 calls is started again first.
    ///
    /// # Errors
    ///
    /// If the walk fails, or the plugin can't be started again.
    pub fn prepare(&mut self) -> Result<CallInput, Error> {
        match self.role {
            Role::Compute => {
                let next = self.walk.next_bar()?;
                let bars = self.input()?;
                let last = bars
                    .row_count()
                    .checked_sub(1)
                    .ok_or_else(|| Error::new("no bars"))?;
                let bar = crate::data::moved_to(&next, bars, last)?;
                self.on_input(Change::UpdateLast(bar))
            }
            Role::Sink | Role::Source => {
                if self.calls >= CALLS_PER_START {
                    self.node = self.compiled.plugin_node(&self.settings)?;
                    self.now = Timestamp(0);
                    self.walk = Walk::new()?;
                    self.start()?;
                }
                match self.role {
                    Role::Sink => {
                        let bar = self.walk.next_bar()?;
                        self.on_input(Change::Append(bar))
                    }
                    Role::Compute | Role::Source => Ok(CallInput { change: None }),
                }
            }
        }
    }

    /// The measured call. Returns how many changes the plugin sent.
    ///
    /// # Errors
    ///
    /// If the call fails.
    pub fn run(&mut self, input: &CallInput) -> Result<usize, Error> {
        self.calls += 1;
        match &input.change {
            Some(change) => self.update_with_input(core::slice::from_ref(change)),
            None => self.update(&[]),
        }
    }

    /// Applies `change` to the bars on the node's input, as the graph does before it updates
    /// the node, and returns it as the next call's input.
    fn on_input(&mut self, change: Change) -> Result<CallInput, Error> {
        let bars = self
            .bars
            .as_mut()
            .ok_or_else(|| Error::new("the node has no input"))?;
        change
            .apply(bars)
            .map_err(|error| Error::context("the input", error))?;
        Ok(CallInput {
            change: Some(change),
        })
    }

    /// The memory of the plugin's instances, as wasmtime holds it.
    #[must_use]
    pub fn linear_memory_bytes(&self) -> usize {
        self.compiled.linear_memory_bytes()
    }

    /// The bars on the node's input.
    fn input(&self) -> Result<&Dataset, Error> {
        self.bars
            .as_ref()
            .ok_or_else(|| Error::new("the node has no input"))
    }

    /// Sends the plugin its first 1,000 rows: a reset of the bars on its input, or the
    /// walk's first update.
    fn start(&mut self) -> Result<(), Error> {
        self.calls = 0;
        match self.role {
            Role::Compute | Role::Sink => {
                let bars = self.walk.bars(HISTORY)?;
                let changes = [Change::Reset(bars.clone())];
                self.bars = Some(bars);
                self.update_with_input(&changes)?;
            }
            Role::Source => {
                self.update(&[])?;
            }
        }
        Ok(())
    }

    fn update_with_input(&mut self, changes: &[Change]) -> Result<usize, Error> {
        let bars = self
            .bars
            .take()
            .ok_or_else(|| Error::new("the node has no input"))?;
        let inputs = [Input {
            dataset: &bars,
            changes,
        }];
        let result = self.update(&inputs);
        self.bars = Some(bars);
        result
    }

    /// One Update a nanosecond after the last.
    fn update(&mut self, inputs: &[Input<'_>]) -> Result<usize, Error> {
        let starting_over = self.now == Timestamp(0);
        self.now = Timestamp(self.now.0 + 1);
        let mut context = Context::new(self.now, &mut self.rng, starting_over);
        let outputs = self
            .node
            .update(&mut context, inputs)
            .map_err(|error| Error::context("the plugin's Update", error))?;
        Ok(outputs.iter().map(Vec::len).sum())
    }
}

/// Starting the SMA plugin from its compiled module: instantiating it and its Init.
#[derive(Debug)]
pub struct Instantiate {
    compiled: Compiled,
    settings: Vec<u8>,
}

impl Instantiate {
    /// The SMA plugin, compiled, and started once.
    ///
    /// # Errors
    ///
    /// If the plugin can't be built, compiled or started.
    pub fn new() -> Result<Self, Error> {
        let start = Self {
            compiled: Compiled::new(Plugin::Sma)?,
            settings: indicator_settings(SMA_PERIOD)?,
        };
        // The first instance sets up what wasmtime keeps for the module, which later ones
        // reuse, so it isn't measured.
        start.run()?;
        Ok(start)
    }

    /// Starts an instance and sends it Init. Returns how many inputs the node has.
    ///
    /// # Errors
    ///
    /// If the instance doesn't start or its Init fails.
    pub fn run(&self) -> Result<usize, Error> {
        Ok(self.start()?.inputs().len())
    }

    /// Starts an instance and sends it Init, and returns the node, so a count can free it
    /// afterwards.
    ///
    /// # Errors
    ///
    /// As [`run`](Self::run).
    pub fn start(&self) -> Result<PluginNode<Shared>, Error> {
        self.compiled.plugin_node(&self.settings)
    }
}

/// Compiling a plugin with Cranelift, as a first launch does for every bundled plugin.
#[derive(Debug)]
pub struct Compile {
    runtime: WasmtimeRuntime,
    wasm: Vec<u8>,
}

impl Compile {
    /// `plugin`'s module, built, and the host's runtime without a module cache.
    ///
    /// # Errors
    ///
    /// If the build fails or the runtime can't be set up.
    pub fn new(plugin: Plugin) -> Result<Self, Error> {
        Ok(Self {
            runtime: WasmtimeRuntime::new().map_err(|error| Error::context("wasmtime", error))?,
            wasm: crate::plugins::wasm(plugin)?,
        })
    }

    /// Compiles the module.
    ///
    /// # Errors
    ///
    /// If wasmtime refuses it.
    pub fn run(&self) -> Result<Module, Error> {
        self.runtime
            .load(&self.wasm)
            .map_err(|error| Error::context("compiling", error))
    }
}

/// Loading a plugin's compiled module from the host's module cache, as a launch after the
/// first does for every plugin (ADR 0071).
#[derive(Debug)]
pub struct Load {
    runtime: WasmtimeRuntime,
    wasm: Vec<u8>,
}

impl Load {
    /// `plugin`, built, and its module compiled into the cache of
    /// [`cached_runtime`](crate::plugins::cached_runtime) unless the cache holds it already.
    ///
    /// # Errors
    ///
    /// If the build fails, the cache's folder can't be created, or wasmtime refuses the module.
    pub fn new(plugin: Plugin) -> Result<Self, Error> {
        let load = Self {
            runtime: crate::plugins::cached_runtime()?,
            wasm: crate::plugins::wasm(plugin)?,
        };
        load.run()?;
        Ok(load)
    }

    /// Loads the module from the cache.
    ///
    /// # Errors
    ///
    /// If wasmtime refuses the module.
    pub fn run(&self) -> Result<Module, Error> {
        self.runtime
            .load(&self.wasm)
            .map_err(|error| Error::context("loading", error))
    }
}

/// The alert plugin's settings: a text that reads the bar's close, and no webhook.
fn alert_settings() -> Result<Vec<u8>, Error> {
    encode(
        &Settings::new()
            .with("text", "closed at {close}")
            .with("webhook", ""),
    )
}

/// The random-walk test plugin's settings: 1,000 bars an update.
fn walk_settings() -> Result<Vec<u8>, Error> {
    encode(
        &Settings::new()
            .with("start", 100.0)
            .with("volatility", 0.002)
            .with("bars", 1_000_i64),
    )
}
