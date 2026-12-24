//! Host calls: what a plugin asks the host through its `achart::host_call` import (ADR 0014).
//!
//! The plugin writes a [`HostRequest`] into a buffer from its own `alloc` and passes it to
//! `host_call(ptr, len) -> u64`. The host frees the request, and answers with a
//! [`HostResponse`] in a buffer it gets from the plugin's `alloc`, which the plugin frees.
//!
//! A call the host can answer from its own state, such as [`HostRequest::Log`], gets its answer
//! at once. A call that needs I/O, such as [`HostRequest::StorageGet`], gets
//! [`HostResponse::Pending`] with an id, and its result arrives as a [`CallResult`] in a later
//! Update, its value encoded as the call's [`CallValue`] (ADR 0021). A plugin that no longer
//! wants a result sends [`HostRequest::Forget`], and the host throws it away.
//!
//! [`HostRequest::Http`] sends an HTTP request through the host, and its result is an
//! [`HttpResponse`] (ADR 0022).
//!
//! [`HostRequest::Connect`] opens a WebSocket connection, whose call gets a result for each
//! [`SocketEvent`] until the connection ends, and [`HostRequest::Send`] sends a message on it
//! (ADR 0024). [`HostRequest::EventStream`] follows a stream of server-sent events, whose call
//! gets the same events (ADR 0025).
//!
//! [`HostRequest::Publish`] publishes a message on the bus, and [`HostRequest::Subscribe`]
//! subscribes to a topic, whose call gets a result for each message published on it
//! (ADR 0029).
//!
//! [`HostRequest::CallService`] sends a request to the plugin that provides a service, whose
//! result is the answer. That plugin gets the request as a [`ServiceRequest`] result of its
//! [`HostRequest::Serve`] call, and answers it with [`HostRequest::Respond`] (ADR 0046).
//!
//! [`HostRequest::HandleCommands`] takes the commands the app runs, whose call gets an
//! [`Invocation`](crate::commands::Invocation) result for each (ADR 0052).
//!
//! [`HostRequest::CommandState`] tells the host whether one of the plugin's toggle commands is
//! on, so the app's menus and command palette can mark it (ADR 0078), and
//! [`HostRequest::CommandAvailability`] whether one of its commands is enabled, disabled or
//! hidden (ADR 0078).
//!
//! [`HostRequest::ConnectionState`] tells the host how a source's connection to its data
//! stands, so the app's status bar can show it (ADR 0064).
//!
//! [`HostRequest::QuotedEntries`] takes the entries a source's quotes instance is to quote, whose
//! call gets a result for each set, and [`HostRequest::ReportQuotes`] reports their prices
//! (ADR 0102).
//!
//! [`HostRequest::MeasureText`] measures a run of text for a panel, and the host answers it at
//! once with [`HostResponse::Value`], the one call that gets a value without a later Update
//! (ADR 0063).
//!
//! [`HostRequest::WriteClipboard`] puts the text a panel's user copied or cut on the system
//! clipboard (ADR 0009).
//!
//! [`HostRequest::RequestOrder`] asks for an order in the user's name, for a panel whose user just
//! pressed something, and its call gets the [`OrderNews`](crate::orders::OrderNews) about it.
//! [`HostRequest::CanOrder`] says whether the user has connected the panel to a broker (ADR 0105).
//!
//! Each of the four network calls ends with a list of [`SecretUse`]s, with which the host puts the
//! user's tokens and signatures into the call without the plugin seeing them (ADR 0026).
//!
//! A refusal and a failed result carry a [`HostError`], whose [`ErrorKind`] a plugin can act on
//! without parsing the message.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use achart_draw::text::Run;

use crate::commands::Availability;
use crate::orders::EncodedOrder;
use crate::read::Reader;
use crate::shell::{ShellCall, is_shell_call};
use crate::tool::{read_font, read_weight, write_font, write_weight};
use crate::write::Writer;
use crate::{DecodeError, TooLarge};

mod http;
mod secret;
mod service;
mod socket;
mod value;

pub use http::{HttpMethod, HttpResponse};
pub use secret::{
    KeyForm, MacAlgorithm, MessagePart, SecretPlace, SecretUse, Signature, SignatureEncoding,
};
pub use service::ServiceRequest;
pub use socket::{SocketEvent, SocketMessage};
pub use value::CallValue;

/// The largest host call the host reads, in bytes. A longer one would only fill the host's
/// memory, and a message a plugin sends through a host call, such as a service's answer, has
/// to fit in one with the call around it.
pub const MAX_HOST_CALL_BYTES: u32 = 64 * 1024;

// The tags of `HostRequest`'s variants.
const LOG: u64 = 0;
const STORAGE_GET: u64 = 1;
const STORAGE_SET: u64 = 2;
const STORAGE_DELETE: u64 = 3;
const STORAGE_KEYS: u64 = 4;
const FORGET: u64 = 5;
const HTTP: u64 = 6;
const CONNECT: u64 = 7;
const SEND: u64 = 8;
const EVENT_STREAM: u64 = 9;
const PUBLISH: u64 = 10;
const SUBSCRIBE: u64 = 11;
const CALL_SERVICE: u64 = 12;
const SERVE: u64 = 13;
const RESPOND: u64 = 14;
const HANDLE_COMMANDS: u64 = 15;
/// Measures text, for a panel or the shell (ADR 0063).
const MEASURE_TEXT: u64 = 16;
// The shell's calls, 17 to 33, 36 and 39, are the `shell` module's `ShellCall` (ADR 0064, ADR 0075).
/// Says whether one of the plugin's toggle commands is on (ADR 0078).
const COMMAND_STATE: u64 = 34;
/// Puts text on the clipboard, for a panel's copy and cut (ADR 0009).
const WRITE_CLIPBOARD: u64 = 35;
/// Says whether one of the plugin's commands is enabled, disabled or hidden (ADR 0078). It
/// follows the shell's Set chart type call, 36.
const COMMAND_AVAILABILITY: u64 = 37;
/// Says how a source's connection stands (ADR 0064).
const CONNECTION_STATE: u64 = 38;
/// Takes the entries to quote, for a source's quotes instance (ADR 0102). It follows the
/// shell's Set active tool call, 39.
const QUOTED_ENTRIES: u64 = 40;
/// Reports quotes, for a source's quotes instance (ADR 0102).
const REPORT_QUOTES: u64 = 41;
/// Claims a name in the plugin's store (ADR 0021).
const STORAGE_CLAIM: u64 = 42;
/// Requests an order in the user's name, for a panel (ADR 0105).
const REQUEST_ORDER: u64 = 43;
/// Whether the user has connected the panel to a broker (ADR 0105).
const CAN_ORDER: u64 = 44;

