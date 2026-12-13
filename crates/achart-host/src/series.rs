//! Runs a series plugin, which keeps a copy of its inputs' rows and draws them on a frame
//! (ADR 0065).

use achart_abi::{
    ErrorKind, HostError, HostResponse, Response, TooLarge, encode_bind, encode_draw_series,
    encode_feed,
};
use achart_core::{Change, Dataset, Schema};
use achart_series::{Bound, Drawn, Unfit};
use achart_tools::Frame;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use crate::memory::check_inside_memory;
use crate::node::call_export;
use crate::{HostCall, Limits, Plugin, PluginError, Region, Runtime, copy_in};

/// A series plugin's instance: one per series in the graph, answering Bind, Feed and Draw
/// series (ADR 0065).
///
/// Each call is one request to the plugin's `call` export and starts with the same `fuel`, so a
/// series that loops stops at the same point every time. The plugin's own error, and an answer
/// that doesn't decode or answers another request, fail only that call. A failed call (a trap,
/// running out of fuel or a broken buffer) may leave the plugin's memory half changed, so every
/// later call fails with the same [`SeriesCallError::Failed`], and the app loads the plugin
/// again: a new instance, bound and fed a reset.
///
/// The instance answers every host call the plugin makes with a refusal ([`NoHostCalls`]), so
/// the rows it reads can't leave the app.
#[derive(Debug)]
pub struct PluginSeries<P> {
    plugin: P,
    kind: String,
    fuel: u64,
    /// What the last Bind returned, or `None` before one or after one failed.
    bound: Option<Bound>,
    /// Whether the bound outputs give what `bound` reads, as the last check found.
    outputs_fit: Result<(), Unfit>,
    /// The rows of the plugin's copy of the main input, as the Feeds left it.
    main_rows: usize,
    /// The call that failed, after which the plugin isn't called again.
    failed: Option<PluginError>,
}

impl<P: Plugin> PluginSeries<P> {
    /// Starts an instance of `module` under `limits` as a series of `kind`, giving each call
    /// `fuel`. The plugin's host calls are refused.
    ///
    /// An app passes the plugin's id as `kind`, after checking that its manifest has the
    /// `series` role. Nothing is sent to the plugin until the host binds it.
    ///
    /// # Errors
    ///
    /// The runtime's error if the module can't be started.
    pub fn start<R>(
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
            fuel,
            bound: None,
            outputs_fit: Ok(()),
            main_rows: 0,
            failed: None,
        })
    }

    /// The kind of series the plugin draws: its id.
    #[must_use]
    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// What the last Bind returned, or `None` before one or after one failed.
    #[must_use]
    pub fn bound(&self) -> Option<&Bound> {
        self.bound.as_ref()
    }

    /// Binds the series with `settings`, encoded as the graph holds them, and checks
    /// `outputs`, the schemas of the outputs bound to its inputs, against what it reads.
    ///
    /// The host binds a series when it is added, when its settings change and after a reload.
    /// A series whose outputs don't fit isn't drawn until they do; [`Binding::outputs_fit`] says why.
    ///
    /// # Errors
    ///
    /// The [`SeriesCallError`] of the call. The series then has nothing bound and isn't drawn.
    pub fn bind(
        &mut self,
        settings: &[u8],
        outputs: &[Schema],
    ) -> Result<Binding, SeriesCallError> {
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
    /// [`Graph::take_series_changes`]: achart_core::Graph::take_series_changes
    ///
    /// # Errors
    ///
    /// [`SeriesCallError::Unbound`] with nothing bound, [`SeriesCallError::Lists`] for another
    /// number of lists than the series reads, and the [`SeriesCallError`] of the call. After a
    /// failed Feed the host doesn't know what the plugin's copies hold, so it calls
    /// [`Graph::reset_series`](achart_core::Graph::reset_series), and the next Feed is a reset
    /// of every input. Until then the series hits no row.
    pub fn feed(&mut self, inputs: &[Vec<Change>]) -> Result<(), SeriesCallError> {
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
        // Until a Feed succeeds, the plugin's copies are unknown, and no row is safe to hit.
        self.main_rows = 0;
        let response = self.ask(encode_feed(&projected))?;
        let Response::Fed = response else {
            return Err(wrong_answer("Feed", &response));
        };
        self.main_rows = main_rows;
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
    /// [`SeriesCallError::Unbound`] with nothing bound, [`SeriesCallError::Unfit`] if the
    /// outputs don't give what it reads, and the [`SeriesCallError`] of the call.
    pub fn draw(&mut self, settings: &[u8], frame: &Frame) -> Result<Drawn, SeriesCallError> {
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

    /// Sends `request` and returns the plugin's answer, or why there is none.
    fn ask(&mut self, request: Result<Vec<u8>, TooLarge>) -> Result<Response, SeriesCallError> {
        if let Some(error) = &self.failed {
            return Err(SeriesCallError::Failed(error.clone()));
        }
        let request = request.map_err(|_too_large| SeriesCallError::TooLarge)?;
        let answer = self.call(&request).map_err(|error| {
            self.failed = Some(error.clone());
            SeriesCallError::Failed(error)
        })?;
        match Response::decode(&answer) {
            Ok(Response::Error(message)) => Err(SeriesCallError::Plugin(message)),
            Ok(response) => Ok(response),
            Err(error) => Err(SeriesCallError::Answer(format!(
                "couldn't decode the plugin's answer: {error}"
            ))),
        }
    }

    /// Runs `request` through the plugin's `call` export on a fresh tank of fuel.
    fn call(&mut self, request: &[u8]) -> Result<Vec<u8>, PluginError> {
        self.plugin.set_fuel(self.fuel)?;
        call_export(&mut self.plugin, request)
    }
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
    /// ABI. Every later call fails with it too, and the app loads the plugin again.
    Failed(PluginError),
    /// The request has a list or bytes longer than `u32::MAX`, which the ABI can't carry.
    TooLarge,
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

/// `change` with only the key and the columns `schema` names, as a Feed carries it.
fn project(change: &Change, schema: &Schema) -> Change {
    let keep = |dataset: &Dataset| project_dataset(dataset, schema);
    match change {
        Change::Reset(dataset) => Change::Reset(keep(dataset)),
        Change::Append(rows) => Change::Append(keep(rows)),
        Change::UpdateLast(row) => Change::UpdateLast(keep(row)),
        Change::Revise { rows, with } => Change::Revise {
            rows: rows.clone(),
            with: keep(with),
        },
    }
}

fn project_dataset(dataset: &Dataset, schema: &Schema) -> Dataset {
    let key = dataset.key().map(|key| key.name.as_str());
    let columns = dataset
        .columns()
        .iter()
        .filter(|column| {
            Some(column.name.as_str()) == key
                || schema.columns.iter().any(|spec| spec.name == column.name)
        })
        .cloned()
        .collect();
    // Columns of a valid dataset, its key among them, make a valid dataset again, so the
    // fallback, which sends every column, never runs.
    Dataset::new(columns, key).unwrap_or_else(|_never| dataset.clone())
}

/// The rows of a dataset of `rows` once `changes` are applied, without applying them.
fn rows_after(rows: usize, changes: &[Change]) -> usize {
    changes.iter().fold(rows, |rows, change| match change {
        Change::Reset(dataset) => dataset.row_count(),
        Change::Append(added) => rows.saturating_add(added.row_count()),
        Change::UpdateLast(_) => rows,
        Change::Revise {
            rows: replaced,
            with,
        } => rows
            .saturating_sub(replaced.len())
            .saturating_add(with.row_count()),
    })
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
