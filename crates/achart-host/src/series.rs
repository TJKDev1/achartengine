//! Runs a series plugin, which keeps a copy of its inputs' rows and draws them on a frame
//! (ADR 0065).

use achart_abi::{
    ErrorKind, HostError, HostResponse, Response, TooLarge, encode_bind, encode_draw_series,
    encode_feed,
};
use achart_core::{Change, Graph, Schema, SeriesId};
use achart_series::{Bound, Drawn, Unfit};
use achart_tools::Frame;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use crate::memory::check_inside_memory;
use crate::node::call_export_into;
use crate::{HostCall, Limits, Plugin, PluginError, Region, Runtime, StopRecord, copy_in};
use chunk::{
    ResetTarget, encode_input_changes, encode_reset_chunk, has_reset, next_reset_chunk, project,
    rows_after,
};

mod chunk;

/// Largest encoded `Feed` request a reset may send in one call: 1 MiB (ADR 0065).
///
/// A larger reset crosses in Feeds of at most this many bytes, the first a reset and the rest
/// revises of no rows at the end, each with the fuel of one call.
pub const MAX_RESET_FEED_BYTES: usize = 1024 * 1024;

/// Automatic reloads allowed for one series in a session before the host stops drawing it and
/// waits for the user to reload it (ADR 0065).
pub const MAX_SERIES_RELOADS: u32 = 3;

/// Default linear-memory limit of a series plugin instance: 256 MiB, about five million bars of
/// six columns with room for the draw list (ADR 0065).
pub const DEFAULT_SERIES_MEMORY_BYTES: usize = 256 * 1024 * 1024;

/// A series plugin's instance: one per series in the graph, answering Bind, Feed and Draw
/// series (ADR 0065).
///
/// Each call is one request to the plugin's `call` export and starts with the same `fuel`, so a
/// series that loops stops at the same point every time. Resets larger than
/// [`MAX_RESET_FEED_BYTES`] cross in chunks of at most that size, each on its own tank of fuel.
///
/// The plugin's own error, and an answer that doesn't decode or answers another request, fail
/// only that call. A failed call (a trap, running out of fuel or a broken buffer) may leave the
/// plugin's memory half changed, so every later call fails with the same
/// [`SeriesCallError::Failed`], and the host reloads the plugin with [`reload`](Self::reload):
/// a new instance under the same [`Limits`], bound and fed a reset. After
/// [`MAX_SERIES_RELOADS`] automatic reloads in a session the host stops and draws nothing until
/// the user calls [`user_reload`](Self::user_reload).
///
/// The instance answers every host call the plugin makes with a refusal ([`NoHostCalls`]), so
/// the rows it reads can't leave the app.
#[derive(Debug)]
pub struct PluginSeries<P> {
    plugin: P,
    kind: String,
    limits: Limits,
    fuel: u64,
    /// What the last Bind returned, or `None` before one or after one failed.
    bound: Option<Bound>,
    /// Whether the bound outputs give what `bound` reads, as the last check found.
    outputs_fit: Result<(), Unfit>,
    /// The rows of the plugin's copy of the main input, as the Feeds left it.
    main_rows: usize,
    /// The call that failed, after which the plugin isn't called again until reloaded.
    failed: Option<PluginError>,
    /// Automatic reloads performed for this series in this session, reset by [`Self::user_reload`].
    reloads: u32,
    /// Set once a failure asks for a reload past [`MAX_SERIES_RELOADS`]; cleared by
    /// [`Self::user_reload`].
    stopped: bool,
    /// Scratch buffer reused across calls so 200+ KiB Draw responses don't allocate every frame.
    response_buf: Vec<u8>,
    stop_record: StopRecord,
}

/// Settings and output schemas read from a graph's series before a reload mutates state.
struct SeriesSpec {
    id: SeriesId,
    settings: Vec<u8>,
    outputs: Vec<Schema>,
}

