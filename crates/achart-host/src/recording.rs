//! Recording and replaying one [`PluginNode`](crate::PluginNode)'s inputs, host calls and outputs
//! (#262, ADR 0074).
//!
//! A recording captures one node's description, role, granted orders, fuel budget, declared ports,
//! `Init` host calls, initial generator state, `OutputsFor` schema derivations and each `Update`
//! step (timestamp, `starting_over`, `load_older`, input changes, pending host-call results,
//! synchronous non-log host-call answers and returned outputs with their DESIGN §7 hashes).
//!
//! # Start-of-life vs mid-session recordings
//!
//! A start-of-life recording begins before the node's first `Update` (either before or right
//! after [`PluginNode::new`](crate::PluginNode::new)). Step 0 starts with `starting_over == true`
//! and resets every input and changed output, so every step carries exact per-port and combined
//! DESIGN §7 output hashes and replays faithfully from a fresh `Init`.
//!
//! A mid-session recording begins after the node has already run earlier updates. When the first
//! recorded update has `starting_over == false`, the recorder sets `starting_over = true` on step
//! 0 and replaces each ungated input with `[Change::Reset(dataset)]` so a fresh replayed instance
//! can initialize its input copies; inputs behind a live-order gate instead receive a 0-row
//! schema-preserving reset followed by any post-gate changes from step 0 so historical or
//! disarmed orders never leak into the recording. Pass the node's current cached outputs (from
//! `Graph::output`) via [`RecordConfig::with_initial_outputs`] to anchor every port's DESIGN §7
//! hash from step 0; without them, every port starts [`PortHash::Unanchored`] until the node
//! resets it. Stateful nodes whose behaviour depends on internal state built during earlier
//! unrecorded steps (such as prior async host calls, earlier generator draws, or `update_again`
//! state) need a start-of-life recording or a restart before recording.
//!
//! # Licence enforcement and store-read redaction
//!
//! Rows whose licence forbids `export` ([`LicenceRule::Forbidden`]) are never written to a
//! recording (ADR 0016, ADR 0074). Both [`NodeLink::start_recording`](crate::NodeLink::start_recording)
//! and every recorded update check `Context::read_licence`, `NodeLink::received_licence`, and
//! every input and output [`Dataset::licence`]; [`Recording::encode`] checks every dataset again
//! before encoding. Rows where only `redistribute` is forbidden stay recordable.
//!
//! Bytes returned by `storage.get` are never written to a recording (ADR 0074). Each successful
//! `storage.get` result becomes a [`StoreReadMarker`] recording only the key and the returned
//! value's byte length (`None` when absent). Replaying a recording stops cleanly at the first
//! store-read marker unless the caller supplies store contents in [`ReplayOptions::store`].
//!
//! # Binary format (version 1)
//!
//! [`Recording::encode`] writes deterministic little-endian bytes and [`Recording::decode`] reads
//! them with bounded allocations and strict trailing-byte rejection:
//!
//! | Field | Encoding |
//! |-------|----------|
//! | Header | 8-byte magic `b"ACHREC\0\0"`, then `version: u32` LE ([`RECORDING_FORMAT_VERSION`]) |
//! | Primitives | `u8`, `bool` (`0`/`1`), `u32`/`u64`/`i64` LE, `f64` LE (`NaN` canonicalized to `0x7ff8_0000_0000_0000`) |
//! | `bytes` / `str` / `vec<T>` | `len: u32` LE followed by `len` bytes or encoded elements |
//! | `option<T>` | `0` for `None`, or `1` followed by `T` |
//! | Description | `kind: str`, `settings: bytes`, `settings_version: u32` |
//! | Node setup | `role: u8` (`0` compute, `1` sink, `4` panel), `orders: u8` (`0` none, `1` paper, `2` live), `fuel: u64` |
//! | Declared ports | `inputs: vec<Schema>`, `outputs: vec<Schema>` |
//! | Init host calls | `vec<RecordedHostCall>` (`kind: u8`, `response`: `0` Done, `1` Pending + `u64`, `2` Error + `HostError`, `3` Value + `bytes`) |
//! | `HostCallKind` | `1` `StorageGet`, `2` `StorageSet`, `3` `StorageDelete`, `4` `StorageKeys`, `5` `Forget`, `6` `Http`, `7` `Connect`, `8` `Send`, `9` `EventStream`, `10` `Publish`, `11` `Subscribe`, `12` `CallService`, `13` `Serve`, `14` `Respond`, `15` `HandleCommands`, `16` `MeasureText`, `17` `Shell`, `18` `CommandState`, `19` `WriteClipboard`, `20` `CommandAvailability`, `21` `ConnectionState`, `22` `QuotedEntries`, `23` `ReportQuotes`, `24` `StorageClaim`, `25` `RequestOrder`, `26` `CanOrder`, `255` `Invalid` |
//! | `HostError` | `kind: u8` (`0` `Denied`, `1` `UnknownCall`, `2` `TooLarge`, `3` `Malformed`, `4` `Failed`), `message: str` |
//! | Initial RNG | `option<[u64; 4]>` (rejected if all zero; required when `steps` is non-empty) |
//! | `OutputsFor` calls | `vec<(before_step: u32, inputs: vec<Schema>, host_calls: vec<RecordedHostCall>, outputs: option<vec<Schema>>)>` (ascending `before_step <= steps.len()`) |
//! | Steps | `vec<RecordedStep>`: `now: i64`, `starting_over: bool`, `load_older: option<i64>`, `inputs: vec<vec<Change>>`, `results: vec<RecordedCallResult>`, `host_calls: vec<RecordedHostCall>`, `outcome: StepOutcome` |
//! | `RecordedCallResult` | `0` Call (`id: u64`, `0` Ok + `bytes` or `1` Err + `HostError`), or `1` `StoreRead` (`id: u64`, `key: str`, `len: option<u64>`) |
//! | `StepOutcome` | `0` Changes (`outputs: vec<vec<Change>>`, `port_hashes: vec<PortHash>`, `outputs_hash: option<u64>`, `update_again: bool`), or `1` Error (`str`) |
//! | `PortHash` | `0` Empty, `1` Dataset + `u64`, `2` Unanchored |
//! | `ColumnType` | `0` `F64`, `1` `I64`, `2` `Timestamp`, `3` `Str`, `4` `Bool` |
//! | `Schema` | `columns: vec<(str, ColumnType)>`, `key: option<ColumnType>`, `tags: vec<str>` |
//! | `Dataset` | `columns: vec<(name: str, ColumnType, ColumnValues, validity: option<bytes>, ColumnMeta)>`, `key: option<str>` |
//! | `ColumnValues` | `F64`: `vec<u64>` (canonical bits); `I64` / `Timestamp`: `vec<i64>`; `Str`: `dict: vec<str>` (live strings in first-appearance order), `codes: vec<u32>`; `Bool`: `vec<bool>` |
//! | `ColumnMeta` | `0` default, or `1` + `precision` (`0` `Auto`, `1` `Decimals` + `u8`, `2` `Step` + canonical `f64`) + `unit` (`0` `None`, `1` `Percent`, `2` `Label` + `str`) + `export: u8` (`0` `Allowed`, `1` `Forbidden`) + `redistribute: u8` (`0` `Allowed`, `1` `Forbidden`) |
//! | `Change` | `0` Reset + `Dataset`, `1` Append + `Dataset`, `2` `UpdateLast` + `Dataset`, `3` Revise + `start: u64` + `end: u64` + `Dataset` |