// The tags of `HostResponse`'s variants.
const DONE: u64 = 0;
const PENDING: u64 = 1;
const ERROR: u64 = 2;
/// A value answered at once, `[3, value: bin]`, as for the text-measure call (ADR 0063).
const VALUE: u64 = 3;

// The tags of a `CallResult`'s outcome.
const OK: u64 = 0;
const FAILED: u64 = 1;

/// A call from a plugin to the host. It borrows its strings from the bytes it was decoded from,
/// so the host reads a log line without copying it twice.
#[derive(Clone, Debug, PartialEq)]
pub enum HostRequest<'a> {
    /// Adds a line to the node's log. It needs no permission, and the host answers
    /// [`HostResponse::Done`].
    Log {
        /// How much the line matters.
        level: LogLevel,
        /// The line.
        message: &'a str,
    },
    /// Reads the value stored under `key` in the plugin's store. It needs the `storage`
    /// permission. The host answers [`HostResponse::Pending`], and the result's value is an
    /// `Option<Vec<u8>>`, `None` if the key holds nothing.
    StorageGet {
        /// The key to read.
        key: &'a str,
    },
    /// Stores `value` under `key` in the plugin's store, in place of what the key held. It
    /// needs the `storage` permission. The host answers [`HostResponse::Pending`], and the
    /// result's value is `()`.
    StorageSet {
        /// The key to write.
        key: &'a str,
        /// What to store.
        value: &'a [u8],
    },
    /// Removes `key` and its value from the plugin's store. Removing a key that holds nothing
    /// succeeds. It needs the `storage` permission. The host answers
    /// [`HostResponse::Pending`], and the result's value is `()`.
    StorageDelete {
        /// The key to remove.
        key: &'a str,
    },
    /// Lists the keys in the plugin's store, in byte order. It needs the `storage` permission.
    /// The host answers [`HostResponse::Pending`], and the result's value is a `Vec<String>`.
    StorageKeys,
    /// Claims `name` in the plugin's store for this node, so no other node of the plugin holds
    /// it, in this process or another. It needs the `storage` permission, and only a node of the
    /// graph may make it. The host answers [`HostResponse::Pending`], and the result's value is a
    /// `bool`: whether this node now holds the name. It then holds it until it is removed or its
    /// plugin is unloaded. A node built anew keeps it by claiming it again by the end of its
    /// first Update.
    StorageClaim {
        /// The name to claim.
        name: &'a str,
    },
    /// Says the plugin no longer wants the result of the pending call `id`. The host throws
    /// the result away, whether it has arrived or not, so it doesn't wake the node. Forgetting
    /// a [`HostRequest::Connect`] closes its connection, and its events stop. It needs no
    /// permission. The host answers [`HostResponse::Done`], or an error of kind
    /// [`ErrorKind::Malformed`] if no call `id` waits for its result.
    Forget {
        /// The id from [`HostResponse::Pending`].
        id: u64,
    },
    /// Sends an HTTP request. It needs the `net` permission for the URL's host. The host
    /// answers [`HostResponse::Pending`], and the result's value is an [`HttpResponse`]
    /// (ADR 0022).
    Http {
        /// The method.
        method: HttpMethod,
        /// An absolute URL. It must be `https://`, except that `http://` may reach localhost.
        url: &'a str,
        /// The headers, as name and value, in the order to send them.
        headers: Vec<(&'a str, &'a str)>,
        /// The body, empty for none.
        body: &'a [u8],
        /// The secrets to put into the request, in a header, a query parameter or the body.
        secrets: Vec<SecretUse<'a>>,
    },
    /// Opens a WebSocket connection. It needs the `net` permission for the URL's host. The
    /// host answers [`HostResponse::Pending`], and the call gets a result for each
    /// [`SocketEvent`] until [`SocketEvent::Closed`] or a failed result ends it (ADR 0024).
    Connect {
        /// An absolute URL. It must be `wss://`, except that `ws://` may reach localhost.
        url: &'a str,
        /// The subprotocols to offer the server, in order of preference, none twice.
        protocols: Vec<&'a str>,
        /// The secrets to put into the URL's query.
        secrets: Vec<SecretUse<'a>>,
    },
    /// Sends a message on the connection that call `id` opened, once its
    /// [`SocketEvent::Opened`] has arrived. The host answers [`HostResponse::Done`].
    Send {
        /// The connect call's id, from [`HostResponse::Pending`].
        id: u64,
        /// What to send.
        message: SocketMessage<'a>,
        /// The secrets to put into the message, in place of markers.
        secrets: Vec<SecretUse<'a>>,
    },
    /// Follows a stream of server-sent events with a `GET`. It needs the `net` permission for
    /// the URL's host. The host answers [`HostResponse::Pending`], and the call gets a result
    /// for each [`SocketEvent`] as a [`HostRequest::Connect`] does, with a
    /// [`SocketEvent::ServerEvent`] for each event the server sends (ADR 0025).
    EventStream {
        /// An absolute URL. It must be `https://`, except that `http://` may reach localhost.
        url: &'a str,
        /// The headers, as name and value, in the order to send them.
        headers: Vec<(&'a str, &'a str)>,
        /// The secrets to put into the request, in a header or a query parameter.
        secrets: Vec<SecretUse<'a>>,
    },
    /// Publishes `message` on the bus under `topic`. It needs the `bus` permission to publish
    /// on the topic. The host answers [`HostResponse::Done`], and the message reaches the
    /// topic's subscribers after the step (ADR 0029).
    Publish {
        /// The topic, 1 to 64 bytes of `a-z`, `0-9`, `.`, `-` and `_`.
        topic: &'a str,
        /// The message, MessagePack in the layout the topic defines.
        message: &'a [u8],
    },
    /// Subscribes to `topic` on the bus. It needs the `bus` permission to subscribe to the
    /// topic. The host answers [`HostResponse::Pending`], and the call gets a result for each
    /// message published on the topic, whose value is the message as a `Vec<u8>`, until the
    /// plugin forgets the call or a failed result ends it (ADR 0029).
    Subscribe {
        /// The topic.
        topic: &'a str,
    },
    /// Sends `request` to the plugin the host picked to provide `service`. The plugin's
    /// services must say it needs `service`. The host answers [`HostResponse::Pending`], and
    /// the call's result, after the step its provider answers in, is the answer as a
    /// `Vec<u8>` (ADR 0046).
    CallService {
        /// The service's name, 1 to 64 bytes of `a-z`, `0-9`, `.`, `-` and `_`.
        service: &'a str,
        /// The request, bytes in the layout the service's contract defines, usually MessagePack.
        request: &'a [u8],
    },
    /// Answers the requests other plugins send to `service`, which the plugin's services must
    /// say it provides. The host answers [`HostResponse::Pending`], and the call gets a result
    /// for each request, whose value is a [`ServiceRequest`], until the plugin forgets the
    /// call or a failed result ends it (ADR 0046).
    Serve {
        /// The service's name.
        service: &'a str,
    },
    /// Answers request `request`, the [`ServiceRequest::id`] the plugin got it with. The host
    /// answers [`HostResponse::Done`], and the answer reaches the plugin that sent the request
    /// after the step (ADR 0046).
    Respond {
        /// The request's id.
        request: u64,
        /// The answer, bytes in the layout the service's contract defines.
        response: &'a [u8],
    },
    /// Takes the commands the app runs from those the plugin declares in its
    /// `achart.commands` section. The host answers [`HostResponse::Pending`], and the call gets
    /// a result for each command the app runs on the node, whose value is an
    /// [`Invocation`](crate::commands::Invocation), until the plugin forgets the call or a
    /// failed result ends it (ADR 0052).
    HandleCommands,
    /// Measures a run of text as the host's frontend draws it, for a panel's layout, carets and
    /// hit-testing in text (ADR 0063). The host answers it at once with
    /// [`HostResponse::Value`], whose value is the run's
    /// [`Metrics`](achart_draw::text::Metrics), during a panel's Theme, View, Input and
    /// App data. It refuses it as Denied during an Update or an `OutputsFor`, so a node's outputs can't come
    /// to depend on the fonts of the machine.
    MeasureText(Run<'a>),
    /// One of the shell's calls, which change the app for the user, tags 17 to 33, 36 and 39
    /// (ADR 0064, ADR 0075).
    /// The host answers it at once with [`HostResponse::Value`], whose value is `()` or the id
    /// [`ShellCall::answer`] names, while the shell handles an Input that
    /// [`acts`](crate::shell::ShellInput::acts) or one of its commands, and refuses it as Denied
    /// at any other time and from any other plugin.
    Shell(ShellCall<'a>),
    /// Says whether `command`, one of the plugin's commands that its `achart.commands` section
    /// flags as a toggle, is on (ADR 0078). It needs no permission, and the host answers
    /// [`HostResponse::Done`]. The host keeps the latest report of each command while the
    /// instance that made it runs, and shows it in the app's menus and command palette.
    CommandState {
        /// The command's id.
        command: &'a str,
        /// Whether it is on.
        on: bool,
    },
    /// Says whether `command`, one of the commands in the plugin's `achart.commands` section,
    /// is enabled, disabled or hidden (ADR 0078). It needs no permission,
    /// and the host answers [`HostResponse::Done`]. The host keeps the latest report as it
    /// keeps a [`CommandState`](Self::CommandState), and a command with no report that holds is
    /// enabled.
    CommandAvailability {
        /// The command's id.
        command: &'a str,
        /// Whether the user can see and run it.
        availability: Availability,
    },
    /// Reports whether the node is connected to its data source, such as an exchange's
    /// WebSocket (ADR 0064). A source's quotes instance reports its own connection with it too
    /// (ADR 0102). It needs no permission, and the host answers
    /// [`HostResponse::Done`]. Catalogs, palette instances and the shell are refused it. The
    /// host keeps the latest report until the next or until the node is rebuilt, and the shell
    /// shows it beside the charts the node is the source of.
    ConnectionState(ConnectionState),
    /// Takes the entries a source's quotes instance is to quote (ADR 0102). The host answers
    /// [`HostResponse::Pending`], and the call gets a result with the whole set each time it
    /// changes, which [`decode_entries`](crate::quotes::decode_entries) reads. It needs no
    /// permission, and only a quotes instance may make it, once, while it is built.
    QuotedEntries,
    /// Reports the prices of entries in the set (ADR 0102). The host answers
    /// [`HostResponse::Done`] and keeps the latest answer for each entry of the set, and
    /// drops those for other entries. It needs no permission, and only a quotes instance may
    /// make it.
    ReportQuotes {
        /// A [`Report`](crate::quotes::Report), encoded.
        report: &'a [u8],
    },
    /// Puts `text` on the system clipboard in place of what it held, for a copy or a cut in a
    /// panel's text field (ADR 0009). The host takes it only while a panel handles an Input,
    /// with the `clipboard` permission, and while what the node read allows export. It answers
    /// [`HostResponse::Done`].
    ///
    /// Reading the clipboard has no call: on the platform's paste chord in a panel's text field,
    /// the host reads it and sends the text as a commit.
    WriteClipboard {
        /// The text, at most the 64 KiB a host call carries.
        text: &'a str,
    },
    /// Asks for an order in the user's name, at the broker the user connected the panel to
    /// (ADR 0105).
    ///
    /// The host takes it only while a panel handles a press or a key, once for each, and with the
    /// `orders` permission. A press lasts until the button, the finger or the key comes up, so a
    /// button that acts on release and a drag have their request too. The host answers
    /// [`HostResponse::Pending`], and each [`OrderNews`](crate::orders::OrderNews) arrives as a
    /// result of the call until the last. Forgetting the call only stops the news: the order goes
    /// on.
    ///
    /// The call names no broker. A plugin can't choose one and never learns which it is.
    RequestOrder(EncodedOrder),
    /// Asks whether the user has connected the panel to a broker, so that a
    /// [`RequestOrder`](Self::RequestOrder) can reach one. The host answers a `bool` at once, in a
    /// [`HostResponse::Value`], while the panel answers any of its messages. Without the `orders`
    /// permission it is `false`. It asks the panel for
    /// a View when the answer changes.
    CanOrder,
}

/// How much a log line matters, from [`LogLevel::Error`] down to [`LogLevel::Trace`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LogLevel {
    /// Something failed.
    Error,
    /// Something looks wrong but the plugin carries on.
    Warn,
    /// Something a user may want to know.
    Info,
    /// Detail for the plugin's author.
    Debug,
    /// More detail than [`LogLevel::Debug`].
    Trace,
}

