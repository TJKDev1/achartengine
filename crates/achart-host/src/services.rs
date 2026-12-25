//! The host's answers to a plugin's host calls (ADR 0014).

use achart_abi::CallValue;
use achart_abi::commands::Availability;
use achart_abi::manifest::{Orders, Permission, valid_id};
use achart_abi::orders::EncodedOrder;
use achart_abi::quotes::Report;
use achart_abi::shell::ShellCall;
use achart_abi::{
    Commands, ConnectionState, ErrorKind, HostError, HostRequest, HostResponse, HttpMethod,
    LogLevel, SecretUse, Services, SocketMessage,
};
use achart_core::{Licence, LicenceRule, NodeId, Timestamp};
use achart_draw::text::{Measure, Run};
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::fmt;

use crate::bus::{InvokedBy, NoSuchCommand, NotAToggle, Route, UNKNOWN_LICENCE};
use crate::claims::{WaitingClaim, check_name};
use crate::clipboard::Clipboard;
use crate::event_stream::{check_event_stream, refuse_accept};
use crate::grants::GrantCheck;
use crate::link::{Caller, Inbox, InstanceKind, PanelMessage, ShellMessage, StreamState};
use crate::memory::check_inside_memory;
use crate::net::check_request;
use crate::panel_orders::Permitted;
use crate::quote_board::MAX_REPORTS_PER_UPDATE;
use crate::recording::{HostCallKind, host_call_kind};
use crate::secrets::{Keyring, Target};
use crate::shell_role::{ShellActions, answer_shell_call};
use crate::socket::check_connect;
use crate::stop::stop_line;
use crate::{
    Bus, Completion, Delivered, Grants, HostCall, HttpRequest, MAX_SOCKETS_PER_NODE,
    MAX_STORAGE_KEY_BYTES, NetBackend, NodeLink, Plugin, PluginError, Region, SecretBackend,
    SentMessage, ServerEvents, SocketEvents, SocketId, SocketRequest, StopReason, StopRecord,
    StopSlot, Stopped, StoppedInstance, StorageBackend, StorageCall, StrategySwitch, Trial,
    UnansweredOrders, copy_in, copy_out,
};

pub use achart_abi::MAX_HOST_CALL_BYTES;

/// How many subscriptions one node may hold. A sink or panel usually needs one or two, and each
/// one is checked against every message on the bus.
pub const MAX_SUBSCRIPTIONS_PER_NODE: usize = 16;

/// The longest text a panel may measure in one call, in bytes. A line a panel shows is far
/// shorter, and the frontend's shaper takes time in proportion to the text.
pub const MAX_MEASURED_BYTES: usize = 4096;

/// How many lines a [`Logs`] keeps. A plugin that logs more loses its oldest lines.
pub const MAX_LOG_LINES: usize = 1000;

/// How many bytes of messages a [`Logs`] keeps, counted in UTF-8 after it replaces unsafe
/// characters. [`MAX_LOG_LINES`] alone would let 1000 lines of 64 KiB hold 64 MiB per node;
/// with this cap a plugin logging in a loop holds at most 1 MiB of the host's memory between
/// two reads.
pub const MAX_LOG_BYTES: usize = 1024 * 1024;

/// How many of one plugin's lines a [`Logs`] keeps for [`Logs::plugin_lines`].
pub const MAX_PLUGIN_LOG_LINES: usize = 500;

/// How many bytes of one plugin's messages a [`Logs`] keeps for [`Logs::plugin_lines`], counted
/// as for [`MAX_LOG_BYTES`].
pub const MAX_PLUGIN_LOG_BYTES: usize = 64 * 1024;

/// How many of the host's lines about one plugin a [`Logs`] keeps for [`Logs::plugin_lines`],
/// apart from the plugin's own, so a plugin can't push out what the host says of it.
const MAX_HOST_LOG_LINES: usize = 50;

/// How many bytes of the host's messages about one plugin a [`Logs`] keeps. With
/// [`MAX_PLUGIN_LOG_BYTES`] that makes at most 72 KiB for each plugin.
const MAX_HOST_LOG_BYTES: usize = 8 * 1024;

/// Answers a plugin's host calls. Give each plugin instance its own, which makes it one per
/// node, since a [`PluginNode`](crate::PluginNode) runs one instance.
///
/// A host call is untrusted input: one the host can't read or decode, or doesn't know, or that
/// needs a permission outside the plugin's [`Grants`], gets [`HostResponse::Error`] with the
/// [`ErrorKind`] that says why, and the plugin decides what to do about it. Only a failure to
/// place the answer in plugin memory, or a trap or limit while the host calls the plugin's
/// `alloc` or `free`, stops the plugin's call.
///
/// A call that needs I/O, such as a storage call, gets [`HostResponse::Pending`] with an id
/// these services number from 0, and its result reaches the node through the [`NodeLink`],
/// unless the plugin forgets the call first.
///
/// # Claims
///
/// A claim ([`HostRequest::StorageClaim`]) is a storage call too, and the app answers it from its
/// [`Claims`](crate::Claims). It is refused as Malformed if the name is empty, Too large if it is
/// longer than [`MAX_CLAIM_BYTES`](crate::MAX_CLAIM_BYTES), Denied from an instance that is no node of the
/// graph, such as a catalog, and Failed without [`with_claims`](Self::with_claims).
///
/// # HTTP requests
///
/// The services refuse an HTTP request ([`HostRequest::Http`]) before it reaches the
/// [`NetBackend`] if:
///
/// - the plugin's `net` grant doesn't name the URL's host, as `api.example.com` for the
///   scheme's default port or `api.example.com:8443` for another (Denied). Names are compared
///   in lower case, so a manifest should list them so.
/// - the URL is `http`, to anywhere but `localhost`, `127.0.0.1` or `[::1]` (Denied).
/// - the URL isn't `https://` or `http://`, a host and an optional port, path and query, in
///   the characters RFC 3986 allows. It may not hold a user name, a fragment (`#`), a `%` that
///   doesn't start an escape, or a host other than letters, digits, `-` and `.` or an IPv6
///   address in brackets (Malformed). URL parsers read such URLs in different ways, which
///   would let a backend reach a host the check didn't see.
/// - a header's name isn't an HTTP token, its value holds a control character other than tab,
///   or it's one the backend sets itself, such as `host` ([`RESERVED_HEADERS`]) (Malformed).
/// - a `GET` or `HEAD` has a body (Malformed).
/// - the node has read rows whose licence forbids redistributing them, or the services can't
///   tell what it has read because the call came outside Init and Update (Denied). Any part of
///   a request, the URL included, can carry the rows out of the app (ADR 0016, ADR 0022).
///
/// # WebSocket connections
///
/// The services refuse a connect ([`HostRequest::Connect`]) for the same reasons as an HTTP
/// request, with `wss` in place of `https` and `ws` in place of `http`, and if a subprotocol
/// isn't an HTTP token or is offered twice (Malformed). They refuse a send
/// ([`HostRequest::Send`]) if:
///
/// - no connection with the id is open: the plugin never opened it, closed it, or has read
///   its end (Malformed).
/// - the id is an event stream's, which takes no messages (Malformed).
/// - the node's read licence forbids redistribution, as for a request (Denied).
/// - the node hasn't taken the connection's Opened event in an update yet (Malformed). Sends
///   follow what the node has seen, so they don't depend on when the backend reported.
/// - its stream has ended, which can happen before the plugin reads the end (Failed).
///
/// # Event streams
///
/// The services refuse an event stream ([`HostRequest::EventStream`]) for the same reasons as a
/// `GET` request, and if it sets the `accept` header, which the backend sets to
/// `text/event-stream` (Malformed). See ADR 0025.
///
/// A node may hold [`MAX_SOCKETS_PER_NODE`] connections and event streams open, counted
/// together, and a connect or event stream past that is refused (Too large).
///
/// Forgetting a connect or event stream call closes its connection, and the services close
/// each one still open when they're dropped, so a node that's removed or restarted leaves none
/// open (ADR 0024). The app must not hold the [`NetBackend`] while it removes nodes: a close that
/// finds it borrowed reaches the backend only when it next reports on that socket.
///
/// # Secrets
///
/// Each of those calls carries a list of [`SecretUse`]s, which put the user's tokens and
/// signatures from the [`SecretBackend`] into it (ADR 0026). A request takes them in a header,
/// a query parameter or its body, an event stream in a header or a query parameter, a connect in
/// a query parameter, and a send in its message. After the call's own checks, the services
/// refuse it if:
///
/// - the plugin's `secrets` grant doesn't name a secret it uses (Denied).
/// - a secret's hosts don't include the call's host, named as a `net` grant names it. A send
///   goes to its connection's host (Denied).
/// - a use inserts a signing key, puts one in a message, or signs with a token (Denied).
/// - a use's place is one the call doesn't have, a header's name fails the checks above, a
///   query parameter's name isn't letters, digits, `-`, `.`, `_` and `~`, or a marker is empty,
///   doesn't occur in the body or message exactly once, or overlaps another (Malformed).
/// - the app gives plugins no secrets or has none by a name, a key in base64 doesn't decode, or
///   a header's value would hold a control character (Failed).
///
/// A header a use sets must not be set already, by the plugin or another use (Malformed). A
/// token replaces its marker as it is, without escaping, so a plugin puts it where any
/// characters may go, such as a JSON string of a token the user entered for that API. The
/// services replace each value they put into a call with `<secret>` in the call's failures,
/// since a backend's error may quote the URL or the message.
///
/// # The bus
///
/// A publish ([`HostRequest::Publish`]) or subscribe ([`HostRequest::Subscribe`]) is refused as
/// Malformed if its topic isn't 1 to 64 bytes of `a-z`, `0-9`, `.`, `-` and `_`, Denied if the
/// plugin's `bus` grant doesn't name the topic for that call, Failed if the app gave plugins no
/// [`Bus`], and Too large if the bus is full or the node already holds
/// [`MAX_SUBSCRIPTIONS_PER_NODE`] subscriptions. Forgetting a subscribe call ends its
/// subscription.
///
/// # Services
///
/// The services a plugin may call and serve are those [`with_services`](Self::with_services)
/// gives (ADR 0046). A service call ([`HostRequest::CallService`]) or a serve
/// ([`HostRequest::Serve`]) is refused as Malformed if the service's name isn't 1 to 64 bytes
/// of `a-z`, `0-9`, `.`, `-` and `_`, Denied if the plugin's services don't say it needs, or
/// provides, the service, and Failed if the app gave plugins no [`Bus`]. A call is also
/// refused as Failed if no plugin the app installed on the bus meets the need, and as Too large
/// if the bus is full. A second serve of a service the node already serves is Malformed.
///
/// An answer ([`HostRequest::Respond`]) is refused as Malformed if no request with its id
/// waits for one, and as Too large if the bus is full, in which case the plugin may answer
/// again. Forgetting a serve call stops the node getting requests, and fails each request
/// that came through it that the node hasn't answered. So does removing the node.
///
/// The services of a source's catalog ([`for_catalog`](Self::for_catalog)) serve only the
/// app's requests. They refuse a publish, a subscribe, a service call and a handle-commands
/// call as Denied, whatever the plugin's grants, so no message, request or answer carries rows
/// to the catalog, whose answers carry no licence, nothing the catalog does reaches a node,
/// and no command the user runs reaches it (ADR 0067). A serve and an answer stay allowed.
/// While the host checks that the plugin is a source, the services refuse every call except a
/// log or a forget as Denied.
///
/// The services of a palette provider ([`for_palette`](Self::for_palette)) follow the same
/// rules for the app's [`Bus::call_palette`] requests, and also drop `bus`, `clipboard`,
/// `files: pick` and `read-graph` from the instance's grants so no text reaches the instance
/// except through the palette's requests (ADR 0075). An Ask request's licence joins the
/// instance's received record (ADR 0046).
///
/// The services of a source's quotes instance ([`for_quotes`](Self::for_quotes)) refuse every
/// call over the bus and every command report as Denied, since the instance has nothing to
/// serve and hears of the app only through its entries (ADR 0102). Only it may make the two
/// quotes calls. A second quoted entries call ([`HostRequest::QuotedEntries`]) is refused as
/// Malformed. A report ([`HostRequest::ReportQuotes`]) is refused as Malformed if it doesn't
/// decode, and as Too large past [`MAX_REPORTS_PER_UPDATE`] in an update. The host drops the
/// answers for entries outside the set.
///
/// A message carries the licence of what the node had read when it published, and the licence
/// of each message the node receives joins its read record, so the checks above refuse the
/// node's network calls while a message it got forbids redistribution (ADR 0029).
///
/// # Panels
///
/// A panel's text-measure call ([`HostRequest::MeasureText`]) is answered at once with the run's
/// metrics from the measurer [`with_measure`](Self::with_measure) gives, during the panel's Theme,
/// View, Input and App data (ADR 0063). A size that isn't positive is refused as Malformed, and
/// text longer than [`MAX_MEASURED_BYTES`] as Too large. It is answered during the shell's messages
/// too, and refused as Denied during Init, an Update or an `OutputsFor`, and from any plugin that
/// isn't answering a panel or shell message, so a node's outputs can't come to depend on the fonts
/// of the machine, and as Failed if the app gave plugins no measurer. While a panel answers a
/// Theme, a View or an App data, the services refuse every call but a log, a measure and a can
/// order as Denied, since the host asks for a View whenever it needs a frame. During an Input the
/// panel may make any call its grants allow, with the licence of what its node read by its last
/// Update.
///
/// A clipboard write ([`HostRequest::WriteClipboard`]) puts a copy or a cut from a panel's
/// text field on the clipboard [`with_clipboard`](Self::with_clipboard) gives (ADR 0009). The
/// host takes it only during a panel's Input, and refuses it as Denied at any other time, from
/// the shell, without the `clipboard` permission, and while what the node read forbids export,
/// since the clipboard is one of the places export covers (ADR 0016). It is refused as Failed
/// without a clipboard or if the platform's clipboard fails.
///
/// A request for an order ([`HostRequest::RequestOrder`]) goes to the app if the services
/// [take them](Self::with_orders_from_panels) (ADR 0105). It is refused as Denied without the
/// `orders` permission, while the panel handles no press or key or has already used its request,
/// and while the user has connected the panel to no broker. The question whether one is connected
/// ([`HostRequest::CanOrder`]) is answered at once during any of the panel's messages, and refused
/// as Denied at any other time, so a node's outputs can't come to depend on it.
///
/// # The shell
///
/// While the shell answers one of its messages, the services answer a log and a measure, and
/// refuse every other call as Denied but the shell's own, 17 to 33, 36 and 39 (ADR 0064, ADR 0075).
/// Those go to the [`ShellActions`] [`with_shell`](Self::with_shell) gives, during an Input that
/// [`acts`](achart_abi::shell::ShellInput::acts) or a Command, except a Command a developer
/// tool started ([`InvokedBy::DeveloperTool`], ADR 0074). They are refused as Denied then, during
/// any other message and from any plugin that isn't answering a shell message, and as Failed
/// if the app gave no actions. A panel or command the app's last Installed didn't offer the
/// shell is refused as Denied too, as [`ShellActions`] says. An answer is a value at once, `()`
/// or the id the call adds.
///
/// # Commands
///
/// The commands a plugin offers are those [`with_commands`](Self::with_commands) gives
/// (ADR 0052). A handle-commands call ([`HostRequest::HandleCommands`]) is refused as Denied if
/// the plugin offers none, Failed if the app gave plugins no [`Bus`], and Malformed if the node
/// already handles them. Its results are the invocations the app sends the node, which count
/// against the node's unread limits as messages do, and forgetting the call ends them.
///
/// A command state call ([`HostRequest::CommandState`]) records on the bus whether one of the
/// plugin's toggles is on, which [`Bus::command_state`] reads until the instance that made the
/// latest report is gone or has failed (ADR 0078). It needs no permission, and is refused as
/// Malformed for a command the plugin's installed commands don't flag toggle, as Denied from
/// a catalog or a palette instance, and as Failed without a bus or
/// [`with_command_states`](Self::with_command_states). The shell may make it during any of
/// its messages.
///
/// A connection state call ([`HostRequest::ConnectionState`]) keeps how the node's connection
/// stands on its link, which [`NodeLink::connection`](crate::NodeLink::connection) reads until
/// the node reports again or is rebuilt (ADR 0064). A quotes instance makes it too. It needs no
/// permission, and is refused as Denied from a catalog, a palette instance or the shell.
///
/// [`MAX_SOCKETS_PER_NODE`]: crate::MAX_SOCKETS_PER_NODE
///
/// [`RESERVED_HEADERS`]: crate::RESERVED_HEADERS
#[derive(Debug)]
pub struct HostServices {
    logs: Logs,
    grants: Grants,
    link: NodeLink,
    storage: Option<Backend<dyn StorageBackend>>,
    /// Whether the app answers claims.
    takes_claims: bool,
    net: Option<Backend<dyn NetBackend>>,
    secrets: Option<Secrets>,
    bus: Option<Bus>,
    /// The ids of the plugin's subscribe calls whose subscription hasn't ended, or whose last
    /// result the node hasn't taken.
    subscriptions: BTreeSet<u64>,
    /// The plugin's id and the services it provides and needs (ADR 0046).
    plugin: String,
    services: Services,
    /// The plugin's serve calls whose stream hasn't ended, or whose last result the node
    /// hasn't taken, with the service each serves.
    serves: BTreeMap<u64, String>,
    /// The commands the plugin offers (ADR 0052).
    commands: Commands,
    /// The plugin's handle-commands call, while its stream hasn't ended or the node hasn't
    /// taken its last result.
    handling: Option<u64>,
    /// The connections and event streams the plugin opened and hasn't closed, by the id of
    /// their call. "Socket" here, as in [`SocketId`] and [`MAX_SOCKETS_PER_NODE`], covers both.
    /// One whose stream has ended stays until the node has taken its last events, so a send
    /// before then is refused as Failed, and after it as Malformed.
    sockets: BTreeMap<u64, Opened>,
    /// The id of the next pending call.
    next_id: u64,
    /// What measures a panel's text, if the app gave one.
    measure: Option<Measurer>,
    /// What carries out the shell's calls, if these are the shell's services.
    shell: Option<Actions>,
    /// Where the plugin's reports of its commands go, their toggles' states and their
    /// availability: the bus its node shares, or for the shell, which gets no bus, the app's
    /// (ADR 0078).
    command_states: Option<Bus>,
    /// Where a panel's copies go, if the app gave a clipboard (ADR 0009).
    clipboard: Option<SharedClipboard>,
}

