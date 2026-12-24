//! Runtime-agnostic replay engine for single-node [`Recording`]s (#262, ADR 0074).
//!
//! Runs a compiled module on any [`Runtime`] using fuel only (no deadlines, no app, no network),
//! feeds every recorded `Init`, `OutputsFor` and `Update` step back to the module, answers its
//! synchronous host calls from the recording, enforces store-read markers unless store contents
//! were supplied, and verifies every step's output hashes against the recording.

use achart_abi::manifest::Role;
use achart_abi::{
    CallResult, CallValue, HostRequest, HostResponse, Request, Response, encode_init,
    encode_outputs_for,
};
use achart_core::{Change, Dataset, NodeError, Rng};
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::fmt;

use crate::node::exchange;
use crate::services::read_request;
use crate::{HostCall, Limits, Plugin, PluginError, Region, Runtime, StopRecord, copy_in};

use super::hash::{changes_hash, dataset_hash, outputs_hash};
use super::{
    HostCallKind, PortHash, RecordedCallResult, RecordedHostCall, RecordedOutputsFor, RecordedStep,
    Recording, StepOutcome, StoreReadMarker, host_call_kind,
};

/// Default linear memory cap for replaying a recording: 64 MiB.
pub const DEFAULT_REPLAY_MEMORY_BYTES: usize = 64 * 1024 * 1024;

/// Default instantiation fuel for replaying a recording (before per-request fuel applies).
pub const DEFAULT_REPLAY_START_FUEL: u64 = 1_000_000;

/// Options controlling how [`replay_node`] instantiates and runs a recorded module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayOptions {
    /// Linear memory limit in bytes for the replayed instance (default: 64 MiB).
    pub memory_bytes: usize,
    /// Fuel for instantiating the module's start function (default: `1_000_000`).
    pub start_fuel: u64,
    /// Optional initial plugin store contents for resolving [`StoreReadMarker`]s (ADR 0074).
    ///
    /// When `None`, replay stops cleanly at the first recorded store-read marker with
    /// [`NodeReplayError::RedactedStoreRead`]. When `Some`, store reads resolve against a working
    /// copy of this map updated by `storage.set` and `storage.delete` calls during replay.
    pub store: Option<BTreeMap<String, Vec<u8>>>,
}

impl Default for ReplayOptions {
    fn default() -> Self {
        Self {
            memory_bytes: DEFAULT_REPLAY_MEMORY_BYTES,
            start_fuel: DEFAULT_REPLAY_START_FUEL,
            store: None,
        }
    }
}

impl ReplayOptions {
    /// Default replay options carrying `store` as the plugin's initial store contents.
    #[must_use]
    pub fn with_store(store: BTreeMap<String, Vec<u8>>) -> Self {
        Self {
            store: Some(store),
            ..Self::default()
        }
    }
}

/// Summary returned when a replayed module matches every step of a [`Recording`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayReport {
    /// Number of update steps replayed.
    pub steps: usize,
    /// Combined DESIGN §7 FNV-1a output hash of the replayed node's final outputs.
    pub outputs_hash: u64,
    /// Per-port DESIGN §7 FNV-1a output hashes after the final step (`None` if empty).
    pub port_hashes: Vec<Option<u64>>,
}

/// Which phase of a replay was running when an error occurred.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplayPhase {
    /// Module instantiation and `Init`.
    Init,
    /// An `OutputsFor` call before `before_step`.
    OutputsFor {
        /// Zero-based index into [`Recording::outputs_for`].
        call: usize,
        /// Zero-based index of the step that followed this call.
        before_step: usize,
    },
    /// Zero-based update step index in [`Recording::steps`].
    Step(usize),
}

impl fmt::Display for ReplayPhase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Init => f.write_str("Init"),
            Self::OutputsFor { call, before_step } => {
                write!(f, "OutputsFor #{call} (before step {before_step})")
            }
            Self::Step(step) => write!(f, "step {step}"),
        }
    }
}