impl LogLevel {
    const ALL: [Self; 5] = [
        Self::Error,
        Self::Warn,
        Self::Info,
        Self::Debug,
        Self::Trace,
    ];

    /// The level's number on the wire: 0 for [`LogLevel::Error`] up to 4 for
    /// [`LogLevel::Trace`].
    fn tag(self) -> u64 {
        match self {
            Self::Error => 0,
            Self::Warn => 1,
            Self::Info => 2,
            Self::Debug => 3,
            Self::Trace => 4,
        }
    }

    fn from_tag(tag: u64) -> Option<Self> {
        Self::ALL.into_iter().find(|level| level.tag() == tag)
    }
}

impl<'a> HostRequest<'a> {
    /// Encodes the request.
    ///
    /// # Errors
    ///
    /// [`TooLarge`] if a string is longer than `u32::MAX` bytes.
    #[expect(clippy::too_many_lines, reason = "one short arm per kind of call")]
    pub fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        match self {
            Self::Log { level, message } => {
                writer.array(3);
                writer.uint(LOG);
                writer.uint(level.tag());
                writer.str(message);
            }
            Self::StorageGet { key } => {
                writer.array(2);
                writer.uint(STORAGE_GET);
                writer.str(key);
            }
            Self::StorageSet { key, value } => {
                writer.array(3);
                writer.uint(STORAGE_SET);
                writer.str(key);
                writer.bin_len(value.len());
                writer.raw(value);
            }
            Self::StorageDelete { key } => {
                writer.array(2);
                writer.uint(STORAGE_DELETE);
                writer.str(key);
            }
            Self::StorageKeys => write_bare(&mut writer, STORAGE_KEYS),
            Self::StorageClaim { name } => {
                writer.array(2);
                writer.uint(STORAGE_CLAIM);
                writer.str(name);
            }
            Self::Forget { id } => {
                writer.array(2);
                writer.uint(FORGET);
                writer.uint(*id);
            }
            Self::Http {
                method,
                url,
                headers,
                body,
                ..
            } => write_http(&mut writer, *method, url, headers, body),
            Self::Connect { url, protocols, .. } => {
                socket::write_connect(&mut writer, CONNECT, url, protocols);
            }
            Self::Send { id, message, .. } => socket::write_send(&mut writer, SEND, *id, *message),
            Self::EventStream { url, headers, .. } => write_event_stream(&mut writer, url, headers),
            Self::Publish { topic, message } => write_publish(&mut writer, topic, message),
            Self::Subscribe { topic } => write_subscribe(&mut writer, topic),
            Self::CallService { service, request } => {
                service::write_call_service(&mut writer, CALL_SERVICE, service, request);
            }
            Self::Serve { service } => service::write_serve(&mut writer, SERVE, service),
            Self::Respond { request, response } => {
                service::write_respond(&mut writer, RESPOND, *request, response);
            }
            Self::HandleCommands => write_bare(&mut writer, HANDLE_COMMANDS),
            Self::MeasureText(run) => write_measure_text(&mut writer, run),
            Self::Shell(call) => call.write(&mut writer),
            Self::CommandState { command, on } => write_command_state(&mut writer, command, *on),
            Self::CommandAvailability {
                command,
                availability,
            } => write_command_availability(&mut writer, command, *availability),
            Self::WriteClipboard { text } => {
                writer.array(2);
                writer.uint(WRITE_CLIPBOARD);
                writer.str(text);
            }
            Self::ConnectionState(state) => {
                writer.array(2);
                writer.uint(CONNECTION_STATE);
                writer.uint(state.tag());
            }
            Self::QuotedEntries => write_bare(&mut writer, QUOTED_ENTRIES),
            Self::ReportQuotes { report } => {
                writer.array(2);
                writer.uint(REPORT_QUOTES);
                writer.bin_len(report.len());
                writer.raw(report);
            }
            Self::RequestOrder(order) => {
                writer.array(3);
                writer.uint(REQUEST_ORDER);
                writer.raw(order.encoded());
            }
            Self::CanOrder => write_bare(&mut writer, CAN_ORDER),
        }
        // The network calls each end with their secret uses.
        if let Some(secrets) = self.secrets() {
            secret::write_uses(&mut writer, secrets);
        }
        writer.finish()
    }

    /// The secret uses of a network call, which ends with them, or `None` for another call.
    #[must_use]
    pub fn secrets(&self) -> Option<&[SecretUse<'a>]> {
        match self {
            Self::Http { secrets, .. }
            | Self::Connect { secrets, .. }
            | Self::Send { secrets, .. }
            | Self::EventStream { secrets, .. } => Some(secrets),
            Self::Log { .. }
            | Self::StorageGet { .. }
            | Self::StorageSet { .. }
            | Self::StorageDelete { .. }
            | Self::StorageKeys
            | Self::StorageClaim { .. }
            | Self::Forget { .. }
            | Self::Publish { .. }
            | Self::Subscribe { .. }
            | Self::CallService { .. }
            | Self::Serve { .. }
            | Self::Respond { .. }
            | Self::HandleCommands
            | Self::MeasureText(_)
            | Self::Shell(_)
            | Self::CommandState { .. }
            | Self::CommandAvailability { .. }
            | Self::ConnectionState(_)
            | Self::QuotedEntries
            | Self::ReportQuotes { .. }
            | Self::RequestOrder(_)
            | Self::CanOrder
            | Self::WriteClipboard { .. } => None,
        }
    }

    /// Decodes a request. The host gets these bytes from a plugin, so it answers the error
    /// this returns with [`HostResponse::Error`].
    ///
    /// # Errors
    ///
    /// A [`HostError`] of kind [`ErrorKind::UnknownCall`] if the call's tag is one this ABI
    /// doesn't have, or of kind [`ErrorKind::Malformed`] if `bytes` isn't exactly one request.
    pub fn decode(bytes: &'a [u8]) -> Result<Self, HostError> {
        let mut reader = Reader::new(bytes);
        let request = Self::read(&mut reader).map_err(|unread| match unread {
            Unread::Unknown(tag) => HostError {
                kind: ErrorKind::UnknownCall,
                message: format!("there's no host call with tag {tag}"),
            },
            Unread::Malformed(error) => malformed(&error),
        })?;
        reader.end().map_err(|error| malformed(&error))?;
        Ok(request)
    }

    #[expect(clippy::too_many_lines, reason = "one short arm per kind of call")]
    fn read(reader: &mut Reader<'a>) -> Result<Self, Unread> {
        let fields = reader.array("a host call: an array")?;
        let tag = reader.uint("a host call's tag: an integer")?;
        // Each known tag checks its own field count, so a known call with the wrong fields is
        // malformed and only a tag this ABI doesn't have is unknown.
        Ok(match tag {
            LOG => {
                check_fields(fields, 3, "a log host call: an array of 3")?;
                Self::Log {
                    level: read_level(reader)?,
                    message: reader.str("a log message: a str")?,
                }
            }
            STORAGE_GET => {
                check_fields(fields, 2, "a storage get: an array of 2")?;
                Self::StorageGet {
                    key: read_key(reader)?,
                }
            }
            STORAGE_SET => {
                check_fields(fields, 3, "a storage set: an array of 3")?;
                Self::StorageSet {
                    key: read_key(reader)?,
                    value: reader.bin("a stored value: a bin")?,
                }
            }
            STORAGE_DELETE => {
                check_fields(fields, 2, "a storage delete: an array of 2")?;
                Self::StorageDelete {
                    key: read_key(reader)?,
                }
            }
            STORAGE_KEYS => {
                check_fields(fields, 1, "a storage keys call: an array of 1")?;
                Self::StorageKeys
            }
            STORAGE_CLAIM => {
                check_fields(fields, 2, "a storage claim: an array of 2")?;
                Self::StorageClaim {
                    name: reader.str("a claimed name: a str")?,
                }
            }
            FORGET => {
                check_fields(fields, 2, "a forget call: an array of 2")?;
                Self::Forget {
                    id: reader.uint("a call id: an integer")?,
                }
            }
            HTTP => {
                check_fields(fields, 6, "an HTTP request: an array of 6")?;
                read_http(reader)?
            }
            CONNECT => {
                check_fields(fields, 4, "a connect call: an array of 4")?;
                read_connect(reader)?
            }
            SEND => {
                check_fields(fields, 4, "a send call: an array of 4")?;
                read_send(reader)?
            }
            EVENT_STREAM => {
                check_fields(fields, 4, "an event stream call: an array of 4")?;
                read_event_stream(reader)?
            }
            PUBLISH | SUBSCRIBE | HANDLE_COMMANDS => read_bus(reader, tag, fields)?,
            CALL_SERVICE | SERVE | RESPOND => service::read(reader, tag, fields)?,
            MEASURE_TEXT => read_measure_text(reader, fields)?,
            COMMAND_STATE => {
                check_fields(fields, 3, "a command state call: an array of 3")?;
                Self::CommandState {
                    command: reader.str("a command's id: a str")?,
                    on: reader.bool("whether the command is on: a bool")?,
                }
            }
            COMMAND_AVAILABILITY => {
                check_fields(fields, 3, "a command availability call: an array of 3")?;
                Self::CommandAvailability {
                    command: reader.str("a command's id: a str")?,
                    availability: Availability::read(reader)?,
                }
            }
            CONNECTION_STATE => {
                const EXPECTED: &str = "a connection state: 0 connected, 1 connecting, \
                                        2 reconnecting, 3 offline or 4 error";
                check_fields(fields, 2, "a connection state call: an array of 2")?;
                let at = reader.at();
                let state = ConnectionState::from_tag(reader.uint(EXPECTED)?).ok_or(
                    DecodeError::Malformed {
                        expected: EXPECTED,
                        at,
                    },
                )?;
                Self::ConnectionState(state)
            }
            QUOTED_ENTRIES => {
                check_fields(fields, 1, "a quoted entries call: an array of 1")?;
                Self::QuotedEntries
            }
            REPORT_QUOTES => {
                check_fields(fields, 2, "a report quotes call: an array of 2")?;
                Self::ReportQuotes {
                    report: reader.bin("a report of quotes: a bin")?,
                }
            }
            WRITE_CLIPBOARD => {
                check_fields(fields, 2, "a clipboard write: an array of 2")?;
                Self::WriteClipboard {
                    text: reader.str("the text to copy: a str")?,
                }
            }
            REQUEST_ORDER => {
                check_fields(fields, 3, "a request for an order: an array of 3")?;
                Self::RequestOrder(EncodedOrder::read(reader)?)
            }
            CAN_ORDER => {
                check_fields(fields, 1, "a can order call: an array of 1")?;
                Self::CanOrder
            }
            tag if is_shell_call(tag) => Self::Shell(ShellCall::read(reader, tag, fields)?),
            tag => return Err(Unread::Unknown(tag)),
        })
    }
}