impl<P: Plugin> PluginSeries<P> {
    /// Starts an instance of `module` as a series of `kind` with [`DEFAULT_SERIES_MEMORY_BYTES`]
    /// (256 MiB) of linear memory and `fuel` for each call (ADR 0065). The plugin's host calls
    /// are refused.
    ///
    /// An app passes the plugin's id as `kind`, after checking that its manifest has the
    /// `series` role. Use [`start_with_limits`](Self::start_with_limits) to set another memory
    /// limit, start fuel or wall-clock deadline. Nothing is sent to the plugin until the host
    /// binds it.
    ///
    /// # Errors
    ///
    /// The runtime's error if the module can't be started.
    pub fn start<R>(
        runtime: &R,
        module: &R::Module,
        kind: impl Into<String>,
        fuel: u64,
    ) -> Result<Self, PluginError>
    where
        R: Runtime<Plugin<NoHostCalls> = P>,
    {
        Self::start_with_limits(runtime, module, Limits::for_series(fuel), kind, fuel)
    }

    /// Starts an instance of `module` under `limits` as a series of `kind`, giving each call
    /// `fuel`. The plugin's host calls are refused.
    ///
    /// [`reload`](Self::reload) and [`user_reload`](Self::user_reload) instantiate new instances
    /// with the same `limits`, so the app's configured memory limit holds across reloads.
    ///
    /// # Errors
    ///
    /// The runtime's error if the module can't be started.
    pub fn start_with_limits<R>(
        runtime: &R,
        module: &R::Module,
        limits: Limits,
        kind: impl Into<String>,
        fuel: u64,
    ) -> Result<Self, PluginError>
    where
        R: Runtime<Plugin<NoHostCalls> = P>,
    {
        let plugin = runtime.instantiate(module, limits, NoHostCalls)?;
        Ok(Self {
            plugin,
            kind: kind.into(),
            limits,
            fuel,
            bound: None,
            outputs_fit: Ok(()),
            main_rows: 0,
            failed: None,
            reloads: 0,
            stopped: false,
            response_buf: Vec::new(),
            stop_record: StopRecord::default(),
        })
    }

    /// The same series, noting in `stop_record` why it stopped, until a reload runs it again.
    #[must_use]
    pub fn with_stop_record(self, stop_record: StopRecord) -> Self {
        Self {
            stop_record,
            ..self
        }
    }

    /// The kind of series the plugin draws: its id.
    #[must_use]
    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// The [`Limits`] this series starts and reloads instances with, including its memory limit.
    #[must_use]
    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// What the last Bind returned, or `None` before one, after one failed, or while stopped.
    #[must_use]
    pub fn bound(&self) -> Option<&Bound> {
        self.bound.as_ref()
    }

    /// The error of the call that failed in the plugin, if one did since the last start or
    /// reload.
    #[must_use]
    pub fn failed(&self) -> Option<&PluginError> {
        self.failed.as_ref()
    }

    /// How many automatic reloads have run for this series in this session, up to
    /// [`MAX_SERIES_RELOADS`]. Reset by [`user_reload`](Self::user_reload).
    #[must_use]
    pub fn reloads(&self) -> u32 {
        self.reloads
    }

    /// Whether the series stopped after [`MAX_SERIES_RELOADS`] reloads and won't bind, feed or
    /// draw until [`user_reload`](Self::user_reload) reloads it.
    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    /// Binds the series with `settings`, encoded as the graph holds them, and checks
    /// `outputs`, the schemas of the outputs bound to its inputs, against what it reads.
    ///
    /// The host binds a series when it is added, when its settings change and after a reload.
    /// A series whose outputs don't fit isn't drawn until they do; [`Binding::outputs_fit`] says why.
    ///
    /// # Errors
    ///
    /// [`SeriesCallError::ReloadLimit`] while stopped after [`MAX_SERIES_RELOADS`] reloads, or
    /// the [`SeriesCallError`] of the call. The series then has nothing bound and isn't drawn.
    pub fn bind(
        &mut self,
        settings: &[u8],
        outputs: &[Schema],
    ) -> Result<Binding, SeriesCallError> {
        if self.stopped {
            return Err(SeriesCallError::ReloadLimit);
        }
        let previous = self.bound.take();
        let response = self.ask(encode_bind(settings))?;
        let Response::Bound(bound) = response else {
            return Err(wrong_answer("Bind", &response));
        };
        let new_inputs = previous.is_none_or(|previous| previous.inputs != bound.inputs);
        self.outputs_fit = bound.check(outputs);
        let outputs_fit = self.outputs_fit.clone();
        self.bound = Some(bound);
        Ok(Binding {
            new_inputs,
            outputs_fit,
        })
    }