/// Why replaying a [`Recording`] against a module failed or diverged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeReplayError {
    /// The module's binary, manifest, role, or settings schema failed validation before `Init`.
    Module(String),
    /// The plugin trapped, ran out of fuel, or broke the ABI during `phase`.
    Plugin {
        /// Phase that failed.
        phase: ReplayPhase,
        /// Failure detail.
        message: String,
    },
    /// The replayed module declared a different number of input or output ports in `Init`.
    PortsMismatch {
        /// Recorded input port count.
        recorded_inputs: usize,
        /// Actual input port count declared by the module.
        actual_inputs: usize,
        /// Recorded output port count.
        recorded_outputs: usize,
        /// Actual output port count declared by the module.
        actual_outputs: usize,
    },
    /// The module's `OutputsFor` result differed from the recording.
    OutputsForMismatch {
        /// Zero-based index into [`Recording::outputs_for`].
        call: usize,
        /// Zero-based index of the step that followed this call.
        before_step: usize,
    },
    /// Replay hit a redacted store-read marker without caller-supplied store contents (ADR 0074).
    RedactedStoreRead {
        /// Zero-based step index that delivers the store read's result.
        step: usize,
        /// The storage key that was read.
        key: String,
        /// Byte length of the value returned during recording, or `None` if the key was absent.
        len: Option<usize>,
    },
    /// The module made a synchronous non-log host call that didn't match the recording.
    UnexpectedHostCall {
        /// Phase that made the unexpected call.
        phase: ReplayPhase,
        /// Zero-based index of the non-log host call in that phase.
        call_index: usize,
        /// Recorded call kind at `call_index`, or `None` if no more host calls were recorded.
        expected: Option<HostCallKind>,
        /// Actual host call kind made by the module.
        actual: HostCallKind,
    },
    /// The module finished `phase` without making all recorded synchronous host calls.
    MissingHostCall {
        /// Phase that ended with unconsumed recorded host calls.
        phase: ReplayPhase,
        /// Zero-based index of the first omitted non-log host call in that phase.
        call_index: usize,
        /// Recorded call kind that was not made.
        expected: HostCallKind,
    },
    /// The module's outputs diverged from the recording at `(step, port)`.
    OutputDiverged {
        /// Zero-based index of the first diverging step.
        step: usize,
        /// Zero-based index of the first diverging output port on that step.
        port: usize,
        /// Recorded output state/hash on that port.
        recorded: PortHash,
        /// Actual DESIGN §7 output hash on that port (`None` if empty).
        actual: Option<u64>,
    },
    /// The module's `Context::update_again` request differed from the recording on `step`.
    UpdateAgainMismatch {
        /// Zero-based step index.
        step: usize,
        /// Whether the recorded step requested another update.
        recorded: bool,
        /// Whether the replayed module requested another update.
        actual: bool,
    },
    /// One side returned changes and the other returned an error, or error messages differed.
    OutcomeMismatch {
        /// Zero-based step index.
        step: usize,
        /// `None` if the recording succeeded, or `Some(message)` if it failed.
        recorded_error: Option<String>,
        /// `None` if the replayed module succeeded, or `Some(message)` if it failed.
        actual_error: Option<String>,
    },
    /// Applying a change returned by the replayed module to its output cache failed.
    InvalidOutputChange {
        /// Zero-based step index.
        step: usize,
        /// Zero-based output port index.
        port: usize,
        /// Why applying the change failed.
        message: String,
    },
    /// Reading or decoding a recording failed.
    Recording(String),
}

impl fmt::Display for NodeReplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Module(message) => write!(f, "module error: {message}"),
            Self::Plugin { phase, message } => write!(f, "{phase}: {message}"),
            Self::PortsMismatch { .. } | Self::OutputsForMismatch { .. } => {
                format_schema_error(f, self)
            }
            Self::RedactedStoreRead { step, key, len } => format_store_read(f, *step, key, *len),
            Self::UnexpectedHostCall {
                phase,
                call_index,
                expected,
                actual,
            } => format_unexpected_call(f, *phase, *call_index, *expected, *actual),
            Self::MissingHostCall {
                phase,
                call_index,
                expected,
            } => write!(
                f,
                "{phase}: missing recorded host call #{call_index} (`{expected}`)"
            ),
            Self::OutputDiverged {
                step,
                port,
                recorded,
                actual,
            } => format_diverged(f, *step, *port, *recorded, *actual),
            Self::UpdateAgainMismatch {
                step,
                recorded,
                actual,
            } => write!(
                f,
                "step {step}: update_again mismatch (recorded {recorded}, actual {actual})"
            ),
            Self::OutcomeMismatch { .. } | Self::InvalidOutputChange { .. } => {
                format_step_error(f, self)
            }
            Self::Recording(message) => write!(f, "recording error: {message}"),
        }
    }
}

impl core::error::Error for NodeReplayError {}

