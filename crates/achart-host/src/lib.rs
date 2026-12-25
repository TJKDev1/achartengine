//! Plugin host of AChartEngine.
//!
//! The host implements the plugin ABI (ADR 0001): the [`Runtime`] trait that backends implement,
//! [`copy_in`] and [`copy_out`], which move buffers through plugin memory, [`read_manifest`],
//! which reads what a plugin is before it runs, [`PluginNode`], which runs a compute plugin
//! as a node of the graph, and [`HostServices`], which answers a plugin's host calls and keeps
//! its [`Logs`] (ADR 0014), allowing only what its [`Grants`] allow (DESIGN §8). The app keeps
//! each plugin's private store in a [`StorageBackend`] and the names its nodes claim there in
//! [`Claims`] (ADR 0021), sends its HTTP requests and
//! holds its WebSocket connections and event streams in a [`NetBackend`] (ADR 0022, ADR 0024,
//! ADR 0025), and keeps the user's secrets, which the host puts into those calls, in a
//! [`SecretBackend`] (ADR 0026). A [`NodeLink`] carries the results of those calls from a
//! plugin's services to its node, and lets the app arm a live broker, whose node passes its
//! orders on only while armed (ADR 0031). Each link's [`Meter`] records the fuel and time of
//! the node's latest update, and [`reload`] builds a plugin's nodes again from a new module
//! (ADR 0034).
//!
//! [`PluginTool`] runs a plugin with the `tool` role as a drawing tool that the editor of
//! `achart-tools` calls like a native one (ADR 0048). [`PluginSeries`] runs a plugin with the
//! `series` role, one instance per series: it binds the series, feeds it the changes on its
//! inputs, and draws it, refusing every host call the plugin makes (ADR 0065).
//!
//! A plugin with the `panel` role runs as a [`PluginNode`] in the graph and, between steps,
//! as a [`PluginPanel`] on the same instance, which a [`SharedPlugin`] shares: the app sends it
//! the theme's lengths, asks it what to draw and passes it input events (ADR 0063). Its
//! [`HostServices`] answer its text-measure calls with the app's [`Measure`].
//!
//! The app's shell, a plugin with the `shell` role, runs as a [`PluginShell`] outside the
//! graph: the app starts it with its saved state, sends it the theme's lengths, the installed
//! panels and commands, asks it to arrange each window and passes it input events and its
//! commands. While it handles a button press or release, a key press, typed text or one of its
//! commands, its calls that change the app go to the app's [`ShellActions`] (ADR 0064).
//!
//! [`read_settings_schema`] reads the settings a plugin's node takes, [`check_settings`]
//! checks a node's settings against them before the plugin starts, and [`SettingsForm`]
//! describes a form for them that an app draws with its own widgets (ADR 0040). [`resolve`]
//! resolves them from the schema's defaults and ordered layers, [`migrate`] brings a layer
//! written for an older settings version up to the schema's, [`SettingsForm::for_layer`]
//! describes the form for one layer, and [`check_saved_descriptions`] checks a saved graph's
//! descriptions against its saved layers for loaders that build from descriptions alone
//! (ADR 0062).
//!
//! [`read_services`] reads the services a plugin provides to other plugins and needs from
//! them. The app installs them on the [`Bus`], which reports the needs no plugin meets, lists
//! the plugins that need one before it's removed, and sends each request to the provider it
//! picked (ADR 0046).
//!
//! A source's [`PluginCatalog`] runs outside the graph and lists what the source can load for
//! the app, which pages through it with [`Bus::call_catalog`] and checks each entry with
//! [`check_entry`] (ADR 0067). A palette provider's [`PluginPalette`] runs outside the graph
//! too, with a private [`PaletteStorage`] cleared when the plugin's [`ModuleDigest`] changes,
//! and answers `palette.search` and `palette.ask` requests sent with [`Bus::call_palette`]
//! (ADR 0075).
//!
//! A source's [`PluginQuotes`] runs outside the graph as well, and gives the last price and the
//! daily change of the entries the app shows (ADR 0102).
//!
//! [`read_commands`] reads the commands a plugin offers the app, with their keybindings and
//! context-menu entries. The app installs them on the [`Bus`], lists them, and invokes them on
//! the plugin's nodes (ADR 0052).
//!
//! The host doesn't execute WASM itself: a [`Runtime`] backend does, so this crate has no
//! wasmtime dependency and builds for `wasm32` (ADR 0005). `achart-host-wasmtime` is the native
//! backend.
//!
//! The crate is `no_std` + `alloc`, under the same rules as `achart-core` (ADR 0002).