/// Why a request didn't read: its tag is one this ABI doesn't have, or it doesn't decode.
enum Unread {
    Unknown(u64),
    Malformed(DecodeError),
}

impl From<DecodeError> for Unread {
    fn from(error: DecodeError) -> Self {
        Self::Malformed(error)
    }
}

/// Checks that a call whose tag is known has the fields its layout gives it.
fn check_fields(
    fields: usize,
    expected_fields: usize,
    expected: &'static str,
) -> Result<(), DecodeError> {
    if fields == expected_fields {
        Ok(())
    } else {
        Err(DecodeError::Malformed { expected, at: 0 })
    }
}

fn read_http<'a>(reader: &mut Reader<'a>) -> Result<HostRequest<'a>, DecodeError> {
    let method = http::read_method(reader)?;
    let url = reader.str("a URL: a str")?;
    let headers = read_headers(reader)?;
    let body = reader.bin("an HTTP body: a bin")?;
    let secrets = secret::read_uses(reader)?;
    Ok(HostRequest::Http {
        method,
        url,
        headers,
        body,
        secrets,
    })
}

/// Writes the start of an HTTP request, up to its secret uses.
fn write_http(
    writer: &mut Writer,
    method: HttpMethod,
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) {
    writer.array(6);
    writer.uint(HTTP);
    writer.uint(method.tag());
    writer.str(url);
    write_headers(writer, headers);
    writer.bin_len(body.len());
    writer.raw(body);
}