fn format_schema_error(f: &mut fmt::Formatter<'_>, error: &NodeReplayError) -> fmt::Result {
    match error {
        NodeReplayError::PortsMismatch {
            recorded_inputs,
            actual_inputs,
            recorded_outputs,
            actual_outputs,
        } => write!(
            f,
            "Init ports mismatch: recorded {recorded_inputs} inputs and {recorded_outputs} \
             outputs, got {actual_inputs} inputs and {actual_outputs} outputs"
        ),
        NodeReplayError::OutputsForMismatch { call, before_step } => write!(
            f,
            "OutputsFor #{call} (before step {before_step}): derived output schemas differed from \
             the recording"
        ),
        NodeReplayError::Module(_)
        | NodeReplayError::Plugin { .. }
        | NodeReplayError::RedactedStoreRead { .. }
        | NodeReplayError::UnexpectedHostCall { .. }
        | NodeReplayError::MissingHostCall { .. }
        | NodeReplayError::OutputDiverged { .. }
        | NodeReplayError::UpdateAgainMismatch { .. }
        | NodeReplayError::OutcomeMismatch { .. }
        | NodeReplayError::InvalidOutputChange { .. }
        | NodeReplayError::Recording(_) => Ok(()),
    }
}

fn format_step_error(f: &mut fmt::Formatter<'_>, error: &NodeReplayError) -> fmt::Result {
    match error {
        NodeReplayError::OutcomeMismatch {
            step,
            recorded_error,
            actual_error,
        } => write!(
            f,
            "step {step}: outcome mismatch (recorded {recorded_error:?}, actual {actual_error:?})"
        ),
        NodeReplayError::InvalidOutputChange {
            step,
            port,
            message,
        } => write!(
            f,
            "step {step}, output port {port}: invalid output change: {message}"
        ),
        NodeReplayError::Module(_)
        | NodeReplayError::Plugin { .. }
        | NodeReplayError::PortsMismatch { .. }
        | NodeReplayError::OutputsForMismatch { .. }
        | NodeReplayError::RedactedStoreRead { .. }
        | NodeReplayError::UnexpectedHostCall { .. }
        | NodeReplayError::MissingHostCall { .. }
        | NodeReplayError::OutputDiverged { .. }
        | NodeReplayError::UpdateAgainMismatch { .. }
        | NodeReplayError::Recording(_) => Ok(()),
    }
}

fn format_store_read(
    f: &mut fmt::Formatter<'_>,
    step: usize,
    key: &str,
    len: Option<usize>,
) -> fmt::Result {
    match len {
        Some(bytes) => write!(
            f,
            "step {step}: hit redacted store read for key `{key}` ({bytes} bytes); supply store \
             contents to replay"
        ),
        None => write!(
            f,
            "step {step}: hit redacted store read for key `{key}` (missing); supply store \
             contents to replay"
        ),
    }
}

fn format_unexpected_call(
    f: &mut fmt::Formatter<'_>,
    phase: ReplayPhase,
    call_index: usize,
    expected: Option<HostCallKind>,
    actual: HostCallKind,
) -> fmt::Result {
    match expected {
        Some(expected) => write!(
            f,
            "{phase}: host call #{call_index} was `{actual}`, expected `{expected}`"
        ),
        None => write!(
            f,
            "{phase}: unexpected host call #{call_index} (`{actual}`)"
        ),
    }
}

fn format_diverged(
    f: &mut fmt::Formatter<'_>,
    step: usize,
    port: usize,
    recorded: PortHash,
    actual: Option<u64>,
) -> fmt::Result {
    match actual {
        Some(hash) => write!(
            f,
            "step {step}, output port {port}: output diverged (recorded {recorded}, actual \
             0x{hash:016x})"
        ),
        None => write!(
            f,
            "step {step}, output port {port}: output diverged (recorded {recorded}, actual empty)"
        ),
    }
}

/// Replays `recording` against a compiled `module` on `runtime` using fuel only (no wall-clock
/// deadline, no app, and no network).
///
/// # Errors
///
/// Returns [`NodeReplayError`] if the module fails to instantiate or initialize, hits a redacted
/// store-read marker without supplied store contents, makes an unexpected host call, fails or
/// traps unexpectedly, or produces outputs that diverge from `recording` at any step and port.
pub fn replay_node<R: Runtime>(
    runtime: &R,
    module: &R::Module,
    recording: &Recording,
    options: &ReplayOptions,
) -> Result<ReplayReport, NodeReplayError> {
    validate_recording_for_replay(recording)?;
    let shared = Rc::new(RefCell::new(ReplayHostState::new(
        options.store.clone(),
        collect_failed_calls(recording),
    )));
    let host = ReplayHost {
        state: Rc::clone(&shared),
    };
    let limits = Limits {
        fuel: options.start_fuel,
        memory_bytes: options.memory_bytes,
        deadline_ticks: None,
    };
    let mut plugin =
        runtime
            .instantiate(module, limits, host)
            .map_err(|error| NodeReplayError::Plugin {
                phase: ReplayPhase::Init,
                message: error.to_string(),
            })?;
    run_init(&mut plugin, &shared, recording)?;
    let mut state = ReplayLoop {
        plugin: &mut plugin,
        host: &shared,
        recording,
        rng: recording.initial_rng.clone().unwrap_or_else(|| Rng::new(0)),
        outputs: vec![None; recording.outputs.len()],
        next_outputs_for: 0,
    };
    state.run_all()
}