    /// Checks `outputs` against what the series reads, after an edit that changed the outputs
    /// bound to it or their schemas, and keeps the answer for the next draws.
    ///
    /// # Errors
    ///
    /// [`Unfit`] if they don't give what the last Bind read. With no Bind, everything fits.
    pub fn check(&mut self, outputs: &[Schema]) -> Result<(), Unfit> {
        self.outputs_fit = self
            .bound
            .as_ref()
            .map_or(Ok(()), |bound| bound.check(outputs));
        self.outputs_fit.clone()
    }

    /// Feeds the plugin the changes on each input since the last Feed, one list per input in
    /// the order the last Bind gave them, as [`Graph::take_series_changes`] returns them. Each
    /// change carries only the key and the columns Bind declared for its input. Lists with no
    /// changes send nothing.
    ///
    /// Any [`Change::Reset`] crosses in Feeds of at most [`MAX_RESET_FEED_BYTES`] bytes each:
    /// the first a `Change::Reset` and the rest `Change::Revise`s of no rows at the end, each
    /// with the fuel of one call (ADR 0065).
    ///
    /// [`Graph::take_series_changes`]: achart_core::Graph::take_series_changes
    ///
    /// # Errors
    ///
    /// [`SeriesCallError::ReloadLimit`] while stopped, [`SeriesCallError::Unbound`] with nothing
    /// bound, [`SeriesCallError::Lists`] for another number of lists than the series reads,
    /// [`SeriesCallError::ResetTooLarge`] if a single row or empty reset exceeds
    /// [`MAX_RESET_FEED_BYTES`], and the [`SeriesCallError`] of the call. After a failed Feed
    /// the host doesn't know what the plugin's copies hold, so it calls
    /// [`Graph::reset_series`](achart_core::Graph::reset_series) (or uses
    /// [`feed_series`](Self::feed_series)), and the next Feed is a reset of every input. Until
    /// then the series hits no row.
    pub fn feed(&mut self, inputs: &[Vec<Change>]) -> Result<(), SeriesCallError> {
        if self.stopped {
            return Err(SeriesCallError::ReloadLimit);
        }
        let bound = self.bound.as_ref().ok_or(SeriesCallError::Unbound)?;
        if inputs.len() != bound.inputs.len() {
            return Err(SeriesCallError::Lists {
                reads: bound.inputs.len(),
                fed: inputs.len(),
            });
        }
        if inputs.iter().all(Vec::is_empty) {
            return Ok(());
        }
        let projected: Vec<Vec<Change>> = inputs
            .iter()
            .zip(&bound.inputs)
            .map(|(changes, schema)| {
                changes
                    .iter()
                    .map(|change| project(change, schema))
                    .collect()
            })
            .collect();
        let main_rows = inputs.first().map_or(self.main_rows, |changes| {
            rows_after(self.main_rows, changes)
        });
        // Until every Feed succeeds, the plugin's copies are unknown, and no row is safe to hit.
        self.main_rows = 0;
        if has_reset(&projected) {
            self.send_with_resets(&projected, MAX_RESET_FEED_BYTES)?;
        } else {
            let bytes = encode_feed(&projected).map_err(|_too_large| SeriesCallError::TooLarge)?;
            self.send_feed(&bytes)?;
        }
        self.main_rows = main_rows;
        Ok(())
    }