/// The app's clipboard, wrapped so that `HostServices` can derive `Debug`, which shows none of
/// its text.
struct SharedClipboard(Rc<RefCell<dyn Clipboard>>);

impl fmt::Debug for SharedClipboard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Clipboard")
    }
}

/// The app's shell actions, wrapped so that `HostServices` can derive `Debug`.
struct Actions(Rc<RefCell<dyn ShellActions>>);

impl fmt::Debug for Actions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Actions")
    }
}

/// The app's text measurer, wrapped so that `HostServices` can derive `Debug`.
struct Measurer(Rc<dyn Measure>);

impl fmt::Debug for Measurer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Measurer")
    }
}

/// A connection or event stream the plugin opened.
#[derive(Clone, Debug)]
struct Opened {
    /// The number the backend gave it.
    socket: SocketId,
    kind: SocketKind,
    /// The host it reached, as a `net` grant names it, which a send's secrets must be set for.
    host: String,
}

/// What a plugin opened, which decides whether it takes sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SocketKind {
    /// A WebSocket connection, which takes sends.
    WebSocket,
    /// A stream of server-sent events, which takes none.
    EventStream,
}

/// A call with the user's secrets in it, and the values the host put there, which it hides in
/// the call's failures.
struct Placed<T> {
    call: T,
    hidden: Vec<String>,
}

/// The app's secret backend, wrapped so that `HostServices` can derive `Debug`, which shows
/// none of the secrets.
struct Secrets(Rc<dyn SecretBackend>);

impl fmt::Debug for Secrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secrets")
    }
}

/// A backend the app gave the services, and the plugin's id in it.
struct Backend<B: ?Sized> {
    backend: Rc<RefCell<B>>,
    plugin: String,
}

impl<B: ?Sized> fmt::Debug for Backend<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Backend")
            .field("plugin", &self.plugin)
            .finish_non_exhaustive()
    }
}

impl HostServices {
    /// Services that write the plugin's log lines to `logs` and allow the calls `grants`
    /// allows. Keep a clone of `logs` to read them.
    ///
    /// They have no storage until [`with_storage`](Self::with_storage) gives them some, and no
    /// network until [`with_net`](Self::with_net) does, and fail those calls with
    /// [`ErrorKind::Failed`] until then.
    #[must_use]
    pub fn new(logs: Logs, grants: Grants) -> Self {
        // Every permission but `orders` reaches outside the graph, so a replay can't run a
        // plugin that has one and expect the same answers. A strategy's orders follow from its
        // inputs, so a replay runs it again (ADR 0031).
        let journaled = grants
            .permissions()
            .iter()
            .any(|permission| !matches!(permission, Permission::Orders(_)));
        let orders = grants.orders();
        // `user-hosts` is granted as `net`, so this covers it too.
        let networked = grants
            .permissions()
            .iter()
            .any(|permission| matches!(permission, Permission::Net(_)));
        let link = NodeLink::new(journaled, orders, networked).with_stop_record(logs.stop_record());
        Self {
            logs,
            grants,
            link,
            storage: None,
            takes_claims: false,
            net: None,
            secrets: None,
            bus: None,
            subscriptions: BTreeSet::new(),
            plugin: String::new(),
            services: Services::default(),
            serves: BTreeMap::new(),
            commands: Commands::default(),
            handling: None,
            sockets: BTreeMap::new(),
            next_id: 0,
            measure: None,
            shell: None,
            command_states: None,
            clipboard: None,
        }
    }

    /// The same services, keeping the plugin's store in `backend` under the plugin's id,
    /// `plugin`. Nodes of one plugin share its store, and one backend can hold every plugin's.
    #[must_use]
    pub fn with_storage(mut self, plugin: &str, backend: Rc<RefCell<dyn StorageBackend>>) -> Self {
        self.storage = Some(Backend {
            backend,
            plugin: plugin.into(),
        });
        self
    }

    /// The same services, taking the names the node claims in its plugin's store, which
    /// [`with_storage`](Self::with_storage) gives it. Only for an app that keeps
    /// [`Claims`](crate::Claims), since a claim waits until [`settle`](crate::Claims::settle)
    /// answers it.
    #[must_use]
    pub fn with_claims(mut self) -> Self {
        self.takes_claims = true;
        self
    }

    /// The same services, for a broker whose strategy the user switched before the node was built
    /// (ADR 0105), as for one that is built again. A paper broker starts with its strategy as
    /// `switch` says. A live one starts disarmed all the same.
    #[must_use]
    pub fn with_strategy_switch(self, switch: StrategySwitch) -> Self {
        self.link.set_strategy_switch(switch);
        self
    }

    /// The same services, for a broker that is built again with the same settings and whose
    /// strategy's orders without an answer are `orders`, from the
    /// [link](NodeLink::unanswered_orders) of the node before it. A new broker starts with none.
    #[must_use]
    pub fn with_unanswered_orders(mut self, orders: UnansweredOrders) -> Self {
        self.link.set_unanswered_orders(orders);
        self
    }

    /// The same services, sending the plugin's HTTP requests and opening its connections
    /// through `backend` under the plugin's id, `plugin`. One backend can serve every plugin.
    #[must_use]
    pub fn with_net(mut self, plugin: &str, backend: Rc<RefCell<dyn NetBackend>>) -> Self {
        self.net = Some(Backend {
            backend,
            plugin: plugin.into(),
        });
        self
    }

    /// The same services, taking the user's secrets from `backend`. One backend serves every
    /// plugin, and each may use the secrets its grant names.
    #[must_use]
    pub fn with_secrets(mut self, backend: Rc<dyn SecretBackend>) -> Self {
        self.secrets = Some(Secrets(backend));
        self
    }

    /// The same services, answering a panel's text-measure calls with `measure`, which
    /// measures as the app's frontend draws (ADR 0063). One measurer can serve every plugin.
    #[must_use]
    pub fn with_measure(mut self, measure: Rc<dyn Measure>) -> Self {
        self.measure = Some(Measurer(measure));
        self
    }

    /// The same services, writing a panel's copies to `clipboard` (ADR 0009). One clipboard
    /// serves every plugin.
    #[must_use]
    pub fn with_clipboard(mut self, clipboard: Rc<RefCell<dyn Clipboard>>) -> Self {
        self.clipboard = Some(SharedClipboard(clipboard));
        self
    }

    /// The same services, for the shell: its calls that change the app, 17 to 33, 36 and 39, go to
    /// `actions` while it handles a button press or release, a key press, typed text or one of
    /// its commands (ADR 0064). Give the shell no grants: it may ask for no permissions.
    #[must_use]
    pub fn with_shell(mut self, actions: Rc<RefCell<dyn ShellActions>>) -> Self {
        self.shell = Some(Actions(actions));
        self
    }

    /// The same services, publishing and subscribing on `bus`, which every plugin shares
    /// (ADR 0029).
    #[must_use]
    pub fn with_bus(mut self, bus: Bus) -> Self {
        self.command_states = Some(bus.clone());
        self.bus = Some(bus);
        self
    }