mod codec;
mod hash;
mod replay;

#[cfg(test)]
mod codec_tests;
#[cfg(test)]
mod replay_tests;
#[cfg(test)]
mod tests;

use achart_abi::manifest::{Orders, Role};
use achart_abi::{CallResult, CallValue, HostRequest, HostResponse};
use achart_core::{
    Change, Dataset, Input, Licence, LicenceRule, NodeDescription, Rng, Schema, Timestamp,
};
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use core::fmt;

use crate::order_gate::OrderGate;

pub use codec::{
    MAX_RECORDING_BYTES, RECORDING_FORMAT_VERSION, RecordingDecodeError, RecordingEncodeError,
};
pub use hash::{dataset_hash, outputs_hash};
pub use replay::{
    DEFAULT_REPLAY_MEMORY_BYTES, DEFAULT_REPLAY_START_FUEL, NodeReplayError, ReplayOptions,
    ReplayPhase, ReplayReport, replay_node,
};

/// Cap on synchronous host-call responses captured during `Init` before a recording starts, so a
/// misbehaving plugin cannot force unbounded host memory allocation during construction.
const MAX_INIT_HOST_CALLS: usize = 1024;

/// A recorded session of one [`PluginNode`](crate::PluginNode): its description, setup,
/// generator state, schema derivations, and updates.
#[derive(Clone, Debug, PartialEq)]
pub struct Recording {
    /// What node was recorded: its kind, resolved settings bytes, and settings version.
    pub description: NodeDescription,
    /// The role the node ran under (`Compute`, `Sink`, or `Panel`).
    pub role: Role,
    /// The orders grant passed to `Init` (ADR 0031).
    pub orders: Option<Orders>,
    /// The per-request fuel limit the node ran with.
    pub fuel: u64,
    /// The input port schemas the plugin declared in `Init`.
    pub inputs: Vec<Schema>,
    /// The output port schemas the plugin declared in `Init` (after grant filtering).
    pub outputs: Vec<Schema>,
    /// Synchronous non-log host calls the plugin made during `Init`, in call order.
    pub init_host_calls: Vec<RecordedHostCall>,
    /// The node's generator state at the start of the first recorded update, or `None` if no
    /// updates were recorded.
    pub initial_rng: Option<Rng>,
    /// `OutputsFor` schema derivations recorded for the node, in call order.
    pub outputs_for: Vec<RecordedOutputsFor>,
    /// The recorded updates, in execution order.
    pub steps: Vec<RecordedStep>,
}

impl Recording {
    /// The combined DESIGN §7 output hash after the last step that produced changes, or the hash
    /// of empty output ports if no step produced changes.
    ///
    /// Returns `None` if the last step with changes had any [`PortHash::Unanchored`] port.
    #[must_use]
    pub fn final_outputs_hash(&self) -> Option<u64> {
        for step in self.steps.iter().rev() {
            match &step.outcome {
                StepOutcome::Changes { outputs_hash, .. } => return *outputs_hash,
                StepOutcome::Error(_) => {}
            }
        }
        let empty = vec![None; self.outputs.len()];
        Some(outputs_hash(&empty))
    }
}

/// Configuration passed to [`NodeLink::start_recording`](crate::NodeLink::start_recording).
#[derive(Clone, Debug, PartialEq)]
pub struct RecordConfig {
    max_bytes: Option<usize>,
    description: NodeDescription,
    /// When `true`, `description.settings` is filled from `PluginNode::new`'s settings bytes
    /// rather than checked against an explicit description.
    use_init_settings: bool,
    /// Optional read licence known by the graph (from `Graph::read_licence`) at start time.
    read_licence: Option<Licence>,
    /// Optional cached outputs of the node (from `Graph::output`) when starting mid-session.
    initial_outputs: Option<Vec<Option<Dataset>>>,
}

impl RecordConfig {
    /// Starts a recording carrying the full [`NodeDescription`] (such as from
    /// `Graph::descriptions`).
    ///
    /// If the node has already initialized with different settings bytes, starting fails with
    /// [`RecordError::SettingsMismatch`].
    #[must_use]
    pub fn new(description: NodeDescription) -> Self {
        Self {
            description,
            use_init_settings: false,
            max_bytes: None,
            read_licence: None,
            initial_outputs: None,
        }
    }