fn validate_recording_for_replay(recording: &Recording) -> Result<(), NodeReplayError> {
    check_replay_role(recording.role)?;
    if !recording.steps.is_empty() && recording.initial_rng.is_none() {
        return Err(NodeReplayError::Recording(
            "recording has steps but no initial rng".into(),
        ));
    }
    let mut prev_before_step = 0;
    for entry in &recording.outputs_for {
        if entry.before_step > recording.steps.len() || entry.before_step < prev_before_step {
            return Err(NodeReplayError::Recording(
                "OutputsFor before_step must be sorted and within steps.len()".into(),
            ));
        }
        prev_before_step = entry.before_step;
    }
    Ok(())
}

fn collect_failed_calls(recording: &Recording) -> BTreeSet<u64> {
    let mut failed = BTreeSet::new();
    for step in &recording.steps {
        for result in &step.results {
            if let RecordedCallResult::Call(call) = result
                && call.outcome.is_err()
            {
                failed.insert(call.id);
            }
        }
    }
    failed
}

fn check_replay_role(role: Role) -> Result<(), NodeReplayError> {
    match role {
        Role::Compute | Role::Sink | Role::Panel => Ok(()),
        Role::Tool | Role::Series | Role::Shell => Err(NodeReplayError::Recording(
            "a node recording requires a compute, sink, or panel role".into(),
        )),
    }
}

/// Runs `request` on the fuel the recorded node had. Nobody asks a replay whether its plugin
/// stopped, so its record goes at once.
fn replay_exchange(
    plugin: &mut dyn Plugin,
    recording: &Recording,
    request: &[u8],
) -> (Result<Response, NodeError>, Option<u64>) {
    exchange(plugin, &StopRecord::default(), recording.fuel, request)
}

fn run_init<P: Plugin>(
    plugin: &mut P,
    host: &Rc<RefCell<ReplayHostState>>,
    recording: &Recording,
) -> Result<(), NodeReplayError> {
    host.borrow_mut()
        .begin_phase(ReplayPhase::Init, &recording.init_host_calls);
    let request =
        encode_init(&recording.description.settings, recording.orders).map_err(|error| {
            NodeReplayError::Recording(format!("couldn't encode Init request: {error}"))
        })?;
    let (response, _spent) = replay_exchange(plugin, recording, &request);
    take_host_error(host)?;
    let response = response.map_err(|error| NodeReplayError::Plugin {
        phase: ReplayPhase::Init,
        message: error.message,
    })?;
    check_all_host_calls_consumed(host)?;
    let Response::Ports {
        inputs, outputs, ..
    } = response
    else {
        return Err(NodeReplayError::Plugin {
            phase: ReplayPhase::Init,
            message: unexpected_init_response(&response),
        });
    };
    if recording.role == Role::Sink && !outputs.is_empty() {
        return Err(NodeReplayError::Plugin {
            phase: ReplayPhase::Init,
            message: format!(
                "a sink has no outputs, but the plugin declared {}",
                outputs.len()
            ),
        });
    }
    if inputs.len() != recording.inputs.len() || outputs.len() != recording.outputs.len() {
        return Err(NodeReplayError::PortsMismatch {
            recorded_inputs: recording.inputs.len(),
            actual_inputs: inputs.len(),
            recorded_outputs: recording.outputs.len(),
            actual_outputs: outputs.len(),
        });
    }
    Ok(())
}

fn unexpected_init_response(response: &Response) -> String {
    match response {
        Response::Error(message) => message.clone(),
        Response::Ports { .. }
        | Response::Changes { .. }
        | Response::Outputs(_)
        | Response::Created(_)
        | Response::Dragged(_)
        | Response::Drawn(_)
        | Response::Bound(_)
        | Response::Fed
        | Response::SeriesDrawn(_) => "the plugin didn't answer Init with its ports".into(),
    }
}

struct ReplayLoop<'a, P> {
    plugin: &'a mut P,
    host: &'a Rc<RefCell<ReplayHostState>>,
    recording: &'a Recording,
    rng: Rng,
    outputs: Vec<Option<Dataset>>,
    next_outputs_for: usize,
}