    /// The same services, taking a panel's requests for orders ([`HostRequest::RequestOrder`], ADR
    /// 0105). The app takes them from the panel with
    /// [`PluginPanel::take_orders`](crate::PluginPanel::take_orders) after each Input. Without this
    /// the services refuse them as Failed.
    #[must_use]
    pub fn with_orders_from_panels(self) -> Self {
        self.link.panel_orders().borrow_mut().take_from_now();
        self
    }

    /// The same services, reporting the plugin's toggle command states to `bus` and making no
    /// other use of it, for the shell, which may publish nothing (ADR 0064, ADR 0078).
    /// [`with_bus`](Self::with_bus) does this too. Give the plugin's id with
    /// [`with_plugin`](Self::with_plugin) or [`with_commands`](Self::with_commands).
    #[must_use]
    pub fn with_command_states(mut self, bus: Bus) -> Self {
        self.command_states = Some(bus);
        self
    }

    /// The same services, for the plugin `plugin`, whose command states it reports with
    /// [`HostRequest::CommandState`] (ADR 0078). [`with_services`](Self::with_services) and
    /// [`with_commands`](Self::with_commands) set it too.
    #[must_use]
    pub fn with_plugin(mut self, plugin: &str) -> Self {
        self.plugin = plugin.into();
        self
    }

    /// The same services, letting the plugin `plugin` call the services it needs and serve
    /// those it provides over the bus, as `services` says (ADR 0046). A plugin that provides or
    /// needs any service is journaled, since requests and answers come from outside the graph.
    /// Call it before [`link`](Self::link).
    #[must_use]
    pub fn with_services(mut self, plugin: &str, services: Services) -> Self {
        if !services.is_empty() {
            self.link.make_journaled();
        }
        self.plugin = plugin.into();
        self.services = services;
        self
    }

    /// The same services, with the plugin's id, `plugin`, and the commands it offers, so its
    /// handle-commands call takes them when the app runs them (ADR 0052). A plugin that offers
    /// any command is journaled, since the app runs them from outside the graph. Call it before
    /// [`link`](Self::link).
    #[must_use]
    pub fn with_commands(mut self, plugin: &str, commands: Commands) -> Self {
        if !commands.is_empty() {
            self.link.make_journaled();
        }
        self.plugin = plugin.into();
        self.commands = commands;
        self
    }

    /// The same services, for a source's catalog: an instance of the plugin outside the graph
    /// that serves `source.catalog` to the app (ADR 0067). Its serve calls take only the
    /// requests the app sends with [`Bus::call_catalog`], never a plugin's service call, and a
    /// [`PluginCatalog`](crate::PluginCatalog) runs it. Give it the plugin's grants, a store
    /// apart from the one its nodes share, and no commands. Call it before
    /// [`link`](Self::link).
    #[must_use]
    pub fn for_catalog(mut self) -> Self {
        self.link.make_catalog();
        self
    }

    /// The same services, for a palette provider: an instance of the plugin outside the graph
    /// that serves `palette.search` or `palette.ask` to the app (ADR 0075). Its serve calls
    /// take only the requests the app sends with [`Bus::call_palette`], never a plugin's
    /// service call or a catalog's, and a [`PluginPalette`](crate::PluginPalette) runs it.
    ///
    /// These services refuse publish, subscribe, service calls and handle-commands whatever
    /// the plugin's grants, and drop `bus`, `clipboard`, `files: pick` and `read-graph` from
    /// the instance's grants so no text reaches it except through the palette's requests. Give
    /// it a store of its own in a [`PaletteStorage`](crate::PaletteStorage), apart from its
    /// nodes' and its catalog's, and no commands. Call it before [`link`](Self::link).
    #[must_use]
    pub fn for_palette(mut self) -> Self {
        self.grants.restrict_for_palette();
        self.link.make_palette();
        self
    }

    /// The same services, for a source's quotes: an instance of the plugin outside the graph
    /// that a [`PluginQuotes`](crate::PluginQuotes) runs (ADR 0102). They refuse every call over
    /// the bus whatever the plugin's grants, and take the two quotes calls. Give it the
    /// plugin's grants, the store its catalog uses, and no commands. Call it before
    /// [`link`](Self::link).
    #[must_use]
    pub fn for_quotes(mut self) -> Self {
        self.link.make_quotes();
        self
    }

    /// The permissions these services allow.
    #[must_use]
    pub fn grants(&self) -> &Grants {
        &self.grants
    }

    /// The link to give the plugin's node, in [`PluginNode::new`](crate::PluginNode::new).
    #[must_use]
    pub fn link(&self) -> NodeLink {
        self.link.clone()
    }
}

impl HostCall for HostServices {
    fn host_call(
        &mut self,
        plugin: &mut dyn Plugin,
        ptr: u32,
        len: u32,
    ) -> Result<u64, PluginError> {
        let answer = self.answer(plugin, Region { ptr, len })?;
        // The longest answer is an error message about a host call, far below `u32::MAX`.
        let bytes = answer
            .encode()
            .map_err(|error| PluginError::Abi(error.to_string()))?;
        Ok(copy_in(plugin, &bytes)?.pack())
    }
}

impl HostServices {
    /// The answer to the call in `request`.
    fn answer(
        &mut self,
        plugin: &mut dyn Plugin,
        request: Region,
    ) -> Result<HostResponse, PluginError> {
        let (kind, response) = match read_request(plugin, request)? {
            Ok(bytes) => match HostRequest::decode(&bytes) {
                Ok(call) => {
                    let kind = host_call_kind(&call);
                    let response = self
                        .refuse_while_probing(&call)
                        .or_else(|| self.refuse_for_palette(&call))
                        .or_else(|| self.refuse_for_quotes(&call))
                        .or_else(|| self.refuse_for_message(&call))
                        .unwrap_or_else(|| self.answer_call(&call));
                    (kind, response)
                }
                Err(error) => (Some(HostCallKind::Invalid), HostResponse::Error(error)),
            },
            Err(refusal) => (Some(HostCallKind::Invalid), HostResponse::Error(refusal)),
        };
        if let Some(kind) = kind
            && self.link.recorder().is_active()
        {
            self.link.recorder().record_host_call(kind, &response);
        }
        Ok(response)
    }

    /// The answer to the shell's `call`, from the app's actions.
    fn answer_shell_call(&self, call: ShellCall<'_>) -> HostResponse {
        answer_shell_call(
            self.shell.as_ref().map(|actions| &actions.0),
            self.link.shell_installed().as_ref(),
            call,
        )
    }

    /// The refusal of `call` for the shell or panel message the plugin is answering, or `None`
    /// for a call it may make then.
    fn refuse_for_message(&self, call: &HostRequest<'_>) -> Option<HostResponse> {
        let shell_call = matches!(call, HostRequest::Shell(_));
        match self.link.shell_message() {
            Some(message) => refuse_for_shell_message(message, call),
            None if shell_call => Some(refuse(
                ErrorKind::Denied,
                "only the shell makes this call, while it handles a button press or release, a key \
                 press, typed text or one of its commands"
                    .into(),
            )),
            None => self.refuse_for_panel_message(call),
        }
    }

    /// The refusal of `call` for the panel message the plugin is answering, or `None` for a
    /// call it may make then: a measure only during a panel message, a clipboard write only
    /// during an Input, and only a log, a measure or a can order during a Theme, a View or an App
    /// data (ADR 0063, ADR 0009, ADR 0102). A request for an order is refused later, where the host
    /// counts it.
    fn refuse_for_panel_message(&self, call: &HostRequest<'_>) -> Option<HostResponse> {
        let measure = matches!(call, HostRequest::MeasureText(_));
        let copy = matches!(call, HostRequest::WriteClipboard { .. });
        let log = matches!(call, HostRequest::Log { .. });
        let can_order = matches!(call, HostRequest::CanOrder);
        if matches!(call, HostRequest::RequestOrder(_)) {
            return None;
        }
        match self.link.panel_message() {
            None if can_order => Some(refuse(
                ErrorKind::Denied,
                "a panel asks whether it can order only while it answers a panel message".into(),
            )),
            None if copy => Some(refuse(
                ErrorKind::Denied,
                "the host writes the clipboard only while a panel handles an Input".into(),
            )),
            None => measure.then(|| {
                refuse(
                    ErrorKind::Denied,
                    "the host measures text only for a panel's Theme, View, Input and App data".into(),
                )
            }),
            Some(PanelMessage::Theme | PanelMessage::View | PanelMessage::AppData) => {
                (!measure && !log && !can_order).then(|| {
                    refuse(
                        ErrorKind::Denied,
                        "a panel makes only log, measure and `can_order` calls while it lays out, draws or takes app data"
                            .into(),
                    )
                })
            }
            Some(PanelMessage::Input) => None,
        }
    }

    /// The metrics of `run`, answered at once.
    fn measure_text(&self, run: &Run<'_>) -> HostResponse {
        if !(run.size.is_finite() && run.size > 0.0) {
            return refuse(
                ErrorKind::Malformed,
                format!("a font size must be a positive number, not {}", run.size),
            );
        }
        if run.content.len() > MAX_MEASURED_BYTES {
            return refuse(
                ErrorKind::TooLarge,
                format!(
                    "the text is {} bytes, past the limit of {MAX_MEASURED_BYTES} for one measure",
                    run.content.len()
                ),
            );
        }
        let Some(Measurer(measure)) = &self.measure else {
            return refuse(
                ErrorKind::Failed,
                "the app gives plugins no text measurer".into(),
            );
        };
        match measure.measure(run).encode() {
            Ok(value) => HostResponse::Value(value),
            Err(too_large) => refuse(ErrorKind::TooLarge, too_large.to_string()),
        }
    }

    /// The refusal of `call` while the host checks that a catalog's plugin is a source, or
    /// `None` for a call it answers: a log or a forget, or any call after the check.
    fn refuse_while_probing(&self, call: &HostRequest<'_>) -> Option<HostResponse> {
        let answered = matches!(call, HostRequest::Log { .. } | HostRequest::Forget { .. });
        (self.link.probing() && !answered).then(|| {
            refuse(
                ErrorKind::Denied,
                "the host makes no calls while it checks that the plugin is a source".into(),
            )
        })
    }

    /// The refusal of `call` for a palette instance, or `None` for a call it may make
    /// (ADR 0075).
    ///
    /// Publish, subscribe, service calls, handle-commands and clipboard writes are refused here
    /// whatever the plugin's grants, and [`for_palette`](Self::for_palette) also drops `bus`,
    /// `clipboard`, `files: pick` and `read-graph` from its grants. Any future host call for
    /// `files` or `read-graph` belongs in the refused arm below.
    fn refuse_for_palette(&self, call: &HostRequest<'_>) -> Option<HostResponse> {
        if !self.link.is_palette() {
            return None;
        }
        match call {
            HostRequest::Publish { .. }
            | HostRequest::Subscribe { .. }
            | HostRequest::CallService { .. }
            | HostRequest::HandleCommands
            | HostRequest::CommandState { .. }
            | HostRequest::CommandAvailability { .. }
            | HostRequest::ConnectionState(_)
            | HostRequest::QuotedEntries
            | HostRequest::ReportQuotes { .. } => Some(refuse(
                ErrorKind::Denied,
                "a palette instance serves the app and takes no other part in the bus".into(),
            )),
            HostRequest::WriteClipboard { .. } => Some(refuse(
                ErrorKind::Denied,
                "a palette instance may not write the clipboard".into(),
            )),
            HostRequest::RequestOrder(_) | HostRequest::CanOrder => Some(refuse(
                ErrorKind::Denied,
                "only a panel requests orders".into(),
            )),
            HostRequest::Log { .. }
            | HostRequest::StorageGet { .. }
            | HostRequest::StorageSet { .. }
            | HostRequest::StorageDelete { .. }
            | HostRequest::StorageKeys
            | HostRequest::StorageClaim { .. }
            | HostRequest::Forget { .. }
            | HostRequest::Http { .. }
            | HostRequest::Connect { .. }
            | HostRequest::Send { .. }
            | HostRequest::EventStream { .. }
            | HostRequest::Serve { .. }
            | HostRequest::Respond { .. }
            | HostRequest::MeasureText(_)
            | HostRequest::Shell(_) => None,
        }
    }