/// Writes the start of an event stream call, up to its secret uses.
fn write_event_stream(writer: &mut Writer, url: &str, headers: &[(&str, &str)]) {
    writer.array(4);
    writer.uint(EVENT_STREAM);
    writer.str(url);
    write_headers(writer, headers);
}

/// Writes headers as `[[name: str, value: str], ...]`.
fn write_headers(writer: &mut Writer, headers: &[(&str, &str)]) {
    writer.array(headers.len());
    for (name, value) in headers {
        http::write_header(writer, name, value);
    }
}

/// Reads the headers [`write_headers`] wrote.
fn read_headers<'a>(reader: &mut Reader<'a>) -> Result<Vec<(&'a str, &'a str)>, DecodeError> {
    let len = reader.array("HTTP headers: an array")?;
    let mut headers = reader.vec_for(len);
    for _ in 0..len {
        headers.push(http::read_header(reader)?);
    }
    Ok(headers)
}

fn read_send<'a>(reader: &mut Reader<'a>) -> Result<HostRequest<'a>, DecodeError> {
    let id = reader.uint("a call id: an integer")?;
    let message = socket::read_message(reader)?;
    let secrets = secret::read_uses(reader)?;
    Ok(HostRequest::Send {
        id,
        message,
        secrets,
    })
}