    /// Takes the changes queued for series `id` in `graph` and feeds them to the plugin as
    /// [`feed`](Self::feed) does.
    ///
    /// If the Feed fails for any reason — a plugin error, an answer that doesn't decode, a trap,
    /// running out of fuel, an oversized reset row, or a stopped or unbound series — calls
    /// [`Graph::reset_series`] so the next Feed is a reset of every input (ADR 0065).
    ///
    /// # Errors
    ///
    /// [`SeriesCallError::NoSuchSeries`] if `graph` has no series `id`, or the
    /// [`SeriesCallError`] of [`feed`](Self::feed).
    pub fn feed_series(&mut self, graph: &mut Graph, id: SeriesId) -> Result<(), SeriesCallError> {
        let Some(changes) = graph.take_series_changes(id) else {
            return Err(SeriesCallError::NoSuchSeries(id));
        };
        if let Err(error) = self.feed(&changes) {
            graph.reset_series(id);
            return Err(error);
        }
        Ok(())
    }

    /// Draws the series' rows on `frame` with `settings`, encoded as the graph holds them, and
    /// returns its commands and the shapes a pointer may hit. The host drops each shape whose
    /// row is at or past the main input's length.
    ///
    /// On a session-time frame, the host cuts the sessions with `Sessions::between` from one
    /// list it keeps for the chart's life, extended with `Sessions::with_origin` when older
    /// history loads, so session time keeps its origin and a series' merged marks hold still
    /// while the view pans. The list must start from an origin far enough before its first
    /// open to leave room for the older sessions' open time.
    ///
    /// # Errors
    ///
    /// [`SeriesCallError::ReloadLimit`] while stopped, [`SeriesCallError::Unbound`] with nothing
    /// bound, [`SeriesCallError::Unfit`] if the outputs don't give what it reads, and the
    /// [`SeriesCallError`] of the call.
    pub fn draw(&mut self, settings: &[u8], frame: &Frame) -> Result<Drawn, SeriesCallError> {
        if self.stopped {
            return Err(SeriesCallError::ReloadLimit);
        }
        if self.bound.is_none() {
            return Err(SeriesCallError::Unbound);
        }
        self.outputs_fit.clone().map_err(SeriesCallError::Unfit)?;
        let response = self.ask(encode_draw_series(settings, frame))?;
        let Response::SeriesDrawn(mut drawn) = response else {
            return Err(wrong_answer("Draw series", &response));
        };
        drawn.shapes.retain(|shape| shape.row < self.main_rows);
        Ok(drawn)
    }

    /// Reloads the series automatically after a failure: starts a fresh instance of `module`
    /// under this series' [`Limits`], resets series `id` in `graph`, binds it with its graph
    /// settings and schemas, and feeds it a chunked reset when its outputs fit (ADR 0065).
    ///
    /// Allows up to [`MAX_SERIES_RELOADS`] (3) automatic reloads in a session. Once that many
    /// have run, marks the series stopped, clears its binding and returns
    /// [`SeriesCallError::ReloadLimit`]; the series stops drawing until
    /// [`user_reload`](Self::user_reload) reloads it.
    ///
    /// # Errors
    ///
    /// [`SeriesCallError::ReloadLimit`] once [`MAX_SERIES_RELOADS`] automatic reloads have
    /// already run, [`SeriesCallError::NoSuchSeries`] if `graph` has no series `id`, or the
    /// [`SeriesCallError`] of instantiating, binding or feeding the new instance.
    pub fn reload<R>(
        &mut self,
        runtime: &R,
        module: &R::Module,
        graph: &mut Graph,
        id: SeriesId,
    ) -> Result<Binding, SeriesCallError>
    where
        R: Runtime<Plugin<NoHostCalls> = P>,
    {
        if self.reloads == MAX_SERIES_RELOADS {
            self.stopped = true;
            self.bound = None;
            self.main_rows = 0;
            return Err(SeriesCallError::ReloadLimit);
        }
        let spec = series_spec(graph, id)?;
        self.reloads += 1;
        self.restart_and_feed(runtime, module, graph, &spec)
    }