    /// The refusal of `call` for a quotes instance, or of a quotes call from any other
    /// instance, or `None` for a call the instance may make (ADR 0102).
    fn refuse_for_quotes(&self, call: &HostRequest<'_>) -> Option<HostResponse> {
        let why = match call {
            HostRequest::QuotedEntries | HostRequest::ReportQuotes { .. } => {
                if self.link.is_quotes() {
                    return None;
                }
                "only a source's quotes instance makes this call"
            }
            HostRequest::Publish { .. }
            | HostRequest::Subscribe { .. }
            | HostRequest::CallService { .. }
            | HostRequest::Serve { .. }
            | HostRequest::Respond { .. }
            | HostRequest::HandleCommands
            | HostRequest::CommandState { .. }
            | HostRequest::CommandAvailability { .. } => {
                if !self.link.is_quotes() {
                    return None;
                }
                "a quotes instance quotes entries for the app and takes no part in the bus"
            }
            HostRequest::Log { .. }
            | HostRequest::StorageGet { .. }
            | HostRequest::StorageSet { .. }
            | HostRequest::StorageDelete { .. }
            | HostRequest::StorageKeys
            | HostRequest::StorageClaim { .. }
            | HostRequest::Forget { .. }
            | HostRequest::Http { .. }
            | HostRequest::Connect { .. }
            | HostRequest::Send { .. }
            | HostRequest::EventStream { .. }
            | HostRequest::MeasureText(_)
            | HostRequest::WriteClipboard { .. }
            | HostRequest::ConnectionState(_)
            | HostRequest::RequestOrder(_)
            | HostRequest::CanOrder
            | HostRequest::Shell(_) => return None,
        };
        Some(refuse(ErrorKind::Denied, why.into()))
    }

    /// The answer to `call`, which decoded.
    #[expect(clippy::too_many_lines, reason = "one short arm per kind of call")]
    fn answer_call(&mut self, call: &HostRequest<'_>) -> HostResponse {
        let uses = call.secrets().unwrap_or_default();
        match *call {
            // Logging and forgetting need no permission.
            HostRequest::Log { level, message } => self.log(level, message),
            HostRequest::Forget { id } => self.forget(id),
            HostRequest::StorageGet { key } => self.start_storage_get(key),
            HostRequest::StorageSet { key, value } => {
                self.start_storage(Some(key), |id, inbox| StorageCall::Set {
                    key: key.into(),
                    value: value.into(),
                    done: Completion::new(id, inbox),
                })
            }
            HostRequest::StorageDelete { key } => {
                self.start_storage(Some(key), |id, inbox| StorageCall::Delete {
                    key: key.into(),
                    done: Completion::new(id, inbox),
                })
            }
            HostRequest::StorageKeys => self.start_storage(None, |id, inbox| StorageCall::Keys {
                done: Completion::new(id, inbox),
            }),
            HostRequest::StorageClaim { name } => pending_or_refused(self.claim(name)),
            HostRequest::Http {
                method,
                url,
                ref headers,
                body,
                ..
            } => self
                .check_http(method, url, headers, body)
                .and_then(|request| self.add_secrets_to_request(request, uses))
                .map_or_else(HostResponse::Error, |request| self.start_http(request)),
            HostRequest::Connect {
                url, ref protocols, ..
            } => self
                .check_connect(url, protocols)
                .and_then(|request| self.add_secrets_to_connect(request, uses))
                .map_or_else(HostResponse::Error, |request| self.start_connect(request)),
            HostRequest::EventStream {
                url, ref headers, ..
            } => self
                .check_event_stream(url, headers)
                .and_then(|request| self.add_secrets_to_event_stream(request, uses))
                .map_or_else(HostResponse::Error, |request| {
                    self.start_event_stream(request)
                }),
            HostRequest::Send { id, message, .. } => done_or_refused(self.send(id, message, uses)),
            HostRequest::Publish { .. }
            | HostRequest::Subscribe { .. }
            | HostRequest::CallService { .. }
            | HostRequest::Serve { .. }
            | HostRequest::Respond { .. }
            | HostRequest::HandleCommands => self.answer_bus_call(call),
            HostRequest::MeasureText(ref run) => self.measure_text(run),
            HostRequest::Shell(call) => self.answer_shell_call(call),
            HostRequest::CommandState { command, on } => {
                done_or_refused(self.report_state(command, on))
            }
            HostRequest::CommandAvailability {
                command,
                availability,
            } => done_or_refused(self.report_availability(command, availability)),
            HostRequest::WriteClipboard { text } => done_or_refused(self.write_clipboard(text)),
            HostRequest::ConnectionState(state) => done_or_refused(self.report_connection(state)),
            HostRequest::QuotedEntries => pending_or_refused(self.take_quoted_entries()),
            HostRequest::RequestOrder(ref order) => pending_or_refused(self.request_order(order)),
            HostRequest::CanOrder => self.can_order(),
            HostRequest::ReportQuotes { report } => done_or_refused(self.report_quotes(report)),
        }
    }

    /// Keeps `state` as how the node's connection stands, or says why the host refuses it: a
    /// catalog is no source of a chart (ADR 0064, ADR 0067).
    fn report_connection(&self, state: ConnectionState) -> Result<(), HostError> {
        if self.link.is_catalog() {
            return Err(HostError {
                kind: ErrorKind::Denied,
                message: "a catalog lists what a source loads, and shows no connection".into(),
            });
        }
        self.link.inbox().report_connection(state);
        Ok(())
    }

    /// Starts taking the entries to quote and returns the call's id, or says why the host
    /// refuses to (ADR 0102).
    fn take_quoted_entries(&mut self) -> Result<u64, HostError> {
        let mut board = self.link.quote_board().borrow_mut();
        if board.call.is_some() {
            return Err(HostError {
                kind: ErrorKind::Malformed,
                message: "the instance took the entries to quote already".into(),
            });
        }
        let id = self.next_id;
        self.next_id += 1;
        self.link.inbox().open_app_stream(id);
        board.call = Some(id);
        Ok(id)
    }

    /// Keeps the answers in `report`, an encoded [`Report`], or says why the host refuses it
    /// (ADR 0102).
    fn report_quotes(&self, report: &[u8]) -> Result<(), HostError> {
        let mut board = self.link.quote_board().borrow_mut();
        // Before decoding, which costs the plugin no fuel.
        if !board.admit_report() {
            return Err(HostError {
                kind: ErrorKind::TooLarge,
                message: format!(
                    "a quotes instance makes at most {MAX_REPORTS_PER_UPDATE} reports in an update"
                ),
            });
        }
        let report = Report::decode(report).map_err(|error| HostError {
            kind: ErrorKind::Malformed,
            message: format!("couldn't decode the report: {error}"),
        })?;
        board.report(report);
        Ok(())
    }

    /// Whether call `id` is the one that takes the entries to quote, and its stream hasn't
    /// ended.
    fn takes_entries(&self, id: u64) -> bool {
        self.link.quote_board().borrow().call == Some(id) && self.link.inbox().is_serving(id)
    }

    /// Hands `order` to the app and returns the call's id, or says why the host refuses to
    /// (ADR 0105).
    fn request_order(&mut self, order: &EncodedOrder) -> Result<u64, HostError> {
        let permitted = self.may_order();
        let id = self.next_id;
        let mut orders = self.link.panel_orders().borrow_mut();
        orders.admit(id, (order.request(), order.anchor()), permitted)?;
        self.next_id += 1;
        self.link.inbox().open_app_stream(id);
        Ok(id)
    }

    /// Whether the plugin has the permission to order, on paper at least.
    fn may_order(&self) -> Permitted {
        let orders = Permission::Orders(Orders::Paper);
        if self.grant_check().allows(&orders) {
            Permitted::Yes
        } else {
            Permitted::No
        }
    }

    /// Whether a request of the panel can reach a broker, answered at once.
    fn can_order(&self) -> HostResponse {
        let can_order = self
            .link
            .panel_orders()
            .borrow()
            .can_order(self.may_order());
        match can_order.encode() {
            Ok(value) => HostResponse::Value(value),
            Err(too_large) => refuse(ErrorKind::TooLarge, too_large.to_string()),
        }
    }

    /// Puts `text` on the app's clipboard, or says why the host refuses to (ADR 0009).
    fn write_clipboard(&self, text: &str) -> Result<(), HostError> {
        let denied = |message: &str| HostError {
            kind: ErrorKind::Denied,
            message: message.into(),
        };
        if !self.grant_check().allows(&Permission::Clipboard) {
            return Err(denied("the plugin wasn't granted the clipboard permission"));
        }
        // The clipboard is one of the places a licence's `export` covers (ADR 0016), and the
        // copied text may hold the rows.
        match self.held_licence().map(|licence| licence.export) {
            Some(LicenceRule::Allowed) => {}
            Some(LicenceRule::Forbidden) => {
                return Err(denied(
                    "the node has read rows whose licence forbids saving them on the machine",
                ));
            }
            None => {
                return Err(denied(
                    "the host can't tell what the node has read, so it can't check its licence",
                ));
            }
        }
        let SharedClipboard(clipboard) = self.clipboard.as_ref().ok_or_else(|| HostError {
            kind: ErrorKind::Failed,
            message: "the app gives plugins no clipboard".into(),
        })?;
        clipboard
            .borrow_mut()
            .write_text(text)
            .map_err(|message| HostError {
                kind: ErrorKind::Failed,
                message: format!("the clipboard couldn't be written: {message}"),
            })
    }

    /// Records that the plugin's toggle `command` is `on`, or says why the host refuses to
    /// (ADR 0078).
    fn report_state(&self, command: &str, on: bool) -> Result<(), HostError> {
        let bus = self.command_bus()?;
        bus.report_state(&self.plugin, command, on, self.link.inbox())
            .map_err(|NotAToggle| HostError {
                kind: ErrorKind::Malformed,
                message: format!("the plugin declares no toggle command \"{command}\""),
            })
    }

    /// Records whether the user can see and run the plugin's `command`, or says why the host
    /// refuses to, on the rules of [`report_state`](Self::report_state) (ADR 0078's amendment
    /// for #698).
    fn report_availability(
        &self,
        command: &str,
        availability: Availability,
    ) -> Result<(), HostError> {
        let bus = self.command_bus()?;
        bus.report_availability(&self.plugin, command, availability, self.link.inbox())
            .map_err(|NoSuchCommand| HostError {
                kind: ErrorKind::Malformed,
                message: format!("the plugin declares no command \"{command}\""),
            })
    }

    /// The bus that keeps the plugin's reports of its commands, or why the host refuses one:
    /// a catalog has no commands, and the app may keep no reports (ADR 0078).
    fn command_bus(&self) -> Result<&Bus, HostError> {
        if self.link.is_catalog() {
            return Err(HostError {
                kind: ErrorKind::Denied,
                message: "a catalog serves the app, and no command reaches it".into(),
            });
        }
        self.command_states.as_ref().ok_or_else(|| HostError {
            kind: ErrorKind::Failed,
            message: "the app keeps no command reports".into(),
        })
    }

    /// The answer to `call`, which goes over the bus. `answer_call` sends only those here.
    fn answer_bus_call(&mut self, call: &HostRequest<'_>) -> HostResponse {
        let reaches_nodes = matches!(
            call,
            HostRequest::Publish { .. }
                | HostRequest::Subscribe { .. }
                | HostRequest::CallService { .. }
                | HostRequest::HandleCommands
        );
        if self.link.is_catalog() && reaches_nodes {
            return refuse(
                ErrorKind::Denied,
                "a catalog serves the app and takes no other part in the bus".into(),
            );
        }
        match *call {
            HostRequest::Publish { topic, message } => {
                done_or_refused(self.publish(topic, message))
            }
            HostRequest::Subscribe { topic } => pending_or_refused(self.subscribe(topic)),
            HostRequest::CallService { service, request } => {
                pending_or_refused(self.call_service(service, request))
            }
            HostRequest::Serve { service } => pending_or_refused(self.serve(service)),
            HostRequest::Respond { request, response } => {
                done_or_refused(self.respond(request, response))
            }
            HostRequest::HandleCommands => pending_or_refused(self.handle_commands()),
            HostRequest::Log { .. }
            | HostRequest::StorageGet { .. }
            | HostRequest::StorageSet { .. }
            | HostRequest::StorageDelete { .. }
            | HostRequest::StorageKeys
            | HostRequest::StorageClaim { .. }
            | HostRequest::Forget { .. }
            | HostRequest::Http { .. }
            | HostRequest::Connect { .. }
            | HostRequest::Send { .. }
            | HostRequest::EventStream { .. }
            | HostRequest::MeasureText(_)
            | HostRequest::Shell(_)
            | HostRequest::CommandState { .. }
            | HostRequest::CommandAvailability { .. }
            | HostRequest::ConnectionState(_)
            | HostRequest::QuotedEntries
            | HostRequest::ReportQuotes { .. }
            | HostRequest::RequestOrder(_)
            | HostRequest::CanOrder
            | HostRequest::WriteClipboard { .. } => refuse(
                ErrorKind::UnknownCall,
                "the host took the call for one over the bus".into(),
            ),
        }
    }

    /// Adds `message` to the node's log, tagged with the running step's time if any.
    fn log(&self, level: LogLevel, message: &str) -> HostResponse {
        self.logs
            .push(level, message, LogAuthor::Plugin, self.link.step_time());
        HostResponse::Done
    }