fn read_event_stream<'a>(reader: &mut Reader<'a>) -> Result<HostRequest<'a>, DecodeError> {
    let url = reader.str("a URL: a str")?;
    let headers = read_headers(reader)?;
    let secrets = secret::read_uses(reader)?;
    Ok(HostRequest::EventStream {
        url,
        headers,
        secrets,
    })
}

fn read_connect<'a>(reader: &mut Reader<'a>) -> Result<HostRequest<'a>, DecodeError> {
    let url = reader.str("a URL: a str")?;
    let len = reader.array("subprotocols: an array")?;
    let mut protocols = reader.vec_for(len);
    for _ in 0..len {
        protocols.push(reader.str("a subprotocol: a str")?);
    }
    let secrets = secret::read_uses(reader)?;
    Ok(HostRequest::Connect {
        url,
        protocols,
        secrets,
    })
}

/// Writes a call that is only its tag.
fn write_bare(writer: &mut Writer, tag: u64) {
    writer.array(1);
    writer.uint(tag);
}

fn write_publish(writer: &mut Writer, topic: &str, message: &[u8]) {
    writer.array(3);
    writer.uint(PUBLISH);
    writer.str(topic);
    writer.bin_len(message.len());
    writer.raw(message);
}

fn write_command_state(writer: &mut Writer, command: &str, on: bool) {
    writer.array(3);
    writer.uint(COMMAND_STATE);
    writer.str(command);
    writer.bool(on);
}