impl<P: Plugin> ReplayLoop<'_, P> {
    fn run_all(&mut self) -> Result<ReplayReport, NodeReplayError> {
        for (step_index, step) in self.recording.steps.iter().enumerate() {
            self.run_outputs_for_before(step_index)?;
            self.run_step(step_index, step)?;
        }
        self.run_outputs_for_before(self.recording.steps.len())?;
        let refs: Vec<Option<&Dataset>> = self.outputs.iter().map(Option::as_ref).collect();
        let port_hashes = refs.iter().map(|slot| slot.map(dataset_hash)).collect();
        Ok(ReplayReport {
            steps: self.recording.steps.len(),
            outputs_hash: outputs_hash(&refs),
            port_hashes,
        })
    }

    fn run_outputs_for_before(&mut self, before_step: usize) -> Result<(), NodeReplayError> {
        while let Some(entry) = self.recording.outputs_for.get(self.next_outputs_for) {
            if entry.before_step != before_step {
                break;
            }
            let call = self.next_outputs_for;
            self.next_outputs_for += 1;
            self.run_one_outputs_for(call, entry)?;
        }
        Ok(())
    }

    fn run_one_outputs_for(
        &mut self,
        call: usize,
        entry: &RecordedOutputsFor,
    ) -> Result<(), NodeReplayError> {
        let phase = ReplayPhase::OutputsFor {
            call,
            before_step: entry.before_step,
        };
        self.host.borrow_mut().begin_phase(phase, &entry.host_calls);
        let request = encode_outputs_for(&entry.inputs).map_err(|error| {
            NodeReplayError::Recording(format!("couldn't encode OutputsFor request: {error}"))
        })?;
        let (response, _spent) = replay_exchange(self.plugin, self.recording, &request);
        take_host_error(self.host)?;
        let response = response.map_err(|error| NodeReplayError::Plugin {
            phase,
            message: error.message,
        })?;
        check_all_host_calls_consumed(self.host)?;
        let derived = match response {
            Response::Outputs(derived) if derived.len() == self.recording.outputs.len() => {
                Some(apply_declared_tags(derived, &self.recording.outputs))
            }
            Response::Outputs(_)
            | Response::Ports { .. }
            | Response::Changes { .. }
            | Response::Error(_)
            | Response::Created(_)
            | Response::Dragged(_)
            | Response::Drawn(_)
            | Response::Bound(_)
            | Response::Fed
            | Response::SeriesDrawn(_) => None,
        };
        if derived != entry.outputs {
            return Err(NodeReplayError::OutputsForMismatch {
                call,
                before_step: entry.before_step,
            });
        }
        Ok(())
    }

    fn run_step(&mut self, step_index: usize, step: &RecordedStep) -> Result<(), NodeReplayError> {
        let results = resolve_call_results(self.host, step_index, &step.results)?;
        let phase = ReplayPhase::Step(step_index);
        self.host.borrow_mut().begin_phase(phase, &step.host_calls);
        let request = Request::Update {
            now: step.now,
            starting_over: step.starting_over,
            load_older: step.load_older,
            rng: self.rng.clone(),
            inputs: step.inputs.clone(),
            results,
        }
        .encode()
        .map_err(|error| {
            NodeReplayError::Recording(format!("couldn't encode Update request: {error}"))
        })?;
        let (response, _spent) = replay_exchange(self.plugin, self.recording, &request);
        take_host_error(self.host)?;
        self.verify_step_response(step_index, step, response)
    }

    fn verify_step_response(
        &mut self,
        step_index: usize,
        step: &RecordedStep,
        response: Result<Response, NodeError>,
    ) -> Result<(), NodeReplayError> {
        match &step.outcome {
            StepOutcome::Error(recorded_msg) => {
                check_recorded_error(step_index, recorded_msg, response)?;
                check_all_host_calls_consumed(self.host)
            }
            StepOutcome::Changes {
                outputs,
                port_hashes,
                outputs_hash: combined,
                update_again: recorded_update_again,
            } => {
                let (actual_changes, rng, actual_update_again) =
                    extract_step_changes(step_index, response)?;
                check_all_host_calls_consumed(self.host)?;
                self.rng = rng;
                let expected = RecordedOutputs {
                    starting_over: step.starting_over,
                    changes: outputs,
                    port_hashes,
                    combined: *combined,
                    update_again: *recorded_update_again,
                };
                self.verify_step_outputs(
                    step_index,
                    &expected,
                    &actual_changes,
                    actual_update_again,
                )
            }
        }
    }

    fn verify_step_outputs(
        &mut self,
        step_index: usize,
        expected: &RecordedOutputs<'_>,
        actual_changes: &[Vec<Change>],
        actual_update_again: bool,
    ) -> Result<(), NodeReplayError> {
        if actual_changes.len() != self.outputs.len() {
            return Err(NodeReplayError::Plugin {
                phase: ReplayPhase::Step(step_index),
                message: format!(
                    "plugin returned {} output ports, expected {}",
                    actual_changes.len(),
                    self.outputs.len()
                ),
            });
        }
        for (port, (slot, changes)) in self.outputs.iter_mut().zip(actual_changes).enumerate() {
            apply_replayed_changes(step_index, port, expected.starting_over, slot, changes)?;
        }
        for (port, slot) in self.outputs.iter().enumerate() {
            let check = PortCheck {
                step: step_index,
                port,
                recorded: expected
                    .port_hashes
                    .get(port)
                    .copied()
                    .unwrap_or(PortHash::Unanchored),
                actual: slot.as_ref().map(dataset_hash),
                recorded_changes: expected.changes.get(port).map_or(&[][..], Vec::as_slice),
                actual_changes: actual_changes.get(port).map_or(&[][..], Vec::as_slice),
            };
            check_port_match(&check)?;
        }
        if let Some(expected_combined) = expected.combined {
            let refs: Vec<Option<&Dataset>> = self.outputs.iter().map(Option::as_ref).collect();
            let actual_combined = outputs_hash(&refs);
            if actual_combined != expected_combined {
                return Err(NodeReplayError::OutputDiverged {
                    step: step_index,
                    port: 0,
                    recorded: PortHash::Dataset(expected_combined),
                    actual: Some(actual_combined),
                });
            }
        }
        if actual_update_again != expected.update_again {
            return Err(NodeReplayError::UpdateAgainMismatch {
                step: step_index,
                recorded: expected.update_again,
                actual: actual_update_again,
            });
        }
        Ok(())
    }
}