    /// Throws away call `id`'s results, closing its connection if it opened one and ending its
    /// subscription if it subscribed.
    fn forget(&mut self, id: u64) -> HostResponse {
        self.forget_finished_sockets();
        self.forget_finished_subscriptions();
        self.forget_finished_serves();
        self.forget_finished_handling();
        if self.sockets.contains_key(&id) {
            self.close(id);
            HostResponse::Done
        } else if self.subscriptions.remove(&id) {
            // The bus drops the subscriber at its next delivery, when the inbox doesn't know
            // the stream.
            self.link.inbox().end_stream(id);
            HostResponse::Done
        } else if self.serves.remove(&id).is_some() {
            // The bus drops the server at its next delivery, as it does a subscriber.
            self.link.inbox().end_serve(id);
            HostResponse::Done
        } else if self.handling == Some(id) {
            // The bus drops the handler at its next delivery, as it does a server.
            self.handling = None;
            self.link.inbox().end_stream(id);
            HostResponse::Done
        } else if self.takes_entries(id) {
            // The instance's runner finds the stream gone after the update and stops it.
            self.link.inbox().end_stream(id);
            HostResponse::Done
        } else if self.link.inbox().is_serving(id) {
            // The news of an order, the only stream left. The order goes on.
            self.link.inbox().end_stream(id);
            HostResponse::Done
        } else if self.link.inbox().forget(id) {
            HostResponse::Done
        } else {
            refuse(
                ErrorKind::Malformed,
                format!("no host call {id} is waiting for its result"),
            )
        }
    }

    /// Starts a `storage.get` call and records its call id on the inbox so recordings redact
    /// the returned bytes.
    fn start_storage_get(&mut self, key: &str) -> HostResponse {
        self.start_storage(Some(key), |id, inbox| {
            inbox.mark_storage_read(id, key);
            StorageCall::Get {
                key: key.into(),
                done: Completion::new(id, inbox),
            }
        })
    }

    /// Checks a storage call's permission and key, then hands the backend the call that
    /// `build_call` makes from the call's id and the inbox its result goes to, and answers
    /// Pending.
    fn start_storage(
        &mut self,
        key: Option<&str>,
        build_call: impl FnOnce(u64, Inbox) -> StorageCall,
    ) -> HostResponse {
        if let Err(error) = self.check_storage_grant() {
            return HostResponse::Error(error);
        }
        if let Some(refusal) = key.and_then(refuse_key) {
            return refusal;
        }
        let Some(storage) = &self.storage else {
            return refuse(ErrorKind::Failed, "the app gives plugins no storage".into());
        };
        // Only an app that holds the backend while a plugin runs leaves it borrowed.
        let Ok(mut backend) = storage.backend.try_borrow_mut() else {
            return refuse(
                ErrorKind::Failed,
                "the app is using the storage backend".into(),
            );
        };
        let id = self.next_id;
        self.next_id += 1;
        backend.start(&storage.plugin, build_call(id, self.link.inbox().clone()));
        HostResponse::Pending { id }
    }

    fn check_storage_grant(&self) -> Result<(), HostError> {
        if self.grant_check().allows(&Permission::Storage) {
            return Ok(());
        }
        Err(HostError {
            kind: ErrorKind::Denied,
            message: "the plugin wasn't granted the storage permission".into(),
        })
    }

    /// Takes the node's claim on `name`, which the app answers when it next settles its claims.
    fn claim(&mut self, name: &str) -> Result<u64, HostError> {
        let error = |kind, message: String| HostError { kind, message };
        self.check_storage_grant()?;
        if self.link.kind() != InstanceKind::Node {
            let message = format!("a {} can't claim a name", self.link.kind_name());
            return Err(error(ErrorKind::Denied, message));
        }
        check_name(name)?;
        let Some(storage) = self.storage.as_ref().filter(|_| self.takes_claims) else {
            let message = "the app lets no node claim a name";
            return Err(error(ErrorKind::Failed, message.into()));
        };
        let id = self.next_id;
        self.next_id += 1;
        self.link.claims().push(WaitingClaim {
            plugin: storage.plugin.clone(),
            name: name.into(),
            failures: self.link.inbox().failures(),
            done: Completion::new(id, self.link.inbox().clone()),
        });
        Ok(id)
    }

    /// The request an HTTP call asks for, if it passes the checks [`HostServices`] lists, or
    /// why the host refuses it.
    fn check_http(
        &self,
        method: HttpMethod,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<HttpRequest, HostError> {
        let request = check_request(self.grant_check(), method, url, headers, body)?;
        self.check_redistribution()?;
        Ok(request)
    }

    /// Checks that the node may send what it has read outside the app.
    fn check_redistribution(&self) -> Result<(), HostError> {
        let denied = |message: &str| HostError {
            kind: ErrorKind::Denied,
            message: message.into(),
        };
        let Some(licence) = self.held_licence() else {
            return Err(denied(
                "the host can't tell what the node has read outside Init and Update",
            ));
        };
        match licence.redistribute {
            LicenceRule::Allowed => Ok(()),
            LicenceRule::Forbidden => Err(denied(
                "the node has read rows whose licence forbids sending them outside the app",
            )),
        }
    }

    /// The plugin's grants for checking a call. A catalog's check records each refusal
    /// (ADR 0067).
    fn grant_check(&self) -> GrantCheck<'_> {
        GrantCheck {
            grants: &self.grants,
            refusals: (self.link.is_catalog() || self.link.is_palette()).then(|| self.link.inbox()),
            palette: self.link.is_palette(),
        }
    }