    /// Starts a recording for a node of `kind` at settings version 1, taking the settings bytes
    /// directly from [`PluginNode::new`](crate::PluginNode::new).
    #[must_use]
    pub fn for_kind(kind: impl Into<String>) -> Self {
        Self {
            description: NodeDescription {
                kind: kind.into(),
                settings: Vec::new(),
                settings_version: 1,
            },
            use_init_settings: true,
            max_bytes: None,
            read_licence: None,
            initial_outputs: None,
        }
    }

    /// Discards the recording with [`RecordError::TooLarge`] when its encoded size would
    /// exceed `bytes`. Without a limit the caller must bound the session.
    #[must_use]
    pub fn with_byte_limit(mut self, bytes: usize) -> Self {
        self.max_bytes = Some(bytes);
        self
    }

    /// Supplies the node's current read licence (from `Graph::read_licence`) so starting a
    /// recording on a node that has already read non-exportable rows fails immediately.
    #[must_use]
    pub fn with_read_licence(mut self, licence: Licence) -> Self {
        self.read_licence = Some(licence);
        self
    }

    /// Supplies the node's current output datasets (from `Graph::output`) for a mid-session
    /// recording so every step has exact DESIGN §7 output hashes.
    #[must_use]
    pub fn with_initial_outputs(mut self, outputs: Vec<Option<Dataset>>) -> Self {
        self.initial_outputs = Some(outputs);
        self
    }
}

/// Why starting or stopping a node recording failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordError {
    /// The recording exceeded [`RecordConfig::with_byte_limit`].
    TooLarge,
    /// A recording is already active on this [`NodeLink`](crate::NodeLink).
    AlreadyRecording,
    /// No recording is active on this [`NodeLink`](crate::NodeLink).
    NotRecording,
    /// The link belongs to an instance outside the graph, such as a catalog.
    NotANode,
    /// [`PluginNode::new`](crate::PluginNode::new) never initialized a node on this link.
    NodeNotInitialized,
    /// The node's `Init` made more synchronous host calls than the pre-recording capture cap.
    TooManyInitHostCalls,
    /// The settings bytes in [`RecordConfig`] didn't match the settings passed to
    /// [`PluginNode::new`](crate::PluginNode::new).
    SettingsMismatch,
    /// The `initial_outputs` slice length didn't match the node's declared output port count.
    OutputPortCountMismatch {
        /// Declared output port count.
        expected: usize,
        /// Supplied `initial_outputs` length.
        got: usize,
    },
    /// The node's licence record or an input/output dataset forbids exporting rows (ADR 0016,
    /// ADR 0074). No forbidden rows were written to the recording.
    ExportForbidden,
    /// An update ran without a known read licence (`Context::read_licence() == None`), so
    /// recording stopped fail-safe (ADR 0016).
    UnknownLicence,
}

impl fmt::Display for RecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => f.write_str("the recording exceeded its byte limit"),
            Self::AlreadyRecording => f.write_str("a recording is already active on this node"),
            Self::NotRecording => f.write_str("no recording is active on this node"),
            Self::NotANode => f.write_str("only a graph node can be recorded"),
            Self::NodeNotInitialized => {
                f.write_str("the node wasn't initialized before stopping the recording")
            }
            Self::TooManyInitHostCalls => f.write_str(
                "Init made too many host calls to capture before recording started; start \
                 recording before PluginNode::new",
            ),
            Self::SettingsMismatch => {
                f.write_str("the recording's settings don't match the node's Init settings")
            }
            Self::OutputPortCountMismatch { expected, got } => write!(
                f,
                "initial outputs have {got} ports, but the node declared {expected}"
            ),
            Self::ExportForbidden => f.write_str(
                "the licence forbids exporting these rows, so they weren't recorded (ADR 0016)",
            ),
            Self::UnknownLicence => f.write_str(
                "the update carried no read licence, so recording refused to write the step \
                 (ADR 0016)",
            ),
        }
    }
}

impl core::error::Error for RecordError {}

/// Which kind of synchronous non-log host call a plugin made, without payloads, keys, URLs or
/// secret values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostCallKind {
    /// `HostRequest::StorageGet`
    StorageGet,
    /// `HostRequest::StorageSet`
    StorageSet,
    /// `HostRequest::StorageDelete`
    StorageDelete,
    /// `HostRequest::StorageKeys`
    StorageKeys,
    /// `HostRequest::Forget`
    Forget,
    /// `HostRequest::Http`
    Http,
    /// `HostRequest::Connect`
    Connect,
    /// `HostRequest::Send`
    Send,
    /// `HostRequest::EventStream`
    EventStream,
    /// `HostRequest::Publish`
    Publish,
    /// `HostRequest::Subscribe`
    Subscribe,
    /// `HostRequest::CallService`
    CallService,
    /// `HostRequest::Serve`
    Serve,
    /// `HostRequest::Respond`
    Respond,
    /// `HostRequest::HandleCommands`
    HandleCommands,
    /// `HostRequest::MeasureText`
    MeasureText,
    /// `HostRequest::Shell`
    Shell,
    /// `HostRequest::CommandState`
    CommandState,
    /// `HostRequest::WriteClipboard`
    WriteClipboard,
    /// `HostRequest::CommandAvailability`
    CommandAvailability,
    /// `HostRequest::ConnectionState`
    ConnectionState,
    /// `HostRequest::QuotedEntries`
    QuotedEntries,
    /// `HostRequest::ReportQuotes`
    ReportQuotes,
    /// `HostRequest::StorageClaim`
    StorageClaim,
    /// `HostRequest::RequestOrder`
    RequestOrder,
    /// `HostRequest::CanOrder`
    CanOrder,
    /// A request that couldn't be read or decoded (empty, out of bounds, oversized, malformed or
    /// unknown tag).
    Invalid,
}