#![no_std]

extern crate alloc;

mod bus;
mod claims;
mod clipboard;
mod event_stream;
mod grants;
mod hand_orders;
mod link;
mod manifest_section;
mod memory;
mod meter;
mod net;
mod node;
mod order_gate;
mod panel_orders;
mod panel_role;
mod plugin_catalog;
mod plugin_palette;
mod plugin_quotes;
mod portless;
mod quote_board;
mod recording;
mod reload;
mod runtime;
mod secrets;
mod series;
mod service_registry;
mod services;
mod settings_form;
mod settings_stack;
mod shell_role;
mod socket;
mod stop;
mod storage;
#[cfg(test)]
mod test_runtime;
mod tool;
mod unanswered;

/// The commands a plugin offers, which [`read_commands`] returns, and what reaches its nodes
/// when the app runs one (ADR 0052).
pub use achart_abi::Commands;
/// The level of a [`LogLine`].
pub use achart_abi::LogLevel;
/// Encodes and decodes the settings a schema's `defaults` and a form give.
pub use achart_abi::SettingsCodec;
/// The messages of the topics the engine defines (ADR 0029, ADR 0052).
pub use achart_abi::bus as topics;
/// The `source.catalog` contract a source's catalog serves (ADR 0067).
pub use achart_abi::catalog;
pub use achart_abi::commands::{
    ChartPoint, Chord, ChordKey, Command, CommandFlags, Invocation, Keybinding, MenuContext,
    MenuEntry,
};
/// The types of a plugin's manifest, which [`read_manifest`] returns (ADR 0012).
pub use achart_abi::manifest;
pub use achart_abi::orders::NewOrder;
/// The `palette.search` and `palette.ask` contracts a palette provider serves (ADR 0075).
pub use achart_abi::palette;
/// The panel messages and their values (ADR 0063), by the name the SDK gives them too.
pub use achart_abi::panel;
/// The `source.quotes` contract a source's quotes instance follows (ADR 0102).
pub use achart_abi::quotes;
/// The services a plugin provides and needs, which [`read_services`] returns (ADR 0046).
pub use achart_abi::services::{Needed, Provided, Services, Version, VersionRange};
/// The types of a plugin's settings schema, which [`read_settings_schema`] returns (ADR 0040).
pub use achart_abi::settings_schema;
/// The shell's messages, its calls and their values (ADR 0064).
pub use achart_abi::shell;
/// The parts of an HTTP request and its response.
pub use achart_abi::{HttpMethod, HttpResponse};
/// The uses of secrets a plugin attaches to its network calls (ADR 0026).
pub use achart_abi::{
    KeyForm, MacAlgorithm, MessagePart, SecretPlace, SecretUse, Signature, SignatureEncoding,
};
/// What a plugin sends on a WebSocket connection, and what reaches it on a connection or an
/// event stream.
pub use achart_abi::{SocketEvent, SocketMessage};
/// What measures a panel's text for [`HostServices::with_measure`], and what it measures
/// (ADR 0063).
pub use achart_draw::text::{Boundary, Measure, Metrics, Run};
/// The editor and drawing types used with [`PluginTool`].
pub use achart_tools as tools;
pub use bus::{
    Bus, BusFull, Delivered, InvokeError, InvokedBy, Listener, MAX_QUEUED_BUS_BYTES,
    MAX_QUEUED_BUS_MESSAGES, MAX_UNANSWERED_REQUESTS, MAX_UNREAD_INVOCATIONS, PluginCommands,
    Reply, Unreached,
};
pub use claims::{Claims, LockReason, MAX_CLAIM_BYTES, MAX_CLAIMS, MAX_CLAIMS_PER_PLUGIN};
pub use clipboard::{Clipboard, MemoryClipboard};
pub use event_stream::{EVENT_STREAM_TYPE, ServerEvents};
pub use grants::Grants;
pub use hand_orders::{
    HAND_ORDER_WAIT, HAND_ORDERS_KIND, HandOrderAct, HandOrderRow, HandOrdersNode,
    HandOrdersOutbox, hand_orders_schema,
};
pub use link::{ArmState, NodeLink, StrategySwitch};
pub use manifest_section::{
    read_commands, read_manifest, read_services, read_settings_schema, with_section,
};
pub use memory::{Region, copy_in, copy_out};
pub use meter::{Clock, MessageUsage, Meter, Metered, PanelUsage, Usage};
pub use net::{
    CannedEventStream, CannedNet, CannedSocket, HttpRequest, MAX_HTTP_RESPONSE_BYTES, NetBackend,
    RESERVED_HEADERS, Scheme, SentMessage, Url,
};
pub use node::PluginNode;
pub use panel_orders::{OrderRefusal, OrderReply, RefusedOrders, RequestedOrder};
pub use panel_role::{PanelCallError, PluginPanel, SharedPlugin};
pub use plugin_catalog::{
    InvalidEntry, InvalidValue, PluginCatalog, ValueProblem, check_entry, check_entry_for,
    check_input_values,
};
pub use plugin_palette::PluginPalette;
pub use plugin_quotes::PluginQuotes;
pub use quote_board::{MAX_REPORTS_PER_UPDATE, Quoted};
pub use recording::{
    DEFAULT_REPLAY_MEMORY_BYTES, DEFAULT_REPLAY_START_FUEL, HostCallKind, MAX_RECORDING_BYTES,
    NodeReplayError, PortHash, RECORDING_FORMAT_VERSION, RecordConfig, RecordError,
    RecordedCallResult, RecordedHostCall, RecordedOutputsFor, RecordedStep, Recording,
    RecordingDecodeError, RecordingEncodeError, ReplayOptions, ReplayPhase, ReplayReport,
    StepOutcome, StoreReadMarker, dataset_hash, outputs_hash, replay_node,
};
pub use reload::{ReloadError, reload};
pub use runtime::{HostCall, Limits, Plugin, PluginError, Runtime};
pub use secrets::{CannedSecrets, Secret, SecretBackend, SecretKind};
pub use series::{
    Binding, DEFAULT_SERIES_MEMORY_BYTES, MAX_RESET_FEED_BYTES, MAX_SERIES_RELOADS, NoHostCalls,
    PluginSeries, SeriesCallError,
};
pub use service_registry::{Dependent, NeedProblem, Provider, UnmetNeed};
pub use services::{
    HistoryPage, HostServices, LogAuthor, LogClock, LogLine, LogSource, Logs, MAX_HOST_CALL_BYTES,
    MAX_LOG_BYTES, MAX_LOG_LINES, MAX_MEASURED_BYTES, MAX_PLUGIN_LOG_BYTES, MAX_PLUGIN_LOG_LINES,
    MAX_SUBSCRIPTIONS_PER_NODE, NumberedLine,
};
pub use settings_form::{
    FormEntry, FormSection, SettingsForm, TargetState, View, check_settings, check_settings_for,
};
pub use settings_stack::{
    DescriptionMismatch, DropReason, Dropped, FieldDiff, FieldDiffKind, Layer, LayerValues,
    LayerWarning, MAX_LAYER_BYTES, Migration, PresetId, ReadLayer, Resolved, SettingsDiff, Source,
    Warning, WarningKind, check_description, check_saved_descriptions, migrate, migrate_for,
    resolve, resolve_for,
};
pub use shell_role::{
    MAX_SHELL_STATE_BYTES, PluginShell, ShellActions, ShellCallError, ShellFailure,
};
pub use socket::{
    MAX_SOCKETS_PER_NODE, MAX_UNREAD_SOCKET_BYTES, MAX_UNREAD_SOCKET_EVENTS, SocketEvents,
    SocketId, SocketRequest, StreamEnded,
};
pub use stop::{StopReason, StopRecord, StopSlot, Stopped, StoppedInstance, Trial};
pub use storage::{
    Completion, MAX_STORAGE_KEY_BYTES, MemoryStorage, ModuleDigest, PaletteStorage, StorageBackend,
    StorageCall,
};
pub use tool::PluginTool;
pub use unanswered::{MAX_UNANSWERED_ORDERS, UnansweredOrder, UnansweredOrders};