    /// The secrets a plugin may use in its calls.
    fn keyring(&self) -> Keyring<'_> {
        Keyring {
            grants: self.grant_check(),
            backend: self.secrets.as_ref().map(|secrets| &*secrets.0),
        }
    }

    /// `request` with the secrets `uses` name in its headers, query and body, or why the host
    /// refuses it.
    fn add_secrets_to_request(
        &self,
        mut request: HttpRequest,
        uses: &[SecretUse<'_>],
    ) -> Result<Placed<HttpRequest>, HostError> {
        let host = request.url.grant_name();
        let takes_body = request.method.takes_body();
        let HttpRequest {
            url, headers, body, ..
        } = &mut request;
        let target = Target {
            call: "an HTTP request",
            url: Some(url),
            headers: Some(headers),
            body: takes_body.then_some(body),
        };
        let hidden = self.keyring().fill(uses, &host, target)?;
        Ok(Placed {
            call: request,
            hidden,
        })
    }

    /// `request` with the secrets `uses` name in its URL's query, or why the host refuses
    /// it.
    fn add_secrets_to_connect(
        &self,
        mut request: SocketRequest,
        uses: &[SecretUse<'_>],
    ) -> Result<Placed<SocketRequest>, HostError> {
        let host = request.url.grant_name();
        let target = Target {
            call: "a connect",
            url: Some(&mut request.url),
            headers: None,
            body: None,
        };
        let hidden = self.keyring().fill(uses, &host, target)?;
        Ok(Placed {
            call: request,
            hidden,
        })
    }

    /// `request` with the secrets `uses` name in its headers and query, or why the host
    /// refuses it.
    fn add_secrets_to_event_stream(
        &self,
        mut request: HttpRequest,
        uses: &[SecretUse<'_>],
    ) -> Result<Placed<HttpRequest>, HostError> {
        let host = request.url.grant_name();
        let target = Target {
            call: "an event stream",
            url: Some(&mut request.url),
            headers: Some(&mut request.headers),
            body: None,
        };
        let hidden = self.keyring().fill(uses, &host, target)?;
        refuse_accept(request.headers.iter().map(|(name, _)| name.as_str()))?;
        Ok(Placed {
            call: request,
            hidden,
        })
    }

    /// `message` with the secrets `uses` name in place of its markers, for a connection to
    /// `host`, or why the host refuses it.
    fn add_secrets_to_message(
        &self,
        message: SocketMessage<'_>,
        uses: &[SecretUse<'_>],
        host: &str,
    ) -> Result<Placed<SentMessage>, HostError> {
        let mut body = match message {
            SocketMessage::Text(text) => text.as_bytes().to_vec(),
            SocketMessage::Binary(bytes) => bytes.to_vec(),
        };
        let target = Target {
            call: "a send",
            url: None,
            headers: None,
            body: Some(&mut body),
        };
        let hidden = self.keyring().fill(uses, host, target)?;
        let sent = match message {
            // A marker and a value are both UTF-8, so text stays UTF-8 when one replaces the
            // other.
            SocketMessage::Text(_) => {
                SentMessage::Text(String::from_utf8(body).map_err(|_not_utf8| HostError {
                    kind: ErrorKind::Failed,
                    message: "the message with its secrets isn't UTF-8".into(),
                })?)
            }
            SocketMessage::Binary(_) => SentMessage::Binary(body),
        };
        Ok(Placed { call: sent, hidden })
    }

    /// Hands the backend a request [`check_http`](Self::check_http) allowed, and answers
    /// Pending.
    fn start_http(&mut self, request: Placed<HttpRequest>) -> HostResponse {
        let id = self.next_id;
        let inbox = self.link.inbox().clone();
        // Before the backend gets the request, since it may fail it before it returns.
        inbox.hide_in_failures(id, request.hidden);
        match self.net_backend(|backend, plugin| {
            backend.request(plugin, request.call, Completion::new(id, inbox));
        }) {
            Ok(()) => {
                self.next_id += 1;
                HostResponse::Pending { id }
            }
            Err(refusal) => {
                self.link.inbox().stop_hiding(id);
                HostResponse::Error(refusal)
            }
        }
    }

    /// The connection a connect call asks for, if it passes the checks [`HostServices`] lists,
    /// or why the host refuses it.
    fn check_connect(&self, url: &str, protocols: &[&str]) -> Result<SocketRequest, HostError> {
        let request = check_connect(self.grant_check(), url, protocols)?;
        self.check_redistribution()?;
        Ok(request)
    }

    /// Hands the backend a connection [`check_connect`](Self::check_connect) allowed, and
    /// answers Pending.
    fn start_connect(&mut self, request: Placed<SocketRequest>) -> HostResponse {
        let Placed {
            call: request,
            hidden,
        } = request;
        let offered = request.protocols.clone();
        let host = request.url.grant_name();
        self.open(
            SocketKind::WebSocket,
            host,
            hidden,
            |backend, plugin, id, inbox| {
                backend.connect(plugin, request, SocketEvents::new(id, inbox, offered))
            },
        )
    }

    /// The request an event stream call asks for, if it passes the checks [`HostServices`]
    /// lists, or why the host refuses it.
    fn check_event_stream(
        &self,
        url: &str,
        headers: &[(&str, &str)],
    ) -> Result<HttpRequest, HostError> {
        let request = check_event_stream(self.grant_check(), url, headers)?;
        self.check_redistribution()?;
        Ok(request)
    }

    /// Hands the backend an event stream
    /// [`check_event_stream`](Self::check_event_stream) allowed, and answers Pending.
    fn start_event_stream(&mut self, request: Placed<HttpRequest>) -> HostResponse {
        let Placed {
            call: request,
            hidden,
        } = request;
        let host = request.url.grant_name();
        self.open(
            SocketKind::EventStream,
            host,
            hidden,
            |backend, plugin, id, inbox| {
                let events = ServerEvents::new(id, inbox, &request);
                backend.open_event_stream(plugin, request, events)
            },
        )
    }

    /// Opens a connection or event stream of `kind` to `host` with `open`, unless the node holds
    /// as many as it may, and answers Pending. `open` gets the backend, the plugin's id, the
    /// call's id and the inbox its events go to, and returns the backend's number for it. The
    /// host hides `hidden` in its failures.
    fn open(
        &mut self,
        kind: SocketKind,
        host: String,
        hidden: Vec<String>,
        open: impl FnOnce(&mut dyn NetBackend, &str, u64, Inbox) -> SocketId,
    ) -> HostResponse {
        self.forget_finished_sockets();
        if self.sockets.len() >= MAX_SOCKETS_PER_NODE {
            return refuse(
                ErrorKind::TooLarge,
                format!(
                    "the node already holds {MAX_SOCKETS_PER_NODE} connections and event \
                     streams, the most it may"
                ),
            );
        }
        let id = self.next_id;
        let inbox = self.link.inbox().clone();
        inbox.hide_in_failures(id, hidden);
        match self.net_backend(|backend, plugin| open(backend, plugin, id, inbox)) {
            Ok(socket) => {
                self.next_id += 1;
                self.sockets.insert(id, Opened { socket, kind, host });
                HostResponse::Pending { id }
            }
            Err(refusal) => {
                self.link.inbox().stop_hiding(id);
                HostResponse::Error(refusal)
            }
        }
    }

    /// Sends `message` on connection `id`, with the secrets `uses` name in place of its
    /// markers, or says why the host refuses to.
    fn send(
        &mut self,
        id: u64,
        message: SocketMessage<'_>,
        uses: &[SecretUse<'_>],
    ) -> Result<(), HostError> {
        self.forget_finished_sockets();
        let refusal = |kind, text| {
            Err(HostError {
                kind,
                message: text,
            })
        };
        let Some(opened) = self.sockets.get(&id) else {
            return refusal(ErrorKind::Malformed, format!("no connection {id} is open"));
        };
        if opened.kind == SocketKind::EventStream {
            return refusal(
                ErrorKind::Malformed,
                format!("{id} is an event stream, which takes no messages"),
            );
        }
        // Before the connection's state, so a node that may not send learns nothing more.
        self.check_redistribution()?;
        match self.link.inbox().stream_state(id) {
            StreamState::Open => {
                let message = self.add_secrets_to_message(message, uses, &opened.host)?;
                // The connection may fail later with a message that quotes what it sent.
                self.link.inbox().hide_in_failures(id, message.hidden);
                self.net_backend(|backend, _plugin| {
                    backend.send(opened.socket, message.call.as_socket_message());
                })
            }
            StreamState::Opening => refusal(
                ErrorKind::Malformed,
                format!("connection {id} hasn't opened yet"),
            ),
            StreamState::Ended => refusal(ErrorKind::Failed, format!("connection {id} has ended")),
        }
    }

    /// Publishes `message` on `topic`, or says why the host refuses to.
    fn publish(&self, topic: &str, message: &[u8]) -> Result<(), HostError> {
        let needed = Permission::Bus {
            publish: vec![topic.into()],
            subscribe: Vec::new(),
        };
        let bus = self.check_bus(topic, &needed, "publish on")?;
        let licence = self.held_licence().unwrap_or(UNKNOWN_LICENCE);
        bus.publish_under(topic, message.to_vec(), licence)
            .map_err(|full| HostError {
                kind: ErrorKind::TooLarge,
                message: full.to_string(),
            })
    }

    /// Subscribes to `topic` and returns the call's id, or says why the host refuses to.
    fn subscribe(&mut self, topic: &str) -> Result<u64, HostError> {
        let needed = Permission::Bus {
            publish: Vec::new(),
            subscribe: vec![topic.into()],
        };
        let bus = self.check_bus(topic, &needed, "subscribe to")?.clone();
        self.forget_finished_subscriptions();
        if self.subscriptions.len() >= MAX_SUBSCRIPTIONS_PER_NODE {
            return Err(HostError {
                kind: ErrorKind::TooLarge,
                message: format!(
                    "the node already holds {MAX_SUBSCRIPTIONS_PER_NODE} subscriptions, the most \
                     it may"
                ),
            });
        }
        let id = self.next_id;
        self.next_id += 1;
        let inbox = self.link.inbox();
        inbox.open_stream(id);
        bus.subscribe(topic, inbox, id);
        self.subscriptions.insert(id);
        Ok(id)
    }

    /// Sends `request` to the provider of `service` and returns the call's id, or says why the
    /// host refuses to.
    fn call_service(&mut self, service: &str, request: &[u8]) -> Result<u64, HostError> {
        check_service_name(service)?;
        let need = self
            .services
            .needs
            .iter()
            .find(|need| need.name == service)
            .ok_or_else(|| HostError {
                kind: ErrorKind::Denied,
                message: format!("the plugin's services don't say it needs `{service}`"),
            })?;
        let bus = self.bus.as_ref().ok_or_else(no_bus)?;
        let request = Delivered {
            message: request.to_vec(),
            licence: self.held_licence().unwrap_or(UNKNOWN_LICENCE),
        };
        let id = self.next_id;
        let inbox = self.link.inbox();
        let caller = Caller::Node {
            inbox: inbox.downgrade(),
            id,
        };
        bus.call_service(&self.plugin, need, request, caller)?;
        inbox.expect(id);
        self.next_id += 1;
        Ok(id)
    }

    /// Starts serving `service` and returns the call's id, or says why the host refuses to.
    fn serve(&mut self, service: &str) -> Result<u64, HostError> {
        check_service_name(service)?;
        if self.services.provided(service).is_none() {
            return Err(HostError {
                kind: ErrorKind::Denied,
                message: format!("the plugin's services don't say it provides `{service}`"),
            });
        }
        let bus = self.bus.clone().ok_or_else(no_bus)?;
        self.forget_finished_serves();
        if self.serves.values().any(|served| served == service) {
            return Err(HostError {
                kind: ErrorKind::Malformed,
                message: format!("the node already serves `{service}`"),
            });
        }
        let id = self.next_id;
        self.next_id += 1;
        let inbox = self.link.inbox();
        inbox.open_stream(id);
        let served = Route {
            provider: &self.plugin,
            service,
            target: self.link.kind(),
        };
        bus.add_server(&served, inbox, id);
        self.serves.insert(id, service.into());
        Ok(id)
    }

    /// Sends `response` to the caller of request `request`, or says why the host refuses to.
    fn respond(&self, request: u64, response: &[u8]) -> Result<(), HostError> {
        let inbox = self.link.inbox();
        let caller = inbox.caller(request).ok_or_else(|| HostError {
            kind: ErrorKind::Malformed,
            message: format!("no request {request} waits for an answer"),
        })?;
        let bus = self.bus.as_ref().ok_or_else(no_bus)?;
        let answer = Delivered {
            message: response.to_vec(),
            licence: self.held_licence().unwrap_or(UNKNOWN_LICENCE),
        };
        bus.answer(caller, answer).map_err(|full| HostError {
            kind: ErrorKind::TooLarge,
            message: full.to_string(),
        })?;
        inbox.answered(request);
        Ok(())
    }

    /// Starts taking the commands the app runs and returns the call's id, or says why the host
    /// refuses to.
    fn handle_commands(&mut self) -> Result<u64, HostError> {
        if self.commands.is_empty() {
            return Err(HostError {
                kind: ErrorKind::Denied,
                message: "the plugin's commands section declares no command".into(),
            });
        }
        let bus = self.bus.clone().ok_or_else(no_bus)?;
        self.forget_finished_handling();
        if self.handling.is_some() {
            return Err(HostError {
                kind: ErrorKind::Malformed,
                message: "the node already handles its commands".into(),
            });
        }
        let id = self.next_id;
        self.next_id += 1;
        let inbox = self.link.inbox();
        inbox.open_app_stream(id);
        bus.add_handler(&self.plugin, inbox, id);
        self.handling = Some(id);
        Ok(id)
    }

    /// Drops the handle-commands call once its stream has failed and the node has read the
    /// failure.
    fn forget_finished_handling(&mut self) {
        let inbox = self.link.inbox();
        self.handling = self.handling.filter(|&id| inbox.knows_stream(id));
    }

    /// Drops the serve calls whose last result the node has taken: one that failed.
    fn forget_finished_serves(&mut self) {
        let inbox = self.link.inbox();
        self.serves.retain(|&id, _| inbox.knows_stream(id));
    }

    /// The bus, if the plugin may `verb` `topic`, which takes the `needed` grant, or why the
    /// host refuses.
    fn check_bus(&self, topic: &str, needed: &Permission, verb: &str) -> Result<&Bus, HostError> {
        let refusal = |kind, message| HostError { kind, message };
        if !valid_id(topic) {
            return Err(refusal(
                ErrorKind::Malformed,
                "a topic must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'".into(),
            ));
        }
        if !self.grant_check().allows(needed) {
            return Err(refusal(
                ErrorKind::Denied,
                format!("the plugin wasn't granted the bus permission to {verb} `{topic}`"),
            ));
        }
        self.bus.as_ref().ok_or_else(no_bus)
    }

    /// The licence of what the node holds: the rows it has read and the bus messages it has
    /// received. `None` outside Init and Update, where the host can't tell what it has read.
    fn held_licence(&self) -> Option<Licence> {
        let read = self.link.read_licence().get()?;
        Some(read.and(self.link.inbox().received_licence()))
    }

    /// Drops the subscriptions whose last result the node has taken: one that failed, so it no
    /// longer counts against [`MAX_SUBSCRIPTIONS_PER_NODE`].
    fn forget_finished_subscriptions(&mut self) {
        let inbox = self.link.inbox();
        self.subscriptions.retain(|&id| inbox.knows_stream(id));
    }

    /// Drops the connections whose last events the node has taken. The plugin has read their
    /// end, so they no longer count against [`MAX_SOCKETS_PER_NODE`], and a send or forget on
    /// one is refused as on an id that never connected.
    fn forget_finished_sockets(&mut self) {
        let inbox = self.link.inbox();
        self.sockets.retain(|&id, _| inbox.knows_stream(id));
    }

    /// Stops connection or event stream `id`'s events, and closes it if its stream hadn't
    /// ended.
    fn close(&mut self, id: u64) {
        let Some(Opened { socket, .. }) = self.sockets.remove(&id) else {
            return;
        };
        if self.link.inbox().end_stream(id) {
            // A backend the app is borrowing learns that the stream ended the next time it
            // reports an event, and closes the socket then.
            let _busy = self.net_backend(|backend, _plugin| backend.close(socket));
        }
    }

    /// Runs `call` with the network backend and the plugin's id in it, or says why the host
    /// can't.
    fn net_backend<T>(
        &self,
        call: impl FnOnce(&mut dyn NetBackend, &str) -> T,
    ) -> Result<T, HostError> {
        let failed = |message: &str| HostError {
            kind: ErrorKind::Failed,
            message: message.into(),
        };
        let net = self
            .net
            .as_ref()
            .ok_or_else(|| failed("the app gives plugins no network"))?;
        // Only an app that holds the backend while a plugin runs leaves it borrowed.
        let mut backend = net
            .backend
            .try_borrow_mut()
            .map_err(|_borrowed| failed("the app is using the network backend"))?;
        Ok(call(&mut *backend, &net.plugin))
    }
}

impl Drop for HostServices {
    fn drop(&mut self) {
        let ids: Vec<u64> = self.sockets.keys().copied().collect();
        for id in ids {
            self.close(id);
        }
    }
}

/// Copies the request in `request` out of plugin memory, or says why the host refuses it.
///
/// A request inside plugin memory is the plugin's buffer, so this frees it, read or not. A
/// request outside plugin memory can't be a buffer from the plugin's `alloc`, and passing it to
/// `free` could trap the plugin, so it's refused and isn't freed. Nor is an empty request,
/// which holds no buffer wherever it points.
pub(crate) fn read_request(
    plugin: &mut dyn Plugin,
    request: Region,
) -> Result<Result<Vec<u8>, HostError>, PluginError> {
    let refusal = |kind, message| Ok(Err(HostError { kind, message }));
    if request.len == 0 {
        return refusal(ErrorKind::Malformed, "the host call is empty".into());
    }
    if let Err(error) = check_inside_memory(plugin, request) {
        return refusal(ErrorKind::Malformed, error.to_string());
    }
    if request.len > MAX_HOST_CALL_BYTES {
        plugin.call("free", &[request.ptr.into(), request.len.into()])?;
        return refusal(
            ErrorKind::TooLarge,
            format!(
                "the host call is {} bytes, past the limit of {MAX_HOST_CALL_BYTES}",
                request.len
            ),
        );
    }
    Ok(Ok(copy_out(plugin, request)?))
}

/// The refusal of a storage key that's empty or longer than [`MAX_STORAGE_KEY_BYTES`], or
/// `None` for a key the backend can take.
fn refuse_key(key: &str) -> Option<HostResponse> {
    if key.is_empty() {
        Some(refuse(
            ErrorKind::Malformed,
            "a storage key can't be empty".into(),
        ))
    } else if key.len() > MAX_STORAGE_KEY_BYTES {
        Some(refuse(
            ErrorKind::TooLarge,
            format!(
                "the storage key is {} bytes, past the limit of {MAX_STORAGE_KEY_BYTES}",
                key.len()
            ),
        ))
    } else {
        None
    }
}

/// The refusal of a bus call when the app gave plugins no bus.
fn no_bus() -> HostError {
    HostError {
        kind: ErrorKind::Failed,
        message: "the app gives plugins no bus".into(),
    }
}

/// Checks that `service` is a service's name.
fn check_service_name(service: &str) -> Result<(), HostError> {
    if valid_id(service) {
        return Ok(());
    }
    Err(HostError {
        kind: ErrorKind::Malformed,
        message: "a service's name must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'".into(),
    })
}

/// Pending with the call's id, or the refusal.
fn pending_or_refused(outcome: Result<u64, HostError>) -> HostResponse {
    outcome.map_or_else(HostResponse::Error, |id| HostResponse::Pending { id })
}

/// Done, or the refusal.
fn done_or_refused(outcome: Result<(), HostError>) -> HostResponse {
    outcome.map_or_else(HostResponse::Error, |()| HostResponse::Done)
}

/// The refusal of `call` while the shell answers `message`, or `None` for a call it may make
/// then: a log, a measure or a command state during any message, and its own calls during an
/// Input that acts or a Command a developer tool didn't start (ADR 0064, ADR 0074, ADR 0078).
fn refuse_for_shell_message(message: ShellMessage, call: &HostRequest<'_>) -> Option<HostResponse> {
    if matches!(
        call,
        HostRequest::Log { .. }
            | HostRequest::MeasureText(_)
            | HostRequest::CommandState { .. }
            | HostRequest::CommandAvailability { .. }
    ) {
        return None;
    }
    if !matches!(call, HostRequest::Shell(_)) {
        return Some(refuse(
            ErrorKind::Denied,
            "the shell makes only log, measure, command state and its own calls".into(),
        ));
    }
    if message.acts() {
        return None;
    }
    let why = if matches!(
        message,
        ShellMessage::Command {
            by: InvokedBy::DeveloperTool
        }
    ) {
        "a developer tool started this command, and the shell changes the app only for the user \
         (ADR 0074)"
    } else {
        "the shell changes the app only while it handles a button press or release, a key press, \
         typed text or one of its commands"
    };
    Some(refuse(ErrorKind::Denied, why.into()))
}

fn refuse(kind: ErrorKind, message: String) -> HostResponse {
    HostResponse::Error(HostError { kind, message })
}

/// A node's log: the lines its plugin wrote with the log host call, and those the host wrote
/// about it with [`write`](Self::write), oldest first.
///
/// Clones share the same lines, so the app keeps one clone and gives another to the node's
/// [`HostServices`]. They share them through an `Rc<RefCell<_>>`, so a node and its log stay
/// on one thread. A clone made with [`written_by`](Self::written_by) names its plugin, and
/// the node once [`name_node`](Self::name_node) gives it, in every line it writes, so one log
/// can hold the lines of many nodes.
///
/// The log keeps its newest lines, at most [`MAX_LOG_LINES`] of them and [`MAX_LOG_BYTES`] of
/// messages, and counts the ones it dropped. A line longer than [`MAX_LOG_BYTES`] on its own is
/// dropped whole, since keeping it would push out every other line.
///
/// A second reader that mustn't take the app's lines, such as the developer channel (ADR
/// 0074), asks the log to [`keep_history`](Self::keep_history): a numbered copy of each line
/// under the same limits, which [`history_after`](Self::history_after) reads without taking.
///
/// Beside both, the log keeps the newest lines of each plugin apart, at most
/// [`MAX_PLUGIN_LOG_LINES`] and [`MAX_PLUGIN_LOG_BYTES`] of each, and the host's lines about a
/// plugin apart from its own, so none that logs a lot pushes out why it or another one stopped.
/// [`plugin_lines`](Self::plugin_lines) reads them without taking.
/// [`stopped`](Self::stopped) says whether and why the host stopped a plugin, and
/// [`stops`](Self::stops) lists every instance that is stopped.
///
/// The app may print a message to a terminal or show it in a window, so the log replaces with
/// U+FFFD each control character, such as escape, carriage return or NUL, each line and
/// paragraph separator (U+2028 and U+2029), and each bidi embedding, override and isolate
/// character (U+202A to U+202E, U+2066 to U+2069). A plugin then can't move a terminal's cursor,
/// overwrite earlier output or reverse the text after its message. A newline is a control
/// character too, so each line stays one line and none can look like two.
#[derive(Clone, Debug, Default)]
pub struct Logs {
    book: Rc<RefCell<LogBook>>,
    /// Who writes through this clone, which each line it writes names. Shared with the clones
    /// of this clone, so naming the node reaches the instance's services.
    writer: Option<Rc<RefCell<Writer>>>,
}

/// Who writes through a log.
#[derive(Debug)]
struct Writer {
    source: LogSource,
    /// Whether the instance is a trial, whose stop doesn't count for the plugin.
    trial: Option<Trial>,
    /// The place the instance has, or gets once its trial ends.
    slot: Option<StopSlot>,
}

/// A line of a node's log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogLine {
    /// How much the line matters.
    pub level: LogLevel,
    /// The line as it was written, with unsafe characters replaced (see [`Logs`]).
    pub message: String,
    /// The time of the step the line was written in, from [`Context::now`], or `None` when
    /// written outside a step, such as during Init, a panel, shell or tool message (#263), or by
    /// the host.
    ///
    /// [`Context::now`]: achart_core::Context::now
    pub step: Option<Timestamp>,
    /// When the line was written, from the log's [clock](Logs::set_clock), or `None` if it has
    /// none.
    pub written_at: Option<Timestamp>,
    /// Whose words the message is in.
    pub author: LogAuthor,
    /// What the instance was on trial for as it wrote the line, or that the line is about, if it
    /// was. A line of a [new build](Trial::NewBuild) or a [check](Trial::Check) says nothing about
    /// the plugin the user runs.
    pub trial: Option<Trial>,
    /// The plugin and node the line is from or about, or `None` if it was written through a log made
    /// without [`Logs::written_by`].
    pub source: Option<LogSource>,
}

/// Whose words a [`LogLine`] is in. The host's own code sets it, and nothing a plugin sends does,
/// so a trust screen may show a [`Host`](Self::Host) line as the app's (ADR 0059).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogAuthor {
    /// The plugin's: a line it logged, or an error of its own that the host logged with
    /// [`Logs::write_plugin_text`].
    Plugin,
    /// The host's, written with [`Logs::write`].
    Host,
}

/// Tells a [`Logs`] the time, in the form of a step's: nanoseconds since the Unix epoch.
pub type LogClock = Rc<dyn Fn() -> Timestamp>;

/// The plugin, and the node if the instance is one, that a [`LogLine`] is from or about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogSource {
    /// The plugin's id.
    pub plugin: String,
    /// The node, or `None` for an instance outside the graph, such as a catalog or the shell.
    pub node: Option<NodeId>,
    /// The number of the price feed, if the instance is one ([`StopSlot::Feed`]). Its node is in
    /// a graph of the host's own, so `node` is `None`.
    pub feed: Option<u64>,
}

/// A line of a log with its number. In a log's history that is 1 for the first line written after
/// [`Logs::keep_history`] and one more for each line after it. In a plugin's lines
/// ([`Logs::numbered_plugin_lines`]) it only rises from each line to the next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NumberedLine {
    /// The line's number.
    pub number: u64,
    /// The line.
    pub line: LogLine,
}