fn write_command_availability(writer: &mut Writer, command: &str, availability: Availability) {
    writer.array(3);
    writer.uint(COMMAND_AVAILABILITY);
    writer.str(command);
    writer.uint(availability.tag());
}

fn write_subscribe(writer: &mut Writer, topic: &str) {
    writer.array(2);
    writer.uint(SUBSCRIBE);
    writer.str(topic);
}

/// Reads the bus call with tag `tag` and `fields` fields, after its tag: a publish, a
/// subscribe or a handle-commands call.
fn read_bus<'a>(
    reader: &mut Reader<'a>,
    tag: u64,
    fields: usize,
) -> Result<HostRequest<'a>, Unread> {
    match tag {
        PUBLISH => {
            check_fields(fields, 3, "a publish call: an array of 3")?;
            Ok(HostRequest::Publish {
                topic: reader.str("a topic: a str")?,
                message: reader.bin("a message: a bin")?,
            })
        }
        SUBSCRIBE => {
            check_fields(fields, 2, "a subscribe call: an array of 2")?;
            Ok(HostRequest::Subscribe {
                topic: reader.str("a topic: a str")?,
            })
        }
        HANDLE_COMMANDS => {
            check_fields(fields, 1, "a handle commands call: an array of 1")?;
            Ok(HostRequest::HandleCommands)
        }
        tag => Err(Unread::Unknown(tag)),
    }
}

/// Writes a measure text call: `[16, content: str, size: f32, font, weight]`.
fn write_measure_text(writer: &mut Writer, run: &Run<'_>) {
    writer.array(5);
    writer.uint(MEASURE_TEXT);
    writer.str(run.content);
    writer.f32(run.size);
    write_font(writer, &run.font);
    write_weight(writer, run.weight);
}

/// Reads a measure text call of `fields` fields, after its tag.
fn read_measure_text<'a>(
    reader: &mut Reader<'a>,
    fields: usize,
) -> Result<HostRequest<'a>, DecodeError> {
    check_fields(fields, 5, "a measure text call: an array of 5")?;
    Ok(HostRequest::MeasureText(Run {
        content: reader.str("the text to measure: a str")?,
        size: reader.f32("a font size: an f32")?,
        font: read_font(reader)?,
        weight: read_weight(reader)?,
    }))
}

fn read_key<'a>(reader: &mut Reader<'a>) -> Result<&'a str, DecodeError> {
    reader.str("a storage key: a str")
}

/// The refusal of a host call that doesn't decode.
fn malformed(error: &DecodeError) -> HostError {
    HostError {
        kind: ErrorKind::Malformed,
        message: format!("couldn't decode the host call: {error}"),
    }
}

fn read_level(reader: &mut Reader<'_>) -> Result<LogLevel, DecodeError> {
    let at = reader.at();
    let tag = reader.uint("a log level: an integer")?;
    LogLevel::from_tag(tag).ok_or(DecodeError::Malformed {
        expected: "a log level: 0 to 4",
        at,
    })
}

/// The host's answer to a [`HostRequest`], which `host_call` returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostResponse {
    /// The host did what the call asked, and has nothing to return.
    Done,
    /// The call needs I/O. Its result arrives as a [`CallResult`] with this id in a later
    /// Update. The host numbers a plugin's pending calls without reusing an id.
    Pending {
        /// The call's id.
        id: u64,
    },
    /// Why the host refused the call: it couldn't decode it, doesn't know it, or the plugin
    /// lacks the permission it needs.
    Error(HostError),
    /// The call's value, answered at once, encoded as its kind of call says, as a
    /// [`CallValue`] (ADR 0063).
    Value(Vec<u8>),
}

/// Why the host refused a call, or why a pending call failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostError {
    /// What went wrong, for the plugin to act on.
    pub kind: ErrorKind,
    /// What went wrong, for a person to read.
    pub message: String,
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl core::error::Error for HostError {}

/// What kind of error a [`HostError`] is. [`ABI_VERSION`](crate::ABI_VERSION) fixes the list,
/// so a new kind needs a new version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// The call needs a permission the plugin doesn't have: its manifest doesn't ask for it,
    /// or the user didn't approve it (DESIGN §8).
    Denied,
    /// The host doesn't know the call, which may come from a newer SDK.
    UnknownCall,
    /// The call, or what it asks for, is past one of the host's limits.
    TooLarge,
    /// The host can't read the call: it's empty, outside plugin memory, or doesn't decode.
    Malformed,
    /// The host tried, and the I/O behind the call failed.
    Failed,
}

impl ErrorKind {
    /// Every kind, so a number read off the wire can be matched back to one.
    const ALL: [Self; 5] = [
        Self::Denied,
        Self::UnknownCall,
        Self::TooLarge,
        Self::Malformed,
        Self::Failed,
    ];

    /// The kind's number on the wire (ADR 0020).
    fn tag(self) -> u64 {
        match self {
            Self::Denied => 0,
            Self::UnknownCall => 1,
            Self::TooLarge => 2,
            Self::Malformed => 3,
            Self::Failed => 4,
        }
    }

    fn from_tag(tag: u64) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.tag() == tag)
    }
}

/// Writes the error's two fields, `kind, message: str`, into the array around them.
fn write_error(writer: &mut Writer, error: &HostError) {
    writer.uint(error.kind.tag());
    writer.str(&error.message);
}