    /// Reloads the series at the user's request, clearing the session reload counter and
    /// resuming a series stopped at [`MAX_SERIES_RELOADS`] (ADR 0065).
    ///
    /// Starts a fresh instance of `module` under this series' [`Limits`], resets series `id` in
    /// `graph`, binds it with its graph settings and schemas, and feeds it a chunked reset when
    /// its outputs fit.
    ///
    /// # Errors
    ///
    /// [`SeriesCallError::NoSuchSeries`] if `graph` has no series `id` (leaving reload state
    /// unchanged), or the [`SeriesCallError`] of instantiating, binding or feeding the new
    /// instance.
    pub fn user_reload<R>(
        &mut self,
        runtime: &R,
        module: &R::Module,
        graph: &mut Graph,
        id: SeriesId,
    ) -> Result<Binding, SeriesCallError>
    where
        R: Runtime<Plugin<NoHostCalls> = P>,
    {
        let spec = series_spec(graph, id)?;
        self.reloads = 0;
        self.stopped = false;
        self.restart_and_feed(runtime, module, graph, &spec)
    }

    /// Replaces the plugin instance, resets `spec.id` in `graph`, binds it, and feeds it a reset
    /// when its bound outputs fit.
    fn restart_and_feed<R>(
        &mut self,
        runtime: &R,
        module: &R::Module,
        graph: &mut Graph,
        spec: &SeriesSpec,
    ) -> Result<Binding, SeriesCallError>
    where
        R: Runtime<Plugin<NoHostCalls> = P>,
    {
        self.bound = None;
        self.outputs_fit = Ok(());
        self.main_rows = 0;
        graph.reset_series(spec.id);
        match runtime.instantiate(module, self.limits, NoHostCalls) {
            Ok(plugin) => {
                self.plugin = plugin;
                self.failed = None;
                self.stop_record.clear();
            }
            Err(error) => {
                self.stop_record.note_error(&error);
                self.failed = Some(error.clone());
                return Err(SeriesCallError::Failed(error));
            }
        }
        let binding = self.bind(&spec.settings, &spec.outputs)?;
        if binding.outputs_fit.is_ok() {
            self.feed_series(graph, spec.id)?;
        }
        Ok(binding)
    }

    /// Sends changes when at least one input has a reset, walking each input in order.
    fn send_with_resets(
        &mut self,
        projected: &[Vec<Change>],
        max_bytes: usize,
    ) -> Result<(), SeriesCallError> {
        let inputs_len = projected.len();
        for (input, changes) in projected.iter().enumerate() {
            self.send_input_with_resets(inputs_len, input, changes, max_bytes)?;
        }
        Ok(())
    }

    /// Sends one input's changes, batching non-reset changes and splitting every reset into
    /// chunks of at most `max_bytes` bytes.
    fn send_input_with_resets(
        &mut self,
        inputs_len: usize,
        input: usize,
        changes: &[Change],
        max_bytes: usize,
    ) -> Result<(), SeriesCallError> {
        let mut pending_start = 0;
        for (index, change) in changes.iter().enumerate() {
            let Change::Reset(dataset) = change else {
                continue;
            };
            if let Some(pending) = changes.get(pending_start..index) {
                self.send_pending(inputs_len, input, pending)?;
            }
            let target = ResetTarget {
                inputs_len,
                input,
                dataset,
            };
            self.send_reset(target, max_bytes)?;
            pending_start = index + 1;
        }
        if let Some(pending) = changes.get(pending_start..) {
            self.send_pending(inputs_len, input, pending)?;
        }
        Ok(())
    }