/// The lines of a log's history after a number, from [`Logs::history_after`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HistoryPage {
    /// The lines the history still holds after the number, oldest first.
    pub lines: Vec<NumberedLine>,
    /// How many lines after the number the history dropped to stay within its limits before
    /// they were read.
    pub dropped: u64,
    /// The number of the newest line written, or 0 before the first. A reader whose number is
    /// above it holds a number from another history.
    pub newest: u64,
}

#[derive(Debug, Default)]
struct LogBook {
    lines: NewestLines<MAX_LOG_LINES, MAX_LOG_BYTES>,
    dropped: u64,
    /// The numbered copy, while a reader asked for one.
    history: Option<History>,
    /// The lines from and about each plugin, by its id.
    plugins: BTreeMap<String, PluginLines>,
    /// How many lines went into `lines` and `plugins`, which numbers the next.
    written: u64,
    clock: AppClock,
    /// How many instances have a [`StopRecord`], which numbers the next.
    instances: u64,
    /// The instances that are stopped, in the order they stopped.
    stops: Vec<Stop>,
    /// The stops that [`Logs::take_stops_changed`] saw last, each with its instance's number.
    seen_stops: Vec<(u64, StoppedInstance)>,
}

/// The newest lines from and about one plugin.
#[derive(Debug, Default)]
struct PluginLines {
    from_plugin: NewestLines<MAX_PLUGIN_LOG_LINES, MAX_PLUGIN_LOG_BYTES>,
    from_host: NewestLines<MAX_HOST_LOG_LINES, MAX_HOST_LOG_BYTES>,
}

/// A stopped instance of a plugin.
#[derive(Debug)]
struct Stop {
    instance: u64,
    /// Who the instance is, or `None` for a log that names no plugin.
    writer: Option<Rc<RefCell<Writer>>>,
    stopped: Stopped,
    /// The place it is kept for, if it outlives the instance.
    kept: Option<StopSlot>,
}

impl Stop {
    /// Whether `plugin` counts as stopped for this instance.
    fn is_of(&self, plugin: &str) -> bool {
        self.writer.as_ref().is_some_and(|writer| {
            let writer = writer.borrow();
            writer.trial.is_none() && writer.source.plugin == plugin
        })
    }

    /// What the app may show of the stop, or `None` for a trial and for an instance of no plugin or
    /// without a place.
    fn shown(&self) -> Option<StoppedInstance> {
        let writer = self.writer.as_ref()?.borrow();
        if writer.trial.is_some() {
            return None;
        }
        let feed = writer.source.feed.map(StopSlot::Feed);
        let node = writer.source.node.map(StopSlot::Node).or(feed);
        Some(StoppedInstance {
            plugin: writer.source.plugin.clone(),
            slot: self.kept.or(writer.slot).or(node)?,
            stopped: self.stopped,
        })
    }
}

/// The app's clock, if it gave one, wrapped so that `LogBook` can derive `Debug`.
#[derive(Clone, Default)]
struct AppClock(Option<LogClock>);

impl fmt::Debug for AppClock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("AppClock").field(&self.0.is_some()).finish()
    }
}

#[derive(Debug, Default)]
struct History {
    lines: NewestLines<MAX_LOG_LINES, MAX_LOG_BYTES>,
    /// The number of the newest line, or 0 before the first.
    newest: u64,
}

/// The newest lines of those pushed, at most `LINES` of them and `BYTES` of messages.
#[derive(Debug, Default)]
struct NewestLines<const LINES: usize, const BYTES: usize> {
    kept: VecDeque<NumberedLine>,
    /// The bytes of the messages in `kept`.
    bytes: usize,
}

impl<const LINES: usize, const BYTES: usize> NewestLines<LINES, BYTES> {
    /// Adds `line` and returns how many lines that dropped. A line longer than `BYTES` on its
    /// own is dropped itself, since keeping it would push out every other line.
    fn push(&mut self, line: NumberedLine) -> u64 {
        let len = line.line.message.len();
        if len > BYTES {
            return 1;
        }
        let mut dropped = 0;
        while self.kept.len() == LINES || self.bytes + len > BYTES {
            let Some(oldest) = self.kept.pop_front() else {
                break;
            };
            self.bytes -= oldest.line.message.len();
            dropped += 1;
        }
        self.bytes += len;
        self.kept.push_back(line);
        dropped
    }
}

impl Logs {
    /// An empty log.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A log that writes into this one's lines and names `plugin` in each. Give it to the
    /// [`HostServices`] of that plugin's instance, and [`name_node`](Self::name_node) it once
    /// the graph has given the node its id.
    #[must_use]
    pub fn written_by(&self, plugin: &str) -> Self {
        Self {
            book: Rc::clone(&self.book),
            writer: Some(Rc::new(RefCell::new(Writer {
                source: LogSource {
                    plugin: plugin.into(),
                    node: None,
                    feed: None,
                },
                trial: None,
                slot: None,
            }))),
        }
    }

    /// This log, for an instance that runs as a `trial`. The plugin doesn't count as stopped when
    /// the instance stops, and the host's line says what stopped, until
    /// [`StopRecord::end_trial`]. A log not made with [`written_by`](Self::written_by) names no
    /// plugin, and stays as it was.
    #[must_use]
    pub fn on_trial(self, trial: Trial) -> Self {
        if let Some(writer) = &self.writer {
            writer.borrow_mut().trial = Some(trial);
        }
        self
    }

    /// Names `node` in the lines written from now on through this log and its clones. A log
    /// not made with [`written_by`](Self::written_by) names no source, and this does nothing.
    pub fn name_node(&self, node: NodeId) {
        if let Some(writer) = &self.writer {
            writer.borrow_mut().source.node = Some(node);
        }
    }

    /// Names the price feed `feed` in the lines written from now on through this log and its
    /// clones, as [`name_node`](Self::name_node) names a node.
    pub fn name_feed(&self, feed: u64) {
        if let Some(writer) = &self.writer {
            writer.borrow_mut().source.feed = Some(feed);
        }
    }

    /// Removes and returns the lines written since the last `take`, oldest first.
    #[must_use]
    pub fn take(&self) -> Vec<LogLine> {
        let taken = core::mem::take(&mut self.book.borrow_mut().lines);
        taken.kept.into_iter().map(|line| line.line).collect()
    }