struct RecordedOutputs<'a> {
    starting_over: bool,
    changes: &'a [Vec<Change>],
    port_hashes: &'a [PortHash],
    combined: Option<u64>,
    update_again: bool,
}

fn check_recorded_error(
    step: usize,
    recorded_msg: &str,
    response: Result<Response, NodeError>,
) -> Result<(), NodeReplayError> {
    match response {
        Err(actual) => check_error_match(step, recorded_msg, actual.message),
        Ok(Response::Error(actual_msg)) => check_error_match(step, recorded_msg, actual_msg),
        Ok(Response::Changes { .. }) => Err(NodeReplayError::OutcomeMismatch {
            step,
            recorded_error: Some(recorded_msg.into()),
            actual_error: None,
        }),
        Ok(
            Response::Ports { .. }
            | Response::Outputs(_)
            | Response::Created(_)
            | Response::Dragged(_)
            | Response::Drawn(_)
            | Response::Bound(_)
            | Response::Fed
            | Response::SeriesDrawn(_),
        ) => Err(NodeReplayError::Plugin {
            phase: ReplayPhase::Step(step),
            message: "the plugin answered Update with a non-Update response".into(),
        }),
    }
}

fn extract_step_changes(
    step: usize,
    response: Result<Response, NodeError>,
) -> Result<(Vec<Vec<Change>>, Rng, bool), NodeReplayError> {
    match response {
        Ok(Response::Changes {
            outputs,
            rng,
            update_again,
        }) => Ok((outputs, rng, update_again)),
        Ok(Response::Error(actual_msg)) => Err(NodeReplayError::OutcomeMismatch {
            step,
            recorded_error: None,
            actual_error: Some(actual_msg),
        }),
        Err(actual) => Err(NodeReplayError::Plugin {
            phase: ReplayPhase::Step(step),
            message: actual.message,
        }),
        Ok(
            Response::Ports { .. }
            | Response::Outputs(_)
            | Response::Created(_)
            | Response::Dragged(_)
            | Response::Drawn(_)
            | Response::Bound(_)
            | Response::Fed
            | Response::SeriesDrawn(_),
        ) => Err(NodeReplayError::Plugin {
            phase: ReplayPhase::Step(step),
            message: "the plugin answered Update with a non-Update response".into(),
        }),
    }
}

fn check_error_match(step: usize, recorded: &str, actual: String) -> Result<(), NodeReplayError> {
    if actual == recorded {
        Ok(())
    } else {
        Err(NodeReplayError::OutcomeMismatch {
            step,
            recorded_error: Some(recorded.into()),
            actual_error: Some(actual),
        })
    }
}

struct PortCheck<'a> {
    step: usize,
    port: usize,
    recorded: PortHash,
    actual: Option<u64>,
    recorded_changes: &'a [Change],
    actual_changes: &'a [Change],
}

fn check_port_match(check: &PortCheck<'_>) -> Result<(), NodeReplayError> {
    let diverged = match check.recorded {
        PortHash::Empty => check.actual.is_some(),
        PortHash::Dataset(expected) => check.actual != Some(expected),
        PortHash::Unanchored => {
            // Step 0 of a mid-session recording without initial outputs feeds a Reset to a fresh
            // instance while the live node emitted only a delta, so raw changes only align from
            // step 1 onward until the port resets.
            check.step > 0
                && changes_hash(check.actual_changes) != changes_hash(check.recorded_changes)
        }
    };
    if diverged {
        Err(NodeReplayError::OutputDiverged {
            step: check.step,
            port: check.port,
            recorded: check.recorded,
            actual: check.actual,
        })
    } else {
        Ok(())
    }
}