impl fmt::Display for HostCallKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::StorageGet => "storage.get",
            Self::StorageSet => "storage.set",
            Self::StorageDelete => "storage.delete",
            Self::StorageKeys => "storage.keys",
            Self::Forget => "forget",
            Self::Http => "http",
            Self::Connect => "connect",
            Self::Send => "send",
            Self::EventStream => "event_stream",
            Self::Publish => "publish",
            Self::Subscribe => "subscribe",
            Self::CallService => "call_service",
            Self::Serve => "serve",
            Self::Respond => "respond",
            Self::HandleCommands => "handle_commands",
            Self::MeasureText => "measure_text",
            Self::Shell => "shell",
            Self::CommandState => "command_state",
            Self::WriteClipboard => "write_clipboard",
            Self::CommandAvailability => "command_availability",
            Self::ConnectionState => "connection_state",
            Self::QuotedEntries => "quoted_entries",
            Self::ReportQuotes => "report_quotes",
            Self::StorageClaim => "storage.claim",
            Self::RequestOrder => "request_order",
            Self::CanOrder => "can_order",
            Self::Invalid => "invalid",
        })
    }
}

/// Maps a decoded [`HostRequest`] to its [`HostCallKind`], or `None` for `Log` calls (which
/// always return `Done` and stay out of recordings so rebuilt plugins can log freely).
pub(crate) const fn host_call_kind(request: &HostRequest<'_>) -> Option<HostCallKind> {
    match request {
        HostRequest::Log { .. } => None,
        HostRequest::StorageGet { .. } => Some(HostCallKind::StorageGet),
        HostRequest::StorageSet { .. } => Some(HostCallKind::StorageSet),
        HostRequest::StorageDelete { .. } => Some(HostCallKind::StorageDelete),
        HostRequest::StorageKeys => Some(HostCallKind::StorageKeys),
        HostRequest::StorageClaim { .. } => Some(HostCallKind::StorageClaim),
        HostRequest::Forget { .. } => Some(HostCallKind::Forget),
        HostRequest::Http { .. } => Some(HostCallKind::Http),
        HostRequest::Connect { .. } => Some(HostCallKind::Connect),
        HostRequest::Send { .. } => Some(HostCallKind::Send),
        HostRequest::EventStream { .. } => Some(HostCallKind::EventStream),
        HostRequest::Publish { .. } => Some(HostCallKind::Publish),
        HostRequest::Subscribe { .. } => Some(HostCallKind::Subscribe),
        HostRequest::CallService { .. } => Some(HostCallKind::CallService),
        HostRequest::Serve { .. } => Some(HostCallKind::Serve),
        HostRequest::Respond { .. } => Some(HostCallKind::Respond),
        HostRequest::HandleCommands => Some(HostCallKind::HandleCommands),
        HostRequest::MeasureText(_) => Some(HostCallKind::MeasureText),
        HostRequest::Shell(_) => Some(HostCallKind::Shell),
        HostRequest::CommandState { .. } => Some(HostCallKind::CommandState),
        HostRequest::WriteClipboard { .. } => Some(HostCallKind::WriteClipboard),
        HostRequest::CommandAvailability { .. } => Some(HostCallKind::CommandAvailability),
        HostRequest::ConnectionState(_) => Some(HostCallKind::ConnectionState),
        HostRequest::QuotedEntries => Some(HostCallKind::QuotedEntries),
        HostRequest::ReportQuotes { .. } => Some(HostCallKind::ReportQuotes),
        HostRequest::RequestOrder(_) => Some(HostCallKind::RequestOrder),
        HostRequest::CanOrder => Some(HostCallKind::CanOrder),
    }
}

/// One synchronous non-log host call and the answer the host returned to the plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedHostCall {
    /// Which kind of host call the plugin made.
    pub kind: HostCallKind,
    /// The synchronous answer the host returned (`Done`, `Pending { id }`, `Error` or `Value`).
    pub response: HostResponse,
}

/// One `OutputsFor` schema derivation request recorded for a node.
#[derive(Clone, Debug, PartialEq)]
pub struct RecordedOutputsFor {
    /// Index in [`Recording::steps`] of the step that ran next (`steps.len()` if none followed).
    pub before_step: usize,
    /// Input schemas handed to `OutputsFor`.
    pub inputs: Vec<Schema>,
    /// Synchronous non-log host calls the plugin made during `OutputsFor`.
    pub host_calls: Vec<RecordedHostCall>,
    /// Derived output schemas returned by the plugin, or `None` if it refused or failed.
    pub outputs: Option<Vec<Schema>>,
}

/// A pending host-call result delivered to a node in an `Update`, with store-read bytes redacted
/// (ADR 0074).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordedCallResult {
    /// A non-store-read result, or a failed store read that carried no stored bytes.
    Call(CallResult),
    /// A successful `storage.get` result, carrying only the key and the returned byte length.
    StoreRead(StoreReadMarker),
}

/// Marker replacing a `storage.get` value so store bytes never enter a recording (ADR 0074).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreReadMarker {
    /// The pending call id from [`HostResponse::Pending`].
    pub id: u64,
    /// The storage key that was read.
    pub key: String,
    /// Byte length of the returned value, or `None` if the key was absent.
    pub len: Option<usize>,
}

/// One recorded `Update` step of a node.
#[derive(Clone, Debug, PartialEq)]
pub struct RecordedStep {
    /// The logical step time from `Context::now`.
    pub now: Timestamp,
    /// Whether the node started over on this step.
    ///
    /// On step 0 of a mid-session recording whose live update had `starting_over == false`, this
    /// is normalized to `true` alongside full-dataset [`Change::Reset`] inputs so a replay from a
    /// fresh `Init` can initialize the node.
    pub starting_over: bool,
    /// The older-rows time from `Context::load_older`, if any.
    pub load_older: Option<Timestamp>,
    /// Input changes delivered on each input port.
    pub inputs: Vec<Vec<Change>>,
    /// Pending host-call results delivered on this step, with store reads redacted.
    pub results: Vec<RecordedCallResult>,
    /// Synchronous non-log host calls made by the plugin during this step.
    pub host_calls: Vec<RecordedHostCall>,
    /// What the node returned from this update.
    pub outcome: StepOutcome,
}