    /// How many lines were dropped to keep the log within [`MAX_LOG_LINES`] and
    /// [`MAX_LOG_BYTES`], since it was made.
    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.book.borrow().dropped
    }

    /// Starts keeping a numbered history of the lines written from now on, beside the lines
    /// [`take`](Self::take) gives, if it isn't kept already. It keeps the newest lines within
    /// [`MAX_LOG_LINES`] and [`MAX_LOG_BYTES`], as the log does.
    pub fn keep_history(&self) {
        self.book
            .borrow_mut()
            .history
            .get_or_insert_with(History::default);
    }

    /// Stops keeping the history and frees it.
    pub fn drop_history(&self) {
        self.book.borrow_mut().history = None;
    }

    /// The history's lines numbered above `after`, or `None` if no history is kept.
    #[must_use]
    pub fn history_after(&self, after: u64) -> Option<HistoryPage> {
        let book = self.book.borrow();
        let history = book.history.as_ref()?;
        let oldest = history.lines.kept.front();
        Some(HistoryPage {
            lines: history
                .lines
                .kept
                .iter()
                .filter(|line| line.number > after)
                .cloned()
                .collect(),
            // Without a line it dropped none, since it always keeps the newest.
            dropped: oldest.map_or(0, |line| {
                line.number.saturating_sub(after.saturating_add(1))
            }),
            newest: history.newest,
        })
    }

    /// The newest lines from or about `plugin`, oldest first. They stay in the log, and what
    /// other readers take stays here.
    #[must_use]
    pub fn plugin_lines(&self, plugin: &str) -> Vec<LogLine> {
        let lines = self.numbered_plugin_lines(plugin).into_iter();
        lines.map(|line| line.line).collect()
    }

    /// The number of the newest of [`numbered_plugin_lines`](Self::numbered_plugin_lines), or
    /// `None` if there are none. While it stays the same, so do the lines.
    #[must_use]
    pub fn newest_plugin_line(&self, plugin: &str) -> Option<u64> {
        let book = self.book.borrow();
        let lines = book.plugins.get(plugin)?;
        let newest = |line: Option<&NumberedLine>| line.map(|line| line.number);
        newest(lines.from_plugin.kept.back()).max(newest(lines.from_host.kept.back()))
    }

    /// [`plugin_lines`](Self::plugin_lines) with each line's number, by which a reader finds a line
    /// again after older ones were dropped.
    #[must_use]
    pub fn numbered_plugin_lines(&self, plugin: &str) -> Vec<NumberedLine> {
        let book = self.book.borrow();
        let Some(lines) = book.plugins.get(plugin) else {
            return Vec::new();
        };
        let mut kept: Vec<&NumberedLine> = lines
            .from_plugin
            .kept
            .iter()
            .chain(&lines.from_host.kept)
            .collect();
        kept.sort_unstable_by_key(|line| line.number);
        kept.into_iter().cloned().collect()
    }

    /// Forgets the lines [`plugin_lines`](Self::plugin_lines) keeps of `plugin` and its
    /// [kept](StopRecord::keep) stops. The host calls it when it unloads the plugin, so the log
    /// holds only what is about loaded plugins.
    pub fn forget_plugin(&self, plugin: &str) {
        self.book.borrow_mut().plugins.remove(plugin);
        self.forget_stops(plugin);
    }

    /// Forgets the [kept](StopRecord::keep) stops of `plugin`. The host calls it when the plugin
    /// gets a new module, about which they say nothing.
    pub fn forget_stops(&self, plugin: &str) {
        self.retain_stops(|of, _| of != plugin);
    }

    /// Forgets the [kept](StopRecord::keep) stops for which `keep` says no, given the plugin and
    /// the place. The host calls it once a place may be gone, such as a removed node's.
    pub fn retain_stops(&self, keep: impl Fn(&str, StopSlot) -> bool) {
        self.book.borrow_mut().stops.retain(|stop| {
            let Some((slot, writer)) = stop.kept.zip(stop.writer.as_ref()) else {
                return true;
            };
            keep(&writer.borrow().source.plugin, slot)
        });
    }

    /// Stamps each line written from now on with the time `clock` gives. The log reads no clock
    /// of its own, and no plugin sees the time.
    pub fn set_clock(&self, clock: LogClock) {
        self.book.borrow_mut().clock = AppClock(Some(clock));
    }

    /// Why and when the host stopped `plugin`, or `None` if none of its instances is stopped and
    /// no stop of an earlier one is [kept](StopRecord::keep). If several are, it is the one that
    /// stopped last.
    #[must_use]
    pub fn stopped(&self, plugin: &str) -> Option<Stopped> {
        self.book
            .borrow()
            .stops
            .iter()
            .rfind(|stop| stop.is_of(plugin))
            .map(|stop| stop.stopped)
    }

    /// Every instance that is stopped now, in the order they stopped. It leaves out
    /// [trials](Self::on_trial), which don't count for their plugins, and an instance that the host
    /// gave no place, with [`StopRecord::take_place`] or [`name_node`](Self::name_node).
    ///
    /// An instance leaves the list once it runs again, another takes its place, or its place or
    /// its plugin is gone. One that is started again and stops again is a new entry with a new
    /// time.
    #[must_use]
    pub fn stops(&self) -> Vec<StoppedInstance> {
        let book = self.book.borrow();
        book.stops.iter().filter_map(Stop::shown).collect()
    }

    /// Whether [`stops`](Self::stops) changed since the last call. Clones share what was seen, so
    /// only one reader should call it.
    #[must_use]
    pub fn take_stops_changed(&self) -> bool {
        let mut book = self.book.borrow_mut();
        let stops: Vec<_> = book
            .stops
            .iter()
            .filter_map(|stop| Some((stop.instance, stop.shown()?)))
            .collect();
        let changed = stops != book.seen_stops;
        book.seen_stops = stops;
        changed
    }

    /// A record of the stops of one instance of the plugin this log names. An instance with
    /// [`HostServices`] has one on its [`NodeLink`]. A tool and a series have no services, so the
    /// host gives them one of these.
    #[must_use]
    pub fn stop_record(&self) -> StopRecord {
        StopRecord::new(self.clone())
    }

    pub(crate) fn number_instance(&self) -> u64 {
        let mut book = self.book.borrow_mut();
        book.instances += 1;
        book.instances
    }

    /// Notes that `instance` stopped for `reason`, with a line that says so, unless it is stopped
    /// already.
    pub(crate) fn note_stop(&self, instance: u64, reason: StopReason) {
        if self.stop_of(instance).is_some() {
            return;
        }
        let message = stop_line(self.trial(), reason);
        let line = self.line(LogLevel::Error, &message, LogAuthor::Host, None);
        // The line and the stop have the same time.
        let at = line.written_at;
        self.add(line);
        self.book.borrow_mut().stops.push(Stop {
            instance,
            writer: self.writer.clone(),
            stopped: Stopped { reason, at },
            kept: None,
        });
    }

    /// Ends the stop of `instance`, which runs again.
    pub(crate) fn clear_stop(&self, instance: u64) {
        self.book
            .borrow_mut()
            .stops
            .retain(|stop| stop.instance != instance);
    }

    /// Ends the stop of `instance`, which is gone, unless it is kept.
    pub(crate) fn drop_stop(&self, instance: u64) {
        self.book
            .borrow_mut()
            .stops
            .retain(|stop| stop.instance != instance || stop.kept.is_some());
    }

    /// Keeps the stop of `instance` for `slot`, in place of the one kept there before. Does
    /// nothing if it isn't stopped or is a trial.
    pub(crate) fn keep_stop(&self, instance: u64, slot: StopSlot) {
        if self.is_on_trial() || self.stop_of(instance).is_none() {
            return;
        }
        self.end_stops_in(slot);
        let mut book = self.book.borrow_mut();
        if let Some(stop) = book.stops.iter_mut().find(|stop| stop.instance == instance) {
            stop.kept = Some(slot);
        }
    }

    /// Puts the instance that writes to this log in `slot`, and ends the stop kept there, unless it
    /// is a trial.
    pub(crate) fn take_place(&self, slot: StopSlot) {
        if let Some(writer) = &self.writer {
            writer.borrow_mut().slot = Some(slot);
        }
        self.end_stops_in(slot);
    }

    /// Ends the stop kept in `slot`: this log's plugin's, or any plugin's if the place has only one
    /// instance. Does nothing for a trial.
    fn end_stops_in(&self, slot: StopSlot) {
        if slot.is_single() && self.writer.is_some() && !self.is_on_trial() {
            self.retain_stops(|_, kept| kept != slot);
        } else {
            self.end_kept_stop(slot);
        }
    }

    /// Ends the stop that this log's plugin has kept in `slot`, unless the instance is a trial.
    pub(crate) fn end_kept_stop(&self, slot: StopSlot) {
        let Some(source) = self.source().filter(|_| !self.is_on_trial()) else {
            return;
        };
        self.retain_stops(|plugin, kept| kept != slot || plugin != source.plugin);
    }

    pub(crate) fn end_trial(&self) {
        if let Some(writer) = &self.writer {
            writer.borrow_mut().trial = None;
        }
    }

    fn is_on_trial(&self) -> bool {
        self.trial().is_some()
    }

    fn trial(&self) -> Option<Trial> {
        self.writer.as_ref()?.borrow().trial
    }

    pub(crate) fn stop_of(&self, instance: u64) -> Option<Stopped> {
        let book = self.book.borrow();
        let stop = book.stops.iter().find(|stop| stop.instance == instance)?;
        Some(stop.stopped)
    }

    fn source(&self) -> Option<LogSource> {
        self.writer
            .as_ref()
            .map(|writer| writer.borrow().source.clone())
    }

    fn now(&self) -> Option<Timestamp> {
        // The clock is the app's code, so the book isn't borrowed while it runs.
        let clock = self.book.borrow().clock.clone();
        clock.0.map(|clock| clock())
    }

    /// Adds a line the host itself writes about the plugin this log names, such as why it
    /// stopped the plugin. The line has no step.
    ///
    /// `message` must hold no text that came from the plugin, since the line counts as the
    /// host's. Write that with [`write_plugin_text`](Self::write_plugin_text).
    pub fn write(&self, level: LogLevel, message: &str) {
        self.push(level, message, LogAuthor::Host, None);
    }

    /// Adds a line in the words of the plugin this log names that it didn't log itself, such as
    /// the error it answered with. It counts as the plugin's, and has no step.
    pub fn write_plugin_text(&self, level: LogLevel, message: &str) {
        self.push(level, message, LogAuthor::Plugin, None);
    }

    fn push(&self, level: LogLevel, message: &str, author: LogAuthor, step: Option<Timestamp>) {
        self.add(self.line(level, message, author, step));
    }

    /// The line for `message`, written now by who writes through this log.
    fn line(
        &self,
        level: LogLevel,
        message: &str,
        author: LogAuthor,
        step: Option<Timestamp>,
    ) -> LogLine {
        LogLine {
            level,
            message: replace_unsafe_characters(message),
            step,
            written_at: self.now(),
            author,
            trial: self.trial(),
            source: self.source(),
        }
    }

    fn add(&self, line: LogLine) {
        let mut book = self.book.borrow_mut();
        // The history never holds a line that is too long on its own, so that gets no number: a
        // reader would take the gap for a line it missed.
        if let Some(history) = &mut book.history
            && line.message.len() <= MAX_LOG_BYTES
        {
            history.newest += 1;
            history.lines.push(NumberedLine {
                number: history.newest,
                line: line.clone(),
            });
        }
        book.written += 1;
        let line = NumberedLine {
            number: book.written,
            line,
        };
        if let Some(source) = &line.line.source {
            let lines = book.plugins.entry(source.plugin.clone()).or_default();
            match line.line.author {
                LogAuthor::Plugin => lines.from_plugin.push(line.clone()),
                LogAuthor::Host => lines.from_host.push(line.clone()),
            };
        }
        book.dropped += book.lines.push(line);
    }
}

/// `message` with U+FFFD in place of each character that could change how the app shows other
/// text (see [`Logs`]).
fn replace_unsafe_characters(message: &str) -> String {
    message
        .chars()
        .map(|c| {
            if is_unsafe_to_show(c) {
                char::REPLACEMENT_CHARACTER
            } else {
                c
            }
        })
        .collect()
}

fn is_unsafe_to_show(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod storage_tests;

#[cfg(test)]
mod net_tests;

#[cfg(test)]
mod socket_tests;

#[cfg(test)]
mod event_stream_tests;

#[cfg(test)]
mod secrets_tests;

#[cfg(test)]
mod bus_tests;

#[cfg(test)]
mod service_tests;

#[cfg(test)]
mod command_tests;

#[cfg(test)]
mod command_availability_tests;
#[cfg(test)]
mod command_state_tests;

#[cfg(test)]
mod connection_state_tests;

#[cfg(test)]
mod catalog_tests;

#[cfg(test)]
mod palette_tests;

#[cfg(test)]
mod quotes_tests;