fn apply_replayed_changes(
    step: usize,
    port: usize,
    starting_over: bool,
    slot: &mut Option<Dataset>,
    changes: &[Change],
) -> Result<(), NodeReplayError> {
    if starting_over && matches!(changes.first(), Some(first) if !matches!(first, Change::Reset(_)))
    {
        return Err(NodeReplayError::InvalidOutputChange {
            step,
            port,
            message: "starting over requires each changed output port to start with Reset".into(),
        });
    }
    for change in changes {
        match change {
            Change::Reset(dataset) => *slot = Some(dataset.clone()),
            Change::Append(_) | Change::UpdateLast(_) | Change::Revise { .. } => {
                let Some(existing) = slot else {
                    return Err(NodeReplayError::InvalidOutputChange {
                        step,
                        port,
                        message: "received a non-Reset change before the port's first Reset".into(),
                    });
                };
                change
                    .apply(existing)
                    .map_err(|error| NodeReplayError::InvalidOutputChange {
                        step,
                        port,
                        message: error.to_string(),
                    })?;
            }
        }
    }
    Ok(())
}

fn apply_declared_tags(
    derived: Vec<achart_core::Schema>,
    declared: &[achart_core::Schema],
) -> Vec<achart_core::Schema> {
    derived
        .into_iter()
        .zip(declared)
        .map(|(schema, declared)| achart_core::Schema {
            tags: declared.tags.clone(),
            ..schema
        })
        .collect()
}

fn resolve_call_results(
    host: &Rc<RefCell<ReplayHostState>>,
    step: usize,
    recorded: &[RecordedCallResult],
) -> Result<Vec<CallResult>, NodeReplayError> {
    let mut state = host.borrow_mut();
    let mut resolved = Vec::with_capacity(recorded.len());
    for entry in recorded {
        match entry {
            RecordedCallResult::Call(call) => resolved.push(call.clone()),
            RecordedCallResult::StoreRead(marker) => {
                resolved.push(resolve_store_read(&mut state, step, marker)?);
            }
        }
    }
    Ok(resolved)
}

fn resolve_store_read(
    state: &mut ReplayHostState,
    step: usize,
    marker: &StoreReadMarker,
) -> Result<CallResult, NodeReplayError> {
    let Some(store) = &state.store else {
        return Err(NodeReplayError::RedactedStoreRead {
            step,
            key: marker.key.clone(),
            len: marker.len,
        });
    };
    let value = state
        .pending_store_reads
        .remove(&marker.id)
        .unwrap_or_else(|| store.get(&marker.key).cloned());
    let encoded = value.encode().map_err(|_too_large| {
        NodeReplayError::Recording(format!(
            "supplied store value for key `{}` exceeds 4 GiB",
            marker.key
        ))
    })?;
    Ok(CallResult {
        id: marker.id,
        outcome: Ok(encoded),
    })
}