/// What a node returned from one recorded `Update`.
#[derive(Clone, Debug, PartialEq)]
pub enum StepOutcome {
    /// The update returned changes per output port.
    Changes {
        /// Changes returned per output port.
        outputs: Vec<Vec<Change>>,
        /// Per-port DESIGN §7 output hash after applying `outputs`.
        port_hashes: Vec<PortHash>,
        /// Combined DESIGN §7 output hash across all ports, or `None` while any port is
        /// [`PortHash::Unanchored`].
        outputs_hash: Option<u64>,
        /// Whether the plugin called `Context::update_again`.
        update_again: bool,
    },
    /// The update failed with a `NodeError` message.
    Error(String),
}

/// The DESIGN §7 state and hash of one output port after a recorded step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortHash {
    /// The port holds no dataset yet.
    Empty,
    /// The port holds a dataset with this DESIGN §7 FNV-1a hash.
    Dataset(u64),
    /// Mid-session recording started without `initial_outputs`, and this port hasn't sent a
    /// [`Change::Reset`] yet.
    Unanchored,
}

impl fmt::Display for PortHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("empty"),
            Self::Dataset(hash) => write!(f, "0x{hash:016x}"),
            Self::Unanchored => f.write_str("unanchored"),
        }
    }
}

/// Shared recorder state held inside [`NodeLink`](crate::NodeLink).
///
/// Checking [`is_active`](Self::is_active) reads one `Cell<bool>` so updates and host calls pay
/// zero borrow or allocation cost while no recording is running.
#[derive(Clone, Debug, Default)]
pub(crate) struct RecorderSlot {
    /// `true` while a recording is active or while `PluginNode::new` is capturing `Init`.
    active: Rc<Cell<bool>>,
    state: Rc<RefCell<RecorderState>>,
}

#[derive(Debug, Default)]
struct RecorderState {
    /// Snapshot captured when `PluginNode::new` succeeds.
    init: Option<InitSnapshot>,
    /// Active recording or deferred failure waiting for `stop_recording`.
    session: Session,
    /// Synchronous host-call buffer for the currently executing `Init`, `OutputsFor` or `Update`.
    phase: Option<ActivePhase>,
}

#[derive(Clone, Debug)]
pub(crate) struct InitSnapshot {
    pub(crate) role: Role,
    pub(crate) settings: Vec<u8>,
    pub(crate) orders: Option<Orders>,
    pub(crate) fuel: u64,
    pub(crate) inputs: Vec<Schema>,
    pub(crate) outputs: Vec<Schema>,
    pub(crate) host_calls: Vec<RecordedHostCall>,
    pub(crate) overflowed: bool,
}

#[derive(Debug, Default)]
enum Session {
    #[default]
    Idle,
    Active(ActiveRecording),
    Failed(RecordError),
}

#[derive(Debug)]
struct ActiveRecording {
    remaining: Option<usize>,
    description: NodeDescription,
    use_init_settings: bool,
    /// Whether the caller passed explicit `initial_outputs` when starting the recording.
    has_initial_outputs: bool,
    /// Whether the node had already updated before `start_recording` without `initial_outputs`,
    /// so ports start `Unanchored` rather than `Empty`.
    unanchored_default: bool,
    initial_rng: Option<Rng>,
    outputs_for: Vec<RecordedOutputsFor>,
    steps: Vec<RecordedStep>,
    /// Cached outputs per port while recording so each step computes DESIGN §7 hashes.
    /// `None` until `PluginNode::new` has set the port count (when recording starts before Init).
    output_cache: Option<Vec<CachedOutput>>,
    /// Supplied `initial_outputs` waiting for `PluginNode::new` if recording started before Init.
    pending_initial_outputs: Option<Vec<Option<Dataset>>>,
}

impl InitSnapshot {
    fn into_recording(self, description: NodeDescription) -> Recording {
        Recording {
            description,
            role: self.role,
            orders: self.orders,
            fuel: self.fuel,
            inputs: self.inputs,
            outputs: self.outputs,
            init_host_calls: self.host_calls,
            initial_rng: None,
            outputs_for: Vec::new(),
            steps: Vec::new(),
        }
    }
}

impl ActiveRecording {
    fn charge(&mut self, size: impl FnOnce() -> usize) -> Result<(), RecordError> {
        if let Some(left) = &mut self.remaining {
            *left = left.checked_sub(size()).ok_or(RecordError::TooLarge)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
enum CachedOutput {
    Empty,
    Dataset(Dataset),
    Unanchored,
}

#[derive(Debug)]
struct ActivePhase {
    kind: PhaseKind,
    calls: Vec<RecordedHostCall>,
    overflowed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PhaseKind {
    /// Pre-recording `Init` capture: bounded by `MAX_INIT_HOST_CALLS` unless a recording is
    /// already active.
    Init { bounded: bool },
    /// `OutputsFor` or `Update` while recording is active.
    Recorded,
}

/// Guard that collects synchronous host calls for one `Init`, `OutputsFor` or `Update` call and
/// restores [`RecorderSlot::active`] when dropped.
pub(crate) struct PhaseGuard<'a> {
    slot: &'a RecorderSlot,
}

impl PhaseGuard<'_> {
    /// Finishes the phase and returns the captured host calls and whether the pre-recording cap
    /// was exceeded.
    pub(crate) fn finish(self) -> (Vec<RecordedHostCall>, bool) {
        let (calls, overflowed) = {
            let mut state = self.slot.state.borrow_mut();
            let result = state
                .phase
                .take()
                .map_or((Vec::new(), false), |phase| (phase.calls, phase.overflowed));
            self.slot
                .active
                .set(matches!(state.session, Session::Active(_)));
            result
        };
        #[expect(
            clippy::mem_forget,
            reason = "finish already cleared the active phase and restored the fast-path flag"
        )]
        core::mem::forget(self);
        (calls, overflowed)
    }
}