fn read_error(reader: &mut Reader<'_>) -> Result<HostError, DecodeError> {
    const EXPECTED: &str = "an error kind: 0 to 4";
    // Taken before reading, so an unknown kind's error points at the kind, not past it.
    let at = reader.at();
    let kind = ErrorKind::from_tag(reader.uint(EXPECTED)?).ok_or(DecodeError::Malformed {
        expected: EXPECTED,
        at,
    })?;
    let message = reader.str("an error message: a str")?.into();
    Ok(HostError { kind, message })
}

impl HostResponse {
    /// Encodes the response.
    ///
    /// # Errors
    ///
    /// [`TooLarge`] if the error message is longer than `u32::MAX` bytes.
    pub fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        match self {
            Self::Done => {
                writer.array(1);
                writer.uint(DONE);
            }
            Self::Pending { id } => {
                writer.array(2);
                writer.uint(PENDING);
                writer.uint(*id);
            }
            Self::Error(error) => {
                writer.array(3);
                writer.uint(ERROR);
                write_error(&mut writer, error);
            }
            Self::Value(value) => {
                writer.array(2);
                writer.uint(VALUE);
                writer.bin_len(value.len());
                writer.raw(value);
            }
        }
        writer.finish()
    }

    /// Decodes a response.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one response.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        let fields = reader.array("a host call's answer: an array")?;
        let tag = reader.uint("a host call's answer's tag: 0 to 3")?;
        let response = match (tag, fields) {
            (DONE, 1) => Self::Done,
            (PENDING, 2) => Self::Pending {
                id: reader.uint("a call id: an integer")?,
            },
            (ERROR, 3) => Self::Error(read_error(&mut reader)?),
            (VALUE, 2) => Self::Value(reader.bin("a call's value: a bin")?.to_vec()),
            _ => {
                return Err(DecodeError::Malformed {
                    expected: "a host call's answer: tag 0 to 3, with its fields",
                    at: 0,
                });
            }
        };
        reader.end()?;
        Ok(response)
    }
}

/// The result of a call the host answered with [`HostResponse::Pending`], delivered in a later
/// Update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallResult {
    /// The id from [`HostResponse::Pending`].
    pub id: u64,
    /// The call's value, encoded as its kind of call says, or why it failed.
    pub outcome: Result<Vec<u8>, HostError>,
}

/// Writes the results as `[[id, 0, value: bin] or [id, 1, kind, message: str], ...]`.
pub(crate) fn write_results(writer: &mut Writer, results: &[CallResult]) {
    writer.array(results.len());
    for result in results {
        match &result.outcome {
            Ok(value) => {
                writer.array(3);
                writer.uint(result.id);
                writer.uint(OK);
                writer.bin_len(value.len());
                writer.raw(value);
            }
            Err(error) => {
                writer.array(4);
                writer.uint(result.id);
                writer.uint(FAILED);
                write_error(writer, error);
            }
        }
    }
}

/// Reads the results [`write_results`] wrote.
pub(crate) fn read_results(reader: &mut Reader<'_>) -> Result<Vec<CallResult>, DecodeError> {
    let len = reader.array("a list of call results: an array")?;
    let mut results = reader.vec_for(len);
    for _ in 0..len {
        results.push(read_result(reader)?);
    }
    Ok(results)
}

fn read_result(reader: &mut Reader<'_>) -> Result<CallResult, DecodeError> {
    const EXPECTED: &str = "a call result: [id, 0, value] or [id, 1, kind, message]";
    const EXPECTED_OUTCOME: &str = "a call result's outcome: 0 or 1";
    let at = reader.at();
    let fields = reader.array(EXPECTED)?;
    // A wrong field count is the whole result's fault, so its error points at the result.
    let wrong_fields = DecodeError::Malformed {
        expected: EXPECTED,
        at,
    };
    // A result of fewer fields would read the next value as its id or outcome.
    if !(3..=4).contains(&fields) {
        return Err(wrong_fields);
    }
    let id = reader.uint("a call id: an integer")?;
    let outcome_at = reader.at();
    let outcome = match reader.uint(EXPECTED_OUTCOME)? {
        OK if fields == 3 => Ok(reader.bin("a call's value: a bin")?.to_vec()),
        FAILED if fields == 4 => Err(read_error(reader)?),
        OK | FAILED => return Err(wrong_fields),
        _ => {
            return Err(DecodeError::Malformed {
                expected: EXPECTED_OUTCOME,
                at: outcome_at,
            });
        }
    };
    Ok(CallResult { id, outcome })
}

/// Whether a source is connected to where its data comes from, as it reports with
/// [`HostRequest::ConnectionState`] (ADR 0064).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    /// Connected, and data arrives.
    Connected,
    /// Connecting for the first time.
    Connecting,
    /// Connecting again after the connection dropped, such as while it waits out a backoff.
    Reconnecting,
    /// Not connected and not trying, such as when the network is down or the source was told
    /// to stop.
    Offline,
    /// Not connected because of an error the source can't recover from by itself, such as a
    /// refused key.
    Error,
}

impl ConnectionState {
    /// Its tag in a [`HostRequest::ConnectionState`] call and in the shell's View.
    #[must_use]
    pub const fn tag(self) -> u64 {
        match self {
            Self::Connected => 0,
            Self::Connecting => 1,
            Self::Reconnecting => 2,
            Self::Offline => 3,
            Self::Error => 4,
        }
    }

    /// The state with tag `tag`, or `None` for a tag no state has.
    #[must_use]
    pub const fn from_tag(tag: u64) -> Option<Self> {
        match tag {
            0 => Some(Self::Connected),
            1 => Some(Self::Connecting),
            2 => Some(Self::Reconnecting),
            3 => Some(Self::Offline),
            4 => Some(Self::Error),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