fn take_host_error(host: &Rc<RefCell<ReplayHostState>>) -> Result<(), NodeReplayError> {
    match host.borrow_mut().error.take() {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn check_all_host_calls_consumed(
    host: &Rc<RefCell<ReplayHostState>>,
) -> Result<(), NodeReplayError> {
    let state = host.borrow();
    if let Some(missing) = state.expected_calls.front() {
        return Err(NodeReplayError::MissingHostCall {
            phase: state.phase,
            call_index: state.next_call_index,
            expected: missing.kind,
        });
    }
    Ok(())
}

/// Shared state between [`ReplayHost`] and [`replay_node`].
struct ReplayHostState {
    phase: ReplayPhase,
    next_call_index: usize,
    expected_calls: VecDeque<RecordedHostCall>,
    store: Option<BTreeMap<String, Vec<u8>>>,
    /// Snapshot of each in-flight `StorageGet`'s value at the time the plugin called it,
    /// preserving read-before-later-write ordering (ADR 0021).
    pending_store_reads: BTreeMap<u64, Option<Vec<u8>>>,
    /// Call ids whose recorded async `CallResult` failed, so rejected `StorageSet` /
    /// `StorageDelete` calls do not mutate the working replay store.
    failed_calls: BTreeSet<u64>,
    error: Option<NodeReplayError>,
}

impl ReplayHostState {
    fn new(store: Option<BTreeMap<String, Vec<u8>>>, failed_calls: BTreeSet<u64>) -> Self {
        Self {
            phase: ReplayPhase::Init,
            next_call_index: 0,
            expected_calls: VecDeque::new(),
            store,
            pending_store_reads: BTreeMap::new(),
            failed_calls,
            error: None,
        }
    }

    fn begin_phase(&mut self, phase: ReplayPhase, calls: &[RecordedHostCall]) {
        self.phase = phase;
        self.next_call_index = 0;
        self.expected_calls = calls.iter().cloned().collect();
        self.error = None;
    }
}

/// [`HostCall`] implementation that answers synchronous host calls from a [`Recording`].
struct ReplayHost {
    state: Rc<RefCell<ReplayHostState>>,
}

impl HostCall for ReplayHost {
    fn host_call(
        &mut self,
        plugin: &mut dyn Plugin,
        ptr: u32,
        len: u32,
    ) -> Result<u64, PluginError> {
        let answer = self.answer(plugin, Region { ptr, len })?;
        let bytes = answer
            .encode()
            .map_err(|error| PluginError::Abi(error.to_string()))?;
        Ok(copy_in(plugin, &bytes)?.pack())
    }
}

impl ReplayHost {
    fn answer(
        &mut self,
        plugin: &mut dyn Plugin,
        request: Region,
    ) -> Result<HostResponse, PluginError> {
        let raw = read_request(plugin, request)?;
        let decoded = raw
            .as_ref()
            .ok()
            .and_then(|bytes| HostRequest::decode(bytes).ok());
        if matches!(decoded, Some(HostRequest::Log { .. })) {
            return Ok(HostResponse::Done);
        }
        let actual_kind = decoded
            .as_ref()
            .and_then(host_call_kind)
            .unwrap_or(HostCallKind::Invalid);
        let mut state = self.state.borrow_mut();
        let call_index = state.next_call_index;
        state.next_call_index += 1;
        let Some(recorded) = state.expected_calls.pop_front() else {
            return Err(unexpected_call(&mut state, call_index, None, actual_kind));
        };
        if recorded.kind != actual_kind {
            return Err(unexpected_call(
                &mut state,
                call_index,
                Some(recorded.kind),
                actual_kind,
            ));
        }
        if let Some(call) = decoded {
            apply_replay_store_effect(&mut state, &call, &recorded.response);
        }
        Ok(recorded.response)
    }
}

fn unexpected_call(
    state: &mut ReplayHostState,
    call_index: usize,
    expected: Option<HostCallKind>,
    actual: HostCallKind,
) -> PluginError {
    let error = NodeReplayError::UnexpectedHostCall {
        phase: state.phase,
        call_index,
        expected,
        actual,
    };
    let message = error.to_string();
    state.error = Some(error);
    PluginError::Trap(message)
}

fn apply_replay_store_effect(
    state: &mut ReplayHostState,
    call: &HostRequest<'_>,
    response: &HostResponse,
) {
    let Some(store) = &mut state.store else {
        return;
    };
    match call {
        HostRequest::StorageGet { key } => {
            if let HostResponse::Pending { id } = response {
                let snapshot = store.get(*key).cloned();
                state.pending_store_reads.insert(*id, snapshot);
            }
        }
        HostRequest::StorageSet { key, value } => {
            if let HostResponse::Pending { id } = response
                && !state.failed_calls.contains(id)
            {
                store.insert((*key).into(), (*value).to_vec());
            }
        }
        HostRequest::StorageDelete { key } => {
            if let HostResponse::Pending { id } = response
                && !state.failed_calls.contains(id)
            {
                store.remove(*key);
            }
        }
        HostRequest::Forget { id } => {
            if matches!(response, HostResponse::Done) {
                state.pending_store_reads.remove(id);
            }
        }
        HostRequest::Log { .. }
        | HostRequest::StorageKeys
        | HostRequest::StorageClaim { .. }
        | HostRequest::Http { .. }
        | HostRequest::Connect { .. }
        | HostRequest::Send { .. }
        | HostRequest::EventStream { .. }
        | HostRequest::Publish { .. }
        | HostRequest::Subscribe { .. }
        | HostRequest::CallService { .. }
        | HostRequest::Serve { .. }
        | HostRequest::Respond { .. }
        | HostRequest::HandleCommands
        | HostRequest::MeasureText(_)
        | HostRequest::Shell(_)
        | HostRequest::CommandState { .. }
        | HostRequest::CommandAvailability { .. }
        | HostRequest::ConnectionState(_)
        | HostRequest::QuotedEntries
        | HostRequest::ReportQuotes { .. }
        | HostRequest::RequestOrder(_)
        | HostRequest::CanOrder
        | HostRequest::WriteClipboard { .. } => {}
    }
}