    /// Sends a slice of non-reset changes for one input when it isn't empty.
    fn send_pending(
        &mut self,
        inputs_len: usize,
        input: usize,
        pending: &[Change],
    ) -> Result<(), SeriesCallError> {
        if pending.is_empty() {
            return Ok(());
        }
        let bytes = encode_input_changes(inputs_len, input, pending)?;
        self.send_feed(&bytes)
    }

    /// Sends `target`'s reset in Feeds of at most `max_bytes` bytes each: the first a `Reset`
    /// and the rest `Revise`s of no rows at the end.
    fn send_reset(
        &mut self,
        target: ResetTarget<'_>,
        max_bytes: usize,
    ) -> Result<(), SeriesCallError> {
        let total = target.dataset.row_count();
        if total == 0 {
            let bytes = encode_reset_chunk(target, 0..0)?;
            if bytes.len() > max_bytes {
                return Err(SeriesCallError::ResetTooLarge(bytes.len()));
            }
            return self.send_feed(&bytes);
        }
        let mut start = 0;
        while start < total {
            let (end, bytes) = next_reset_chunk(target, start, max_bytes)?;
            self.send_feed(&bytes)?;
            start = end;
        }
        Ok(())
    }

    /// Sends one encoded Feed request and checks that the plugin answered `Fed`.
    fn send_feed(&mut self, request: &[u8]) -> Result<(), SeriesCallError> {
        let response = self.ask_encoded(request)?;
        let Response::Fed = response else {
            return Err(wrong_answer("Feed", &response));
        };
        Ok(())
    }

    /// Sends `request` and returns the plugin's answer, or why there is none.
    fn ask(&mut self, request: Result<Vec<u8>, TooLarge>) -> Result<Response, SeriesCallError> {
        let request = request.map_err(|_too_large| SeriesCallError::TooLarge)?;
        self.ask_encoded(&request)
    }

    /// Sends already-encoded `request` and decodes the plugin's answer.
    fn ask_encoded(&mut self, request: &[u8]) -> Result<Response, SeriesCallError> {
        if let Some(error) = &self.failed {
            return Err(SeriesCallError::Failed(error.clone()));
        }
        self.call_into(request).map_err(|error| {
            self.stop_record.note_error(&error);
            self.failed = Some(error.clone());
            SeriesCallError::Failed(error)
        })?;
        match Response::decode(&self.response_buf) {
            Ok(Response::Error(message)) => Err(SeriesCallError::Plugin(message)),
            Ok(response) => Ok(response),
            Err(error) => Err(SeriesCallError::Answer(format!(
                "couldn't decode the plugin's answer: {error}"
            ))),
        }
    }

    /// Runs `request` through the plugin's `call` export on a fresh tank of fuel, writing the
    /// raw answer into `self.response_buf`.
    fn call_into(&mut self, request: &[u8]) -> Result<(), PluginError> {
        self.plugin.set_fuel(self.fuel)?;
        call_export_into(&mut self.plugin, request, &mut self.response_buf)
    }
}

/// Reads series `id`'s settings and bound outputs' schemas from `graph`.
fn series_spec(graph: &Graph, id: SeriesId) -> Result<SeriesSpec, SeriesCallError> {
    let Some(series) = graph.series(id) else {
        return Err(SeriesCallError::NoSuchSeries(id));
    };
    let outputs = series
        .inputs
        .iter()
        .map(|&port| graph.output_schema(port).cloned())
        .collect::<Option<Vec<Schema>>>()
        .unwrap_or_default();
    Ok(SeriesSpec {
        id,
        settings: series.settings.clone(),
        outputs,
    })
}

/// What a successful [`PluginSeries::bind`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
#[must_use = "new inputs need a reset, and inputs that don't fit a report"]
pub struct Binding {
    /// Whether the series reads other inputs than before, or is bound for the first time. Its
    /// copies then hold other columns than it reads, so the host calls
    /// [`Graph::reset_series`](achart_core::Graph::reset_series) before the next Feed.
    pub new_inputs: bool,
    /// Whether the bound outputs give what the series reads. The host reports a series whose
    /// outputs don't fit and doesn't draw it.
    pub outputs_fit: Result<(), Unfit>,
}