impl Drop for PhaseGuard<'_> {
    fn drop(&mut self) {
        let mut state = self.slot.state.borrow_mut();
        state.phase = None;
        self.slot
            .active
            .set(matches!(state.session, Session::Active(_)));
    }
}

impl RecorderSlot {
    /// Fast path check: `false` whenever no recording is running and `Init` isn't running.
    #[inline]
    pub(crate) fn is_active(&self) -> bool {
        self.active.get()
    }

    /// Whether a recording is currently active (not idle and not stopped due to an error).
    pub(crate) fn is_recording(&self) -> bool {
        matches!(self.state.borrow().session, Session::Active(_))
    }

    /// Starts capturing synchronous host calls during `PluginNode::new`'s `Init`.
    #[must_use]
    pub(crate) fn enter_init(&self) -> PhaseGuard<'_> {
        let mut state = self.state.borrow_mut();
        let bounded = !matches!(state.session, Session::Active(_));
        state.phase = Some(ActivePhase {
            kind: PhaseKind::Init { bounded },
            calls: Vec::new(),
            overflowed: false,
        });
        self.active.set(true);
        PhaseGuard { slot: self }
    }

    /// Starts capturing synchronous host calls for one recorded `OutputsFor` or `Update`.
    #[must_use]
    pub(crate) fn enter_recorded_call(&self) -> PhaseGuard<'_> {
        let mut state = self.state.borrow_mut();
        state.phase = Some(ActivePhase {
            kind: PhaseKind::Recorded,
            calls: Vec::new(),
            overflowed: false,
        });
        PhaseGuard { slot: self }
    }

    /// Appends one synchronous non-log host call if a phase is active.
    pub(crate) fn record_host_call(&self, kind: HostCallKind, response: &HostResponse) {
        let mut state = self.state.borrow_mut();
        let Some(phase) = &mut state.phase else {
            return;
        };
        if matches!(phase.kind, PhaseKind::Init { bounded: true })
            && phase.calls.len() >= MAX_INIT_HOST_CALLS
        {
            phase.overflowed = true;
            return;
        }
        phase.calls.push(RecordedHostCall {
            kind,
            response: response.clone(),
        });
    }

    /// Records the node's `Init` snapshot once `PluginNode::new` validates its ports.
    pub(crate) fn finish_init(&self, info: InitSnapshot) {
        let mut state = self.state.borrow_mut();
        let port_count = info.outputs.len();
        if let Session::Active(active) = &mut state.session
            && let Err(error) = bind_active_to_init(active, &info, port_count)
        {
            state.session = Session::Failed(error);
            self.active.set(false);
        }
        state.init = Some(info);
    }

    /// Starts a recording on this node link.
    pub(crate) fn start(
        &self,
        config: RecordConfig,
        last_read: Option<Licence>,
        has_updated: bool,
        received_licence: Licence,
    ) -> Result<(), RecordError> {
        let mut state = self.state.borrow_mut();
        if matches!(state.session, Session::Active(_)) {
            return Err(RecordError::AlreadyRecording);
        }
        check_start_licence(
            config.read_licence,
            last_read,
            has_updated,
            received_licence,
            config.initial_outputs.as_deref(),
        )?;
        let mut active = ActiveRecording {
            remaining: config.max_bytes,
            description: config.description,
            use_init_settings: config.use_init_settings,
            has_initial_outputs: config.initial_outputs.is_some(),
            unanchored_default: has_updated,
            initial_rng: None,
            outputs_for: Vec::new(),
            steps: Vec::new(),
            output_cache: None,
            pending_initial_outputs: config.initial_outputs,
        };
        if let Some(info) = &state.init {
            bind_active_to_init(&mut active, info, info.outputs.len())?;
        }
        state.session = Session::Active(active);
        self.active.set(true);
        Ok(())
    }

    /// Stops the active recording and returns it, or the error that ended it.
    pub(crate) fn stop(&self) -> Result<Recording, RecordError> {
        let mut state = self.state.borrow_mut();
        let session = core::mem::take(&mut state.session);
        self.active.set(false);
        match session {
            Session::Idle => Err(RecordError::NotRecording),
            Session::Failed(error) => Err(error),
            Session::Active(active) => {
                let Some(init) = state.init.clone() else {
                    return Err(RecordError::NodeNotInitialized);
                };
                Ok(Recording {
                    initial_rng: active.initial_rng,
                    outputs_for: active.outputs_for,
                    steps: active.steps,
                    ..init.into_recording(active.description)
                })
            }
        }
    }

    /// Stops the active recording with `error` without adding the current step.
    pub(crate) fn fail(&self, error: RecordError) {
        let mut state = self.state.borrow_mut();
        if matches!(state.session, Session::Active(_)) {
            state.session = Session::Failed(error);
            self.active.set(false);
        }
    }

    /// Records one `OutputsFor` call if a recording is active.
    pub(crate) fn record_outputs_for(
        &self,
        inputs: &[Schema],
        host_calls: Vec<RecordedHostCall>,
        outputs: Option<Vec<Schema>>,
    ) {
        let mut state = self.state.borrow_mut();
        let Session::Active(active) = &mut state.session else {
            return;
        };
        let before_step = active.steps.len();
        let entry = RecordedOutputsFor {
            before_step,
            inputs: inputs.to_vec(),
            host_calls,
            outputs,
        };
        if let Err(error) = active.charge(|| codec::derivation_size(&entry)) {
            state.session = Session::Failed(error);
            self.active.set(false);
            return;
        }
        active.outputs_for.push(entry);
    }

    /// Commits one completed `Update` step if recording is active, enforcing export licence on
    /// outputs before writing anything.
    pub(crate) fn record_step(&self, step: PendingStep<'_>) {
        let mut state = self.state.borrow_mut();
        let Session::Active(active) = &mut state.session else {
            return;
        };
        if let Err(error) = check_post_update_licence(step.received_licence, &step.outcome) {
            state.session = Session::Failed(error);
            self.active.set(false);
            return;
        }
        let position = if active.steps.is_empty() {
            active.initial_rng = Some(step.rng_before.clone());
            if !step.starting_over
                && !active.has_initial_outputs
                && let Some(slots) = &mut active.output_cache
            {
                for slot in slots {
                    *slot = CachedOutput::Unanchored;
                }
            }
            StepPosition::First
        } else {
            StepPosition::Later
        };
        let (starting_over, inputs) = normalize_step_inputs(position, &step);
        let outcome = finalize_outcome(active.output_cache.as_mut(), step.outcome);
        let recorded = RecordedStep {
            now: step.now,
            starting_over,
            load_older: step.load_older,
            inputs,
            results: step.results,
            host_calls: step.host_calls,
            outcome,
        };
        let rng = active.steps.is_empty().then_some(&step.rng_before);
        if let Err(error) = active.charge(|| codec::step_size(&recorded, rng)) {
            state.session = Session::Failed(error);
            self.active.set(false);
            return;
        }
        active.steps.push(recorded);
    }
}