/// Why a call to a [`PluginSeries`] failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SeriesCallError {
    /// The plugin answered with this error. Only this call failed.
    Plugin(String),
    /// The plugin's answer didn't decode, such as one naming a theme token this host doesn't
    /// know, or answered another request. Only this call failed.
    Answer(String),
    /// The call failed in the plugin: a trap, running out of fuel, or a buffer that breaks the
    /// ABI. Every later call fails with it too, and the host reloads the plugin.
    Failed(PluginError),
    /// The request has a list or bytes longer than `u32::MAX`, which the ABI can't carry.
    TooLarge,
    /// One row of a reset, or an empty reset, encoded to this many bytes, more than
    /// [`MAX_RESET_FEED_BYTES`]. Only this Feed failed.
    ResetTooLarge(usize),
    /// The series already reloaded [`MAX_SERIES_RELOADS`] times in this session, so the host
    /// stopped it and draws nothing until [`PluginSeries::user_reload`] reloads it.
    ReloadLimit,
    /// The graph has no series with this id.
    NoSuchSeries(SeriesId),
    /// Nothing is bound: no Bind succeeded since the series started or the last one failed.
    Unbound,
    /// The outputs bound to the series don't give what it reads.
    Unfit(Unfit),
    /// A Feed had `fed` lists of changes, but the series reads `reads` inputs.
    Lists {
        /// How many inputs the series reads.
        reads: usize,
        /// How many lists of changes the Feed had.
        fed: usize,
    },
}

impl fmt::Display for SeriesCallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Plugin(message) | Self::Answer(message) => f.write_str(message),
            Self::Failed(error) => write!(f, "{error}"),
            Self::TooLarge => f.write_str("the request is too large for the ABI"),
            Self::ResetTooLarge(bytes) => write!(
                f,
                "a reset chunk takes {bytes} bytes, more than the {MAX_RESET_FEED_BYTES} a Feed \
                 may carry"
            ),
            Self::ReloadLimit => write!(
                f,
                "the series failed again after {MAX_SERIES_RELOADS} reloads; reload it to try \
                 again"
            ),
            Self::NoSuchSeries(id) => write!(f, "the graph has no {id}"),
            Self::Unbound => f.write_str("the series isn't bound"),
            Self::Unfit(unfit) => write!(f, "{unfit}"),
            Self::Lists { reads, fed } => {
                let inputs = if *reads == 1 { "input" } else { "inputs" };
                write!(
                    f,
                    "the series reads {reads} {inputs}, but the Feed had changes for {fed}"
                )
            }
        }
    }
}

impl core::error::Error for SeriesCallError {}

/// The host side of a series plugin's `achart::host_call` import, which refuses every call: a
/// series makes no host calls, so its rows can't leave the app (ADR 0065).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoHostCalls;

impl HostCall for NoHostCalls {
    fn host_call(
        &mut self,
        plugin: &mut dyn Plugin,
        ptr: u32,
        len: u32,
    ) -> Result<u64, PluginError> {
        // The host frees the request, as for any host call, without reading it.
        let request = Region { ptr, len };
        if len > 0 && check_inside_memory(plugin, request).is_ok() {
            plugin.call("free", &[ptr.into(), len.into()])?;
        }
        let refusal = HostResponse::Error(HostError {
            kind: ErrorKind::Denied,
            message: "a series makes no host calls".into(),
        });
        let bytes = refusal
            .encode()
            .map_err(|error| PluginError::Abi(error.to_string()))?;
        Ok(copy_in(plugin, &bytes)?.pack())
    }
}

/// The error for an answer of the wrong kind to `request`.
fn wrong_answer(request: &str, answer: &Response) -> SeriesCallError {
    SeriesCallError::Answer(format!(
        "the plugin answered {request} with {}",
        crate::tool::answer_name(answer)
    ))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod limits_tests;