/// Data collected during one `PluginNode::update` call to commit into the active recording.
pub(crate) struct PendingStep<'a> {
    pub(crate) now: Timestamp,
    pub(crate) starting_over: bool,
    pub(crate) load_older: Option<Timestamp>,
    pub(crate) rng_before: Rng,
    pub(crate) inputs: &'a [Input<'a>],
    pub(crate) changes: &'a [&'a [Change]],
    pub(crate) gates: &'a [Option<OrderGate>],
    pub(crate) results: Vec<RecordedCallResult>,
    pub(crate) host_calls: Vec<RecordedHostCall>,
    pub(crate) received_licence: Licence,
    pub(crate) outcome: RawStepOutcome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StepPosition {
    First,
    Later,
}

/// Raw outcome of one `PluginNode::update` call before hashing into [`StepOutcome`].
pub(crate) enum RawStepOutcome {
    Changes {
        outputs: Vec<Vec<Change>>,
        update_again: bool,
    },
    Error(String),
}

/// Checks whether an update's inputs and licences allow recording before invoking the plugin.
pub(crate) fn check_pre_update_licence(
    read_licence: Option<Licence>,
    received_licence: Licence,
    inputs: &[Input<'_>],
    changes: &[&[Change]],
) -> Result<(), RecordError> {
    let Some(read) = read_licence else {
        return Err(RecordError::UnknownLicence);
    };
    if read.export == LicenceRule::Forbidden || received_licence.export == LicenceRule::Forbidden {
        return Err(RecordError::ExportForbidden);
    }
    for input in inputs {
        if input.dataset.licence().export == LicenceRule::Forbidden {
            return Err(RecordError::ExportForbidden);
        }
        check_changes_export(input.changes)?;
    }
    for port_changes in changes {
        check_changes_export(port_changes)?;
    }
    Ok(())
}

/// Redacts a `storage.get` [`CallResult`] into a [`StoreReadMarker`], dropping the raw bytes.
pub(crate) fn redact_call_result(
    result: CallResult,
    storage_key: Option<String>,
) -> RecordedCallResult {
    let Some(key) = storage_key else {
        return RecordedCallResult::Call(result);
    };
    match result.outcome {
        Ok(encoded) => {
            // Decode `Option<Vec<u8>>` to capture only the byte length and discard the bytes.
            // Never fall back to storing raw bytes even on malformed input (ADR 0074).
            let len = match Option::<Vec<u8>>::decode(&encoded) {
                Ok(Some(bytes)) => Some(bytes.len()),
                Ok(None) => None,
                Err(_) => Some(encoded.len()),
            };
            RecordedCallResult::StoreRead(StoreReadMarker {
                id: result.id,
                key,
                len,
            })
        }
        Err(error) => RecordedCallResult::Call(CallResult {
            id: result.id,
            outcome: Err(error),
        }),
    }
}

/// Checks that no dataset in `recording` forbids `export` (defense in depth for `encode`).
pub(crate) fn check_recording_export_licence(recording: &Recording) -> Result<(), RecordError> {
    for step in &recording.steps {
        for port in &step.inputs {
            check_changes_export(port)?;
        }
        if let StepOutcome::Changes { outputs, .. } = &step.outcome {
            for port in outputs {
                check_changes_export(port)?;
            }
        }
    }
    Ok(())
}

fn bind_active_to_init(
    active: &mut ActiveRecording,
    info: &InitSnapshot,
    port_count: usize,
) -> Result<(), RecordError> {
    if info.overflowed {
        return Err(RecordError::TooManyInitHostCalls);
    }
    if active.use_init_settings {
        active.description.settings.clone_from(&info.settings);
    } else if active.description.settings != info.settings {
        return Err(RecordError::SettingsMismatch);
    }
    if active.remaining.is_some() {
        let header = info.clone().into_recording(active.description.clone());
        active.charge(|| codec::header_size(&header))?;
    }
    let cache = if let Some(initial) = active.pending_initial_outputs.take() {
        if initial.len() != port_count {
            return Err(RecordError::OutputPortCountMismatch {
                expected: port_count,
                got: initial.len(),
            });
        }
        initial
            .into_iter()
            .map(|slot| slot.map_or(CachedOutput::Empty, CachedOutput::Dataset))
            .collect()
    } else {
        let default_slot = if active.unanchored_default {
            CachedOutput::Unanchored
        } else {
            CachedOutput::Empty
        };
        vec![default_slot; port_count]
    };
    active.output_cache = Some(cache);
    Ok(())
}

fn check_start_licence(
    explicit_read: Option<Licence>,
    last_read: Option<Licence>,
    has_updated: bool,
    received_licence: Licence,
    initial_outputs: Option<&[Option<Dataset>]>,
) -> Result<(), RecordError> {
    if received_licence.export == LicenceRule::Forbidden {
        return Err(RecordError::ExportForbidden);
    }
    if let Some(licence) = explicit_read
        && licence.export == LicenceRule::Forbidden
    {
        return Err(RecordError::ExportForbidden);
    }
    match last_read {
        Some(licence) if licence.export == LicenceRule::Forbidden => {
            return Err(RecordError::ExportForbidden);
        }
        None if has_updated => return Err(RecordError::UnknownLicence),
        Some(_) | None => {}
    }
    if let Some(outputs) = initial_outputs {
        for slot in outputs.iter().flatten() {
            if slot.licence().export == LicenceRule::Forbidden {
                return Err(RecordError::ExportForbidden);
            }
        }
    }
    Ok(())
}

fn check_post_update_licence(
    received_licence: Licence,
    outcome: &RawStepOutcome,
) -> Result<(), RecordError> {
    if received_licence.export == LicenceRule::Forbidden {
        return Err(RecordError::ExportForbidden);
    }
    if let RawStepOutcome::Changes { outputs, .. } = outcome {
        for port_changes in outputs {
            check_changes_export(port_changes)?;
        }
    }
    Ok(())
}

fn check_changes_export(changes: &[Change]) -> Result<(), RecordError> {
    for change in changes {
        if change_dataset(change).licence().export == LicenceRule::Forbidden {
            return Err(RecordError::ExportForbidden);
        }
    }
    Ok(())
}

fn change_dataset(change: &Change) -> &Dataset {
    match change {
        Change::Reset(dataset)
        | Change::Append(dataset)
        | Change::UpdateLast(dataset)
        | Change::Revise { with: dataset, .. } => dataset,
    }
}

/// On step 0 of a mid-session recording (`!starting_over`), replaces incremental input changes
/// with a `Reset` of each ungated input's full dataset and sets `starting_over = true` so replay
/// can initialize a fresh plugin instance.
///
/// Inputs behind a live-order gate instead receive a 0-row schema-preserving reset followed by any
/// post-gate changes from step 0 so historical or disarmed pre-gate orders never leak into the
/// recording.
fn normalize_step_inputs(
    position: StepPosition,
    step: &PendingStep<'_>,
) -> (bool, Vec<Vec<Change>>) {
    if position == StepPosition::First && !step.starting_over {
        let resets = step
            .inputs
            .iter()
            .enumerate()
            .map(|(port, input)| {
                let is_gated = step.gates.get(port).is_some_and(Option::is_some);
                let passed = step.changes.get(port).copied().unwrap_or_default();
                if is_gated {
                    gated_mid_session_input(input.dataset, passed)
                } else {
                    vec![Change::Reset(input.dataset.clone())]
                }
            })
            .collect();
        (true, resets)
    } else {
        let copied = step.changes.iter().map(|port| port.to_vec()).collect();
        (step.starting_over, copied)
    }
}

fn gated_mid_session_input(dataset: &Dataset, passed: &[Change]) -> Vec<Change> {
    if matches!(passed.first(), Some(Change::Reset(_))) {
        return passed.to_vec();
    }
    let empty = dataset
        .copy_rows(dataset.row_count()..dataset.row_count())
        .unwrap_or_else(|| dataset.clone());
    let mut changes = Vec::with_capacity(1 + passed.len());
    changes.push(Change::Reset(empty));
    changes.extend(passed.iter().cloned());
    changes
}

fn finalize_outcome(cache: Option<&mut Vec<CachedOutput>>, raw: RawStepOutcome) -> StepOutcome {
    match raw {
        RawStepOutcome::Error(message) => StepOutcome::Error(message),
        RawStepOutcome::Changes {
            outputs,
            update_again,
        } => {
            let (port_hashes, combined_hash) = update_output_cache(cache, &outputs);
            StepOutcome::Changes {
                outputs,
                port_hashes,
                outputs_hash: combined_hash,
                update_again,
            }
        }
    }
}

fn update_output_cache(
    cache: Option<&mut Vec<CachedOutput>>,
    outputs: &[Vec<Change>],
) -> (Vec<PortHash>, Option<u64>) {
    let Some(slots) = cache else {
        return (vec![PortHash::Unanchored; outputs.len()], None);
    };
    if slots.len() != outputs.len() {
        return (vec![PortHash::Unanchored; outputs.len()], None);
    }
    for (slot, changes) in slots.iter_mut().zip(outputs) {
        apply_changes_to_cache(slot, changes);
    }
    let port_hashes: Vec<PortHash> = slots
        .iter()
        .map(|slot| match slot {
            CachedOutput::Empty => PortHash::Empty,
            CachedOutput::Dataset(dataset) => PortHash::Dataset(dataset_hash(dataset)),
            CachedOutput::Unanchored => PortHash::Unanchored,
        })
        .collect();
    let anchored: Option<Vec<Option<&Dataset>>> = slots
        .iter()
        .map(|slot| match slot {
            CachedOutput::Empty => Some(None),
            CachedOutput::Dataset(dataset) => Some(Some(dataset)),
            CachedOutput::Unanchored => None,
        })
        .collect();
    let combined = anchored.map(|datasets| outputs_hash(&datasets));
    (port_hashes, combined)
}

fn apply_changes_to_cache(slot: &mut CachedOutput, changes: &[Change]) {
    for change in changes {
        match change {
            Change::Reset(dataset) => *slot = CachedOutput::Dataset(dataset.clone()),
            Change::Append(_) | Change::UpdateLast(_) | Change::Revise { .. } => match slot {
                CachedOutput::Dataset(dataset) => {
                    if change.apply(dataset).is_err() {
                        *slot = CachedOutput::Unanchored;
                    }
                }
                CachedOutput::Empty | CachedOutput::Unanchored => {
                    *slot = CachedOutput::Unanchored;
                }
            },
        }
    }
}
