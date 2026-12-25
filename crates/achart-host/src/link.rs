//! What a plugin's [`HostServices`](crate::HostServices) and its node share.

use achart_abi::manifest::{Orders, Permission};
use achart_abi::shell::Installed;
use achart_abi::{
    CallResult, CallValue, ConnectionState, ErrorKind, HostError, ServiceRequest, SocketEvent,
};
use achart_core::{Licence, Timestamp};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::format;
use alloc::rc::{Rc, Weak};
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, Ref, RefCell};
use core::mem;

use crate::claims::ClaimQueue;
use crate::panel_orders::PanelOrders;
use crate::quote_board::QuoteBoard;
use crate::recording::{RecordConfig, RecordError, RecorderSlot, Recording};
use crate::socket::{MAX_UNREAD_SOCKET_BYTES, MAX_UNREAD_SOCKET_EVENTS, StreamEnded};
use crate::unanswered::UnansweredOrders;
use crate::{InvokedBy, MAX_UNANSWERED_REQUESTS, MAX_UNREAD_INVOCATIONS, Meter, StopRecord};

/// The connection between a plugin's [`HostServices`](crate::HostServices) and its
/// [`PluginNode`](crate::PluginNode). Get it with [`HostServices::link`](crate::HostServices::link)
/// and give it to [`PluginNode::new`](crate::PluginNode::new). One link serves one node: a node
/// built on it takes over its arming or its strategy's switch, so build a node again with fresh
/// services. Clones share one connection. It holds an `Rc`, so a node and its services stay on one
/// thread.
///
/// The results of the plugin's pending host calls reach the node through it. A result arrives
/// when one of the app's backends finishes a call or reports an event on a connection, which
/// may be during a step or between steps. After each step, and each time the backend finishes calls,
/// the app wakes every node whose link [`has_results`](Self::has_results), and the node passes
/// them on in its next Update (ADR 0021).
///
/// The app arms a live broker through it too: a node whose input needs
/// [`LIVE_ORDERS`](achart_abi::tags::LIVE_ORDERS) passes the orders on only while the link is
/// armed (ADR 0031), and reads what each of the node's updates used from its
/// [`meter`](Self::meter) (ADR 0034).
///
/// A default link connects to no services: its node gets no results, has no grant of orders
/// and isn't journaled.
#[derive(Clone, Debug, Default)]
pub struct NodeLink {
    /// What the node lends the services while it updates (ADR 0016).
    read_licence: ReadLicence,
    /// The time of the step the instance is updating in, which tags its log lines (#263).
    /// `None` outside an Update, such as during Init or a panel, shell or tool message.
    step_time: Rc<Cell<Option<Timestamp>>>,
    results: Inbox,
    /// The names the instance claimed in its plugin's store and waits for.
    claims: ClaimQueue,
    /// Whether the plugin has a permission that reaches outside the graph, which makes its
    /// node journaled.
    journaled: bool,
    /// The orders the plugin was granted, which Init tells it (ADR 0031).
    orders: Option<Orders>,
    /// Whether the plugin was granted network access, which makes an orders input live.
    networked: bool,
    /// The say the user has in a strategy's orders, which the node and the app share, or `None`
    /// while the node has no input for them that the host may hold back.
    strategy: Rc<Cell<Option<StrategyControl>>>,
    /// The strategy's orders that a paper broker hasn't answered.
    unanswered: UnansweredOrders,
    /// What the node used in its latest update (ADR 0034).
    meter: Meter,
    /// Which kind of instance these services belong to: a graph node, a source's catalog
    /// (ADR 0067), a palette provider (ADR 0075) or a source's quotes (ADR 0102).
    kind: InstanceKind,
    /// The entries a quotes instance is to quote, and what it reported about them.
    quotes: Rc<RefCell<QuoteBoard>>,
    /// Whether the host is reading a catalog's ports from Init, while it refuses every call
    /// except a log or a forget, so checking the source has no effect outside the plugin.
    probing: Rc<Cell<bool>>,
    /// The panel message the plugin is answering, which decides the host calls it may make
    /// (ADR 0063).
    panel_message: Rc<Cell<Option<PanelMessage>>>,
    /// The licence of what the node read by its last Update, which a panel's Input lends its
    /// host calls. `None` before Init, or when the last update's context didn't know it.
    last_read: Rc<Cell<Option<Licence>>>,
    /// Whether this node has run at least one Update, so `last_read == None` means the last
    /// update had an unknown licence rather than not having run yet.
    has_updated: Rc<Cell<bool>>,
    /// Whether one of its Updates ended without an error.
    has_updated_well: Rc<Cell<bool>>,
    /// Active single-node recording and `Init` snapshot shared with `HostServices` (#262).
    recorder: RecorderSlot,
    /// The shell message the plugin is answering, which decides the host calls it may make
    /// (ADR 0064).
    shell_message: Rc<Cell<Option<ShellMessage>>>,
    /// The panel plugins and commands the app last sent the shell, which bound the panels it
    /// may open and the commands it may run (ADR 0064). `None` before the first Installed.
    shell_installed: Rc<RefCell<Option<Installed>>>,
    /// Whether the host stopped the instance, and why.
    stop_record: StopRecord,
    /// What a panel requests in the user's name (ADR 0105).
    panel_orders: Rc<RefCell<PanelOrders>>,
}

/// Which kind of plugin instance a [`NodeLink`] connects to its services.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum InstanceKind {
    /// A node in the graph, whose serve calls take other plugins' service calls (ADR 0046).
    #[default]
    Node,
    /// A source's catalog outside the graph, whose serve calls take only the app's
    /// [`Bus::call_catalog`](crate::Bus::call_catalog) (ADR 0067).
    Catalog,
    /// A palette provider outside the graph, whose serve calls take only the app's
    /// [`Bus::call_palette`](crate::Bus::call_palette) (ADR 0075).
    Palette,
    /// A source's quotes outside the graph, which serve nothing and take their entries from
    /// the app through [`PluginQuotes`](crate::PluginQuotes) (ADR 0102).
    Quotes,
}

impl InstanceKind {
    /// What an error message calls an instance of this kind.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Node => "node",
            Self::Catalog => "catalog",
            Self::Palette => "palette instance",
            Self::Quotes => "quotes instance",
        }
    }
}

/// A message the host sends a panel between steps (ADR 0063).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PanelMessage {
    /// The theme's lengths and durations.
    Theme,
    /// A request for the panel's draw list.
    View,
    /// An input event.
    Input,
    /// What the app sets for the panel (ADR 0102).
    AppData,
}

/// A message the host sends the shell (ADR 0064).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShellMessage {
    /// The theme's lengths and durations.
    Theme,
    /// The saved state, at the start.
    Start,
    /// The installed panel plugins and commands.
    Installed,
    /// A request for a window's items.
    View,
    /// An input event, which may act for the user or not.
    Input {
        /// Whether the event is a button press or release, a key press or typed text, which lets
        /// the shell make its calls.
        acts: bool,
    },
    /// One of the shell's own commands.
    Command {
        /// Who started it. The shell's own calls are denied during a command a developer tool
        /// started.
        by: InvokedBy,
    },
    /// A request for its state.
    Save,
}

impl ShellMessage {
    /// Whether the shell may make its calls while it answers the message: during an Input that
    /// acts, or a Command that a developer tool didn't start.
    pub(crate) const fn acts(self) -> bool {
        match self {
            Self::Input { acts } => acts,
            Self::Command { by } => by.lets_shell_act(),
            Self::Theme | Self::Start | Self::Installed | Self::View | Self::Save => false,
        }
    }
}

impl NodeLink {
    pub(crate) fn new(journaled: bool, orders: Option<Orders>, networked: bool) -> Self {
        Self {
            journaled,
            orders,
            networked,
            ..Self::default()
        }
    }

    /// This link, for the instance whose stops `stop_record` notes.
    pub(crate) fn with_stop_record(self, stop_record: StopRecord) -> Self {
        Self {
            stop_record,
            ..self
        }
    }

    /// Whether the host stopped the plugin's instance, and why. A node that the graph runs again
    /// after a failure counts as running once a call succeeds.
    #[must_use]
    pub fn stop_record(&self) -> &StopRecord {
        &self.stop_record
    }

    /// Whether the node's live orders pass on, or `None` if it has no input that needs
    /// [`LIVE_ORDERS`](achart_abi::tags::LIVE_ORDERS). A new node starts disarmed.
    #[must_use]
    pub fn arm_state(&self) -> Option<ArmState> {
        match self.strategy.get() {
            Some(StrategyControl::Arming(state)) => Some(state),
            Some(StrategyControl::Switch(_)) | None => None,
        }
    }

    /// Lets the node's live orders pass on, from the next order its gate sees. Call it once the
    /// user has confirmed. Returns `false`, and arms nothing, if the node has no gate.
    #[must_use = "arming fails on a node without a gate"]
    pub fn arm(&self) -> bool {
        let has_gate = self.arm_state().is_some();
        if has_gate {
            let armed = StrategyControl::Arming(ArmState::Armed);
            self.strategy.set(Some(armed));
        }
        has_gate
    }

    /// Stops the node's live orders until [`arm`](Self::arm). Does nothing to a node without a
    /// gate.
    pub fn disarm(&self) {
        if self.arm_state().is_some() {
            let disarmed = StrategyControl::Arming(ArmState::Disarmed);
            self.strategy.set(Some(disarmed));
        }
    }

    /// Whether a paper broker gets its strategy's orders, or `None` if the node has no input for a
    /// strategy's orders on paper (ADR 0105). A new node starts as [`StrategySwitch::NeverOff`], or
    /// as [`HostServices::with_strategy_switch`](crate::HostServices::with_strategy_switch) says.
    #[must_use]
    pub fn strategy_switch(&self) -> Option<StrategySwitch> {
        match self.strategy.get() {
            Some(StrategyControl::Switch(switch)) => Some(switch),
            Some(StrategyControl::Arming(_)) | None => None,
        }
    }

    /// Switches a paper broker's strategy off, from the next change on its input. Returns `false`,
    /// and does nothing, if the node has no such switch.
    #[must_use = "a node without a switch goes on taking its strategy's orders"]
    pub fn switch_strategy_off(&self) -> bool {
        let has_switch = self.strategy_switch().is_some();
        if has_switch {
            self.set_strategy_switch(StrategySwitch::Off);
        }
        has_switch
    }

    /// Switches a paper broker's strategy on again, from the next change on its input. One that is
    /// on stays as it is. Returns `false`, and does nothing, if the node has no such switch.
    #[must_use = "a node without a switch has nothing to switch on"]
    pub fn switch_strategy_on(&self) -> bool {
        let switch = self.strategy_switch();
        if switch == Some(StrategySwitch::Off) {
            self.set_strategy_switch(StrategySwitch::OnAgain);
        }
        switch.is_some()
    }

    /// The orders of its strategy that a paper broker has got and hasn't answered (ADR 0105). They
    /// are none for a node without outputs for the answers.
    #[must_use]
    pub fn unanswered_orders(&self) -> &UnansweredOrders {
        &self.unanswered
    }

    /// Gives this link the orders that the broker of the node before didn't answer. Clones made
    /// before keep their own.
    pub(crate) fn set_unanswered_orders(&mut self, unanswered: UnansweredOrders) {
        self.unanswered = unanswered;
    }

    pub(crate) fn set_strategy_switch(&self, to: StrategySwitch) {
        self.strategy.set(Some(StrategyControl::Switch(to)));
    }

    /// The meter this node records each update's fuel and time in. The app takes the usage
    /// from it after each step, and gives it a [`Clock`](crate::Clock) to measure time.
    #[must_use]
    pub fn meter(&self) -> Meter {
        self.meter.clone()
    }

    /// Starts recording this node's inputs, host calls and outputs (#262, ADR 0074).
    ///
    /// May be called before [`PluginNode::new`](crate::PluginNode::new) or on a running node.
    /// When no recording is active, the node pays no recording overhead.
    ///
    /// # Errors
    ///
    /// Returns [`RecordError::NotANode`] on a catalog, palette or quotes link,
    /// [`RecordError::AlreadyRecording`] if a recording is already active,
    /// [`RecordError::SettingsMismatch`] or [`RecordError::OutputPortCountMismatch`] if `config`
    /// disagrees with the initialized node, [`RecordError::ExportForbidden`] if the node's
    /// licence record or `initial_outputs` forbid export (ADR 0016), or
    /// [`RecordError::UnknownLicence`] if a prior update ran without a read licence. A header
    /// larger than [`RecordConfig::with_byte_limit`] permits returns [`RecordError::TooLarge`].
    pub fn start_recording(&self, config: RecordConfig) -> Result<(), RecordError> {
        if self.kind != InstanceKind::Node {
            return Err(RecordError::NotANode);
        }
        self.recorder.start(
            config,
            self.last_read.get(),
            self.has_updated.get(),
            self.received_licence(),
        )
    }

    /// Stops the active recording on this node and returns it, or the error that ended it
    /// (such as [`RecordError::ExportForbidden`] if a step carried non-exportable rows).
    ///
    /// # Errors
    ///
    /// Returns [`RecordError::NotRecording`] if no recording was started,
    /// [`RecordError::NodeNotInitialized`] if `PluginNode::new` never ran on this link, or the
    /// licence/validation error that stopped the recording.
    pub fn stop_recording(&self) -> Result<Recording, RecordError> {
        self.recorder.stop()
    }

    /// Whether a recording is currently active on this node.
    #[must_use]
    pub fn is_recording(&self) -> bool {
        self.recorder.is_recording()
    }

    pub(crate) fn recorder(&self) -> &RecorderSlot {
        &self.recorder
    }

    pub(crate) fn granted_orders(&self) -> Option<Orders> {
        self.orders
    }

    pub(crate) fn networked(&self) -> bool {
        self.networked
    }

    /// Gives the user this say in a strategy's orders, or none.
    pub(crate) fn set_strategy_control(&self, control: Option<StrategyControl>) {
        self.strategy.set(control);
    }

    /// Whether results wait for the node's next update, so the app should wake it.
    #[must_use]
    pub fn has_results(&self) -> bool {
        !self.results.0.borrow().arrived.is_empty()
    }

    /// Whether the node is still waiting for the result of a call it made. That includes a result
    /// that has arrived but that the node hasn't read yet. The events of a connection, a
    /// subscription or an event stream don't count, since those go on for as long as it is open.
    #[must_use]
    pub fn awaits_results(&self) -> bool {
        let results = self.results.0.borrow();
        !results.arrived.is_empty() || results.unfinished.values().any(|&wanted| wanted)
    }

    /// How the node's connection to where its data comes from stands, as it last reported it
    /// with [`HostRequest::ConnectionState`](achart_abi::HostRequest::ConnectionState), or
    /// `None` if this instance hasn't reported (ADR 0064).
    #[must_use]
    pub fn connection(&self) -> Option<ConnectionState> {
        self.results.connection()
    }

    pub(crate) fn read_licence(&self) -> &ReadLicence {
        &self.read_licence
    }

    /// The time of the step the instance is updating in, or `None` outside an Update.
    pub(crate) fn step_time(&self) -> Option<Timestamp> {
        self.step_time.get()
    }

    /// Sets the running step's time to `now` until the returned guard drops, restoring whatever
    /// time was set before.
    #[must_use = "dropping the guard clears the step time at once"]
    pub(crate) fn enter_step(&self, now: Timestamp) -> StepGuard<'_> {
        let previous = self.step_time.replace(Some(now));
        StepGuard {
            slot: &self.step_time,
            previous,
        }
    }

    pub(crate) fn claims(&self) -> &ClaimQueue {
        &self.claims
    }

    /// Whether one of the instance's Updates ended without an error.
    pub(crate) fn has_updated_well(&self) -> bool {
        self.has_updated_well.get()
    }

    pub(crate) fn inbox(&self) -> &Inbox {
        &self.results
    }

    /// Removes and returns the results that arrived since the last call, oldest first.
    ///
    /// The node reads them all in its update, so each stream starts counting unread events
    /// again, a stream that had ended is gone, and a stream whose Opened the node now has may
    /// take sends.
    pub(crate) fn take_results(&self) -> Vec<CallResult> {
        let mut results = self.results.0.borrow_mut();
        reset_streams_for_take(&mut results);
        if results.storage_reads.is_empty() {
            results.arrived.drain(..).collect()
        } else {
            let taken: Vec<CallResult> = results.arrived.drain(..).collect();
            for result in &taken {
                results.storage_reads.remove(&result.id);
            }
            taken
        }
    }

    /// As [`take_results`](Self::take_results), pairing each taken result with the storage key
    /// it read if the call was a `StorageGet`, so the node recorder can redact the stored bytes.
    pub(crate) fn take_results_with_storage_keys(&self) -> Vec<(CallResult, Option<String>)> {
        let mut results = self.results.0.borrow_mut();
        reset_streams_for_take(&mut results);
        let taken: Vec<CallResult> = results.arrived.drain(..).collect();
        if results.storage_reads.is_empty() {
            taken.into_iter().map(|result| (result, None)).collect()
        } else {
            taken
                .into_iter()
                .map(|result| {
                    let key = results.storage_reads.remove(&result.id);
                    (result, key)
                })
                .collect()
        }
    }

    pub(crate) fn journaled(&self) -> bool {
        self.journaled
    }

    /// Makes the node journaled. Only for the services, before they hand out the link: a
    /// clone keeps what this link said when it was made.
    pub(crate) fn make_journaled(&mut self) {
        self.journaled = true;
    }

    /// Whether the link is a catalog's, from
    /// [`HostServices::for_catalog`](crate::HostServices::for_catalog).
    #[must_use]
    pub fn is_catalog(&self) -> bool {
        self.kind == InstanceKind::Catalog
    }

    /// Whether the link is a palette instance's, from
    /// [`HostServices::for_palette`](crate::HostServices::for_palette).
    #[must_use]
    pub fn is_palette(&self) -> bool {
        self.kind == InstanceKind::Palette
    }

    /// The licence of every bus message, service request, service answer and app data this
    /// instance has received (ADR 0029, ADR 0046, ADR 0102). It starts allowing everything and
    /// only gets stricter over the instance's life.
    #[must_use]
    pub fn received_licence(&self) -> Licence {
        self.results.received_licence()
    }

    pub(crate) fn kind(&self) -> InstanceKind {
        self.kind
    }

    pub(crate) fn kind_name(&self) -> &'static str {
        self.kind.name()
    }

    pub(crate) fn quote_board(&self) -> &RefCell<QuoteBoard> {
        &self.quotes
    }

    /// Whether the link is a quotes instance's, from
    /// [`HostServices::for_quotes`](crate::HostServices::for_quotes).
    #[must_use]
    pub fn is_quotes(&self) -> bool {
        self.kind == InstanceKind::Quotes
    }

    /// Makes the link a quotes instance's, as [`make_journaled`](Self::make_journaled) makes
    /// it journaled.
    pub(crate) fn make_quotes(&mut self) {
        self.kind = InstanceKind::Quotes;
    }

    /// Makes the link a catalog's, as [`make_journaled`](Self::make_journaled) makes it
    /// journaled.
    pub(crate) fn make_catalog(&mut self) {
        self.kind = InstanceKind::Catalog;
    }

    /// Makes the link a palette instance's, as [`make_journaled`](Self::make_journaled) makes
    /// it journaled.
    pub(crate) fn make_palette(&mut self) {
        self.kind = InstanceKind::Palette;
    }

    /// What the panel requests in the user's name.
    pub(crate) fn panel_orders(&self) -> &RefCell<PanelOrders> {
        &self.panel_orders
    }

    pub(crate) fn probing(&self) -> bool {
        self.probing.get()
    }

    pub(crate) fn set_probing(&self, probing: bool) {
        self.probing.set(probing);
    }

    /// The panel message the plugin is answering now, or `None` outside one.
    pub(crate) fn panel_message(&self) -> Option<PanelMessage> {
        self.panel_message.get()
    }

    pub(crate) fn set_panel_message(&self, message: Option<PanelMessage>) {
        self.panel_message.set(message);
    }

    /// The shell message the plugin is answering now, or `None` outside one.
    pub(crate) fn shell_message(&self) -> Option<ShellMessage> {
        self.shell_message.get()
    }

    pub(crate) fn set_shell_message(&self, message: Option<ShellMessage>) {
        self.shell_message.set(message);
    }

    /// The panel plugins and commands the app last sent the shell, or `None` before the first.
    pub(crate) fn shell_installed(&self) -> Ref<'_, Option<Installed>> {
        self.shell_installed.borrow()
    }

    pub(crate) fn set_shell_installed(&self, installed: Installed) {
        *self.shell_installed.borrow_mut() = Some(installed);
    }

    /// The licence of what the node read by its last Update or Init.
    pub(crate) fn last_read(&self) -> Option<Licence> {
        self.last_read.get()
    }

    pub(crate) fn set_last_read(&self, licence: Option<Licence>) {
        self.last_read.set(licence);
    }

    /// Monotonically tightens the licence of what this node has read across updates (ADR 0016),
    /// so a later update can never relax an earlier restriction or clear an unknown licence.
    pub(crate) fn tighten_last_read(&self, licence: Option<Licence>) {
        let combined = match (self.last_read.get(), licence) {
            (Some(previous), Some(current)) => Some(previous.and(current)),
            (None, Some(_) | None) | (Some(_), None) => None,
        };
        self.last_read.set(combined);
    }

    pub(crate) fn mark_updated(&self) {
        self.has_updated.set(true);
    }

    pub(crate) fn mark_updated_well(&self) {
        self.has_updated_well.set(true);
    }
}

/// Whether a live broker passes its orders on (ADR 0031), from [`NodeLink::arm_state`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArmState {
    /// Orders that arrive are dropped. A new node starts here.
    Disarmed,
    /// Orders that arrive pass on, once each.
    Armed,
}

/// Whether a paper broker gets its strategy's orders (ADR 0105), from
/// [`NodeLink::strategy_switch`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StrategySwitch {
    /// Everything the strategy sends reaches the broker, its history too.
    #[default]
    NeverOff,
    /// Nothing reaches the broker, and what came meanwhile never will.
    Off,
    /// The strategy's new orders reach the broker, and nothing from before.
    OnAgain,
}

/// What the user has a say in about a strategy's orders: a live broker is armed (ADR 0031), and a
/// paper broker's strategy is switched (ADR 0105). No node has both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StrategyControl {
    /// The broker trades for real.
    Arming(ArmState),
    /// The broker trades on paper.
    Switch(StrategySwitch),
}

/// Where the results of a node's pending host calls wait for the node.
#[derive(Clone, Debug, Default)]
pub(crate) struct Inbox(Rc<RefCell<Results>>);

/// An [`Inbox`] that's gone once its node and services are.
#[derive(Clone, Debug)]
pub(crate) struct WeakInbox(Weak<RefCell<Results>>);

impl WeakInbox {
    /// The inbox, if its node or services are still there.
    pub(crate) fn upgrade(&self) -> Option<Inbox> {
        self.0.upgrade().map(Inbox)
    }

    /// Whether `self` and `other` are handles to the same inbox.
    pub(crate) fn same(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Debug, Default)]
struct Results {
    /// The results the node hasn't taken, in the order they arrived.
    arrived: VecDeque<CallResult>,
    /// The calls that haven't finished, and whether the plugin still wants each one's result.
    unfinished: BTreeMap<u64, bool>,
    /// The connections and event streams whose stream of events hasn't ended, and those whose
    /// last events wait for the node (ADR 0024, ADR 0025).
    streams: BTreeMap<u64, Stream>,
    /// The secret values the host put into each call, which it hides in the call's failures
    /// (ADR 0026). A backend's error may quote the URL or the request, and the plugin must not
    /// read them there.
    hidden: BTreeMap<u64, Vec<String>>,
    /// The licence of the messages the bus delivered to the node, which the graph's record of
    /// what it has read can't see (ADR 0029), and of the requests and answers it got from
    /// services (ADR 0046).
    received: Licence,
    /// The requests to the node's services that it hasn't answered, by the id it got each with.
    unanswered: BTreeMap<u64, Unanswered>,
    /// The id of the next request to the node's services.
    next_request: u64,
    /// Keys of in-flight `StorageGet` calls by call id, so recordings redact their values even
    /// if the read started before recording began (ADR 0074).
    storage_reads: BTreeMap<u64, String>,
    /// The permissions whose absence made the services refuse a catalog's call since the latest
    /// request reached it, each once, at most [`MAX_REFUSED_PERMISSIONS`] (ADR 0067).
    refused_permissions: Vec<Permission>,
    /// How many times the instance failed: a node's Update or `OutputsFor`, or the shell,
    /// trapped, ran out of fuel or answered with an error. A command state it reported before
    /// its latest failure no longer holds (ADR 0078). A count, since the graph runs a node
    /// again after a failed update, and its reports after that hold.
    failures: u64,
    /// How the node's connection stands, as it last reported it (ADR 0064). Unlike a toggle's
    /// state, a failed update doesn't clear it: a source reports only when its connection
    /// changes, and one update that runs out of fuel leaves the socket as it was. A rebuilt
    /// node has a new inbox, so a restart, a replace or a reload clears it.
    connection: Option<ConnectionState>,
}

/// The most permissions a catalog's record of refusals holds, so a catalog that calls many
/// different hosts can't grow the record without bound. The app needs to name only a few.
const MAX_REFUSED_PERMISSIONS: usize = 16;

/// A request to a service the node serves, which it hasn't answered.
#[derive(Debug)]
struct Unanswered {
    /// Who sent it.
    caller: Caller,
    /// The id of the serve call it came through.
    serve: u64,
}

/// A call to a service, which the answer goes back to: a plugin's (ADR 0046), or the app's to
/// a catalog (ADR 0067) or a palette provider (ADR 0075).
#[derive(Clone, Debug)]
pub(crate) enum Caller {
    /// A node's call.
    Node {
        /// The calling node's inbox, which is gone once the node is.
        inbox: WeakInbox,
        /// The id of its call.
        id: u64,
    },
    /// The app's call, whose answer waits in the [`Reply`](crate::Reply) the app holds. It is
    /// gone once the app drops the reply.
    App(Weak<RefCell<Option<Answer>>>),
}

/// An answer to the app's call, or why there is none.
pub(crate) type Answer = Result<crate::Delivered, HostError>;

impl Caller {
    /// Gives the caller `answer`, which carries `licence`, or why there is none. Does nothing if
    /// the caller is gone or forgot the call.
    pub(crate) fn answer(&self, answer: Result<&[u8], HostError>, licence: Licence) {
        match self {
            Self::Node { inbox, id } => {
                if let Some(inbox) = inbox.upgrade() {
                    inbox.push_answer(*id, answer, licence);
                }
            }
            Self::App(slot) => {
                if let Some(slot) = slot.upgrade() {
                    let answer = answer.map(|message| crate::Delivered {
                        message: message.to_vec(),
                        licence,
                    });
                    *slot.borrow_mut() = Some(answer);
                }
            }
        }
    }

    /// Whether the caller still waits for the answer: the app hasn't dropped its reply. A
    /// node's call counts as waiting, since only its node knows whether it forgot it.
    pub(crate) fn is_waiting(&self) -> bool {
        match self {
            Self::Node { .. } => true,
            Self::App(slot) => slot.strong_count() > 0,
        }
    }

    /// Tells the caller its call failed with `kind` and `message`.
    pub(crate) fn fail(&self, kind: ErrorKind, message: &str) {
        let error = HostError {
            kind,
            message: message.into(),
        };
        self.answer(Err(error), Licence::default());
    }
}

impl Drop for Results {
    /// Fails the requests the node never answered, so their callers don't wait for ever.
    fn drop(&mut self) {
        for Unanswered { caller, .. } in mem::take(&mut self.unanswered).into_values() {
            caller.fail(
                ErrorKind::Failed,
                "the plugin providing the service was removed before it answered",
            );
        }
    }
}

/// A connection's stream of events.
#[derive(Debug, Default)]
struct Stream {
    /// Whether the backend has reported Opened.
    opened: bool,
    /// Whether the node has taken the Opened event, so it may send. Sends follow what the node
    /// has seen rather than when the backend reported, so a plugin's sends don't depend on
    /// timing it can't observe.
    node_saw_opened: bool,
    /// Whether the stream has ended. It stays until the node takes its last events, so they
    /// still count against the node's limits.
    ended: bool,
    /// The events waiting in `arrived`, and the bytes of their messages.
    unread_events: usize,
    unread_bytes: usize,
    /// Shared, unless the stream carries what the app sends.
    budget: Budget,
}

/// The limits a stream's unread results count against.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Budget {
    /// [`MAX_UNREAD_SOCKET_EVENTS`] and [`MAX_UNREAD_SOCKET_BYTES`], shared by the node's
    /// connections, subscriptions and serve calls.
    #[default]
    Shared,
    /// [`MAX_UNREAD_INVOCATIONS`], for one stream of what the app sends alone.
    FromApp,
}

/// Whether a connection may take a send (see [`Inbox::stream_state`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StreamState {
    /// Its stream has ended, or it never opened one.
    Ended,
    /// The node hasn't taken its Opened event yet.
    Opening,
    /// The node has taken its Opened event.
    Open,
}

impl Inbox {
    /// Expects the result of call `id`.
    pub(crate) fn expect(&self, id: u64) {
        self.0.borrow_mut().unfinished.insert(id, true);
    }

    /// Whether the plugin waits for the result of pending call `id`.
    pub(crate) fn is_wanted(&self, id: u64) -> bool {
        self.0.borrow().unfinished.get(&id) == Some(&true)
    }

    /// Marks pending call `id` as a `StorageGet` for `key` so recordings redact its bytes.
    pub(crate) fn mark_storage_read(&self, id: u64, key: &str) {
        self.0.borrow_mut().storage_reads.insert(id, key.into());
    }

    /// Queues `result` for the node, unless the plugin forgot its call.
    pub(crate) fn push(&self, mut result: CallResult) {
        let mut results = self.0.borrow_mut();
        let hidden = results.hidden.remove(&result.id).unwrap_or_default();
        hide_in(&mut result.outcome, &hidden);
        if results.unfinished.remove(&result.id) != Some(false) {
            results.arrived.push_back(result);
        }
    }

    /// Adds `values`, which the host put into call `id`, to those it hides in the call's
    /// failures. Add them before the backend can report, which may be before it returns.
    pub(crate) fn hide_in_failures(&self, id: u64, values: Vec<String>) {
        let values: Vec<String> = values
            .into_iter()
            .filter(|value| !value.is_empty())
            .collect();
        if values.is_empty() {
            return;
        }
        let mut results = self.0.borrow_mut();
        results.hidden.entry(id).or_default().extend(values);
    }

    /// Forgets the values hidden in call `id`'s failures, for a call the backend never got.
    pub(crate) fn stop_hiding(&self, id: u64) {
        self.0.borrow_mut().hidden.remove(&id);
    }

    /// Throws away the result of call `id`, now if it has arrived or else when it does.
    /// Returns whether call `id` was waiting for the node.
    pub(crate) fn forget(&self, id: u64) -> bool {
        let mut results = self.0.borrow_mut();
        results.storage_reads.remove(&id);
        if let Some(wanted) = results.unfinished.get_mut(&id) {
            *wanted = false;
            return true;
        }
        let before = results.arrived.len();
        results.arrived.retain(|result| result.id != id);
        results.arrived.len() < before
    }

    /// Expects a stream of events for connect call `id`.
    pub(crate) fn open_stream(&self, id: u64) {
        self.0.borrow_mut().streams.insert(id, Stream::default());
    }

    /// Expects a stream of what the app sends call `id`: the invocations of a handle-commands call,
    /// the sets of a quoted entries call or the news of an order. It has a budget of its own (see
    /// [`MAX_UNREAD_INVOCATIONS`]).
    pub(crate) fn open_app_stream(&self, id: u64) {
        let stream = Stream {
            budget: Budget::FromApp,
            ..Stream::default()
        };
        self.0.borrow_mut().streams.insert(id, stream);
    }

    /// Queues an event of connection `id` for the node, or a failure, which ends the stream.
    ///
    /// The stream fails instead if the event is a message before Opened or a second Opened,
    /// or if it takes the node's unread events past [`MAX_UNREAD_SOCKET_EVENTS`] or their
    /// bytes past [`MAX_UNREAD_SOCKET_BYTES`], counted over all its connections.
    ///
    /// # Errors
    ///
    /// [`StreamEnded`] if the stream has ended, before this event or because it failed now.
    /// Closed ends it too, as it should, and returns `Ok`.
    pub(crate) fn push_event(
        &self,
        id: u64,
        event: Result<SocketEvent, HostError>,
    ) -> Result<(), StreamEnded> {
        let mut results = self.0.borrow_mut();
        let budget = unread_budget(&results.streams);
        let stream = results
            .streams
            .get_mut(&id)
            .filter(|stream| !stream.ended)
            .ok_or(StreamEnded)?;
        let admitted = event.and_then(|event| {
            check_order(stream, &event)?;
            // Closed is exempt, since it frees what the stream held.
            if !event.ends_stream() {
                count_unread(stream, budget, event.message_bytes())?;
            }
            Ok(event)
        });
        let closes = admitted.as_ref().is_ok_and(SocketEvent::ends_stream);
        let mut outcome = admitted.and_then(|event| encode_event(&event));
        let failed = outcome.is_err();
        let ended = failed || closes;
        stream.ended = ended;
        hide_in(
            &mut outcome,
            results.hidden.get(&id).map_or(&[], Vec::as_slice),
        );
        if ended {
            results.hidden.remove(&id);
        }
        results.arrived.push_back(CallResult { id, outcome });
        if failed { Err(StreamEnded) } else { Ok(()) }
    }

    /// Queues a message for subscribe call `id`, whose stream [`open_stream`](Self::open_stream)
    /// opened, and adds its `licence` to what the node has received (ADR 0029). Messages count
    /// against the same limits as connections' events, and a message past them fails the
    /// subscription.
    ///
    /// # Errors
    ///
    /// [`StreamEnded`] if the subscription has ended, before this message or because it
    /// failed now.
    pub(crate) fn push_message(
        &self,
        id: u64,
        message: &[u8],
        licence: Licence,
    ) -> Result<(), StreamEnded> {
        self.push_counted(id, message.len(), licence, || {
            message.to_vec().encode().map_err(|_too_large| HostError {
                kind: ErrorKind::TooLarge,
                message: "the message is longer than 4 GiB".into(),
            })
        })
    }

    /// Queues `value`, encoded as call `id`'s results are, for a stream that
    /// [`open_app_stream`](Self::open_app_stream) opened: an
    /// [`Invocation`](achart_abi::commands::Invocation) (ADR 0052) or a set of entries to quote
    /// (ADR 0102). It comes from the app, so it adds no licence. The values count against
    /// [`MAX_UNREAD_INVOCATIONS`], past which the call fails.
    ///
    /// The app made and checked the value, so its bytes aren't limited apart from that count.
    ///
    /// # Errors
    ///
    /// [`StreamEnded`] if the call's stream has ended, before this value or because it failed
    /// now.
    pub(crate) fn push_from_app(&self, id: u64, value: &[u8]) -> Result<(), StreamEnded> {
        self.push_counted(id, value.len(), Licence::default(), || Ok(value.to_vec()))
    }

    /// Ends stream `id` after what it has got, which the node still takes.
    pub(crate) fn finish_stream(&self, id: u64) {
        if let Some(stream) = self.0.borrow_mut().streams.get_mut(&id) {
            stream.ended = true;
        }
    }

    /// Queues the value `encode` gives, of `len` bytes, for stream `id`, counting it against
    /// the node's unread limits, past which it fails the stream instead.
    fn push_counted(
        &self,
        id: u64,
        len: usize,
        licence: Licence,
        encode: impl FnOnce() -> Result<Vec<u8>, HostError>,
    ) -> Result<(), StreamEnded> {
        let mut results = self.0.borrow_mut();
        let shared = unread_budget(&results.streams);
        let stream = results
            .streams
            .get_mut(&id)
            .filter(|stream| !stream.ended)
            .ok_or(StreamEnded)?;
        let budget = match stream.budget {
            Budget::Shared => shared,
            Budget::FromApp => (
                MAX_UNREAD_INVOCATIONS.saturating_sub(stream.unread_events),
                usize::MAX,
            ),
        };
        let outcome = count_unread(stream, budget, len).and_then(|()| encode());
        let failed = outcome.is_err();
        // The failure is the last result the stream gets.
        stream.ended = failed;
        if !failed {
            results.received = results.received.and(licence);
        }
        results.arrived.push_back(CallResult { id, outcome });
        if failed { Err(StreamEnded) } else { Ok(()) }
    }

    /// Queues `request`, from `caller` to the service the node serves with serve call `serve`,
    /// and adds its `licence` to what the node has received. Requests count against the same
    /// limits as a subscription's messages, and a request past them fails the serve call.
    ///
    /// # Errors
    ///
    /// Why the request can't reach the node, which the caller's call then fails with: the serve
    /// call has ended or failed now (Failed or Too large), or the node already holds
    /// [`MAX_UNANSWERED_REQUESTS`] requests it hasn't answered (Too large).
    pub(crate) fn push_request(
        &self,
        serve: u64,
        request: &[u8],
        licence: Licence,
        caller: Caller,
    ) -> Result<(), HostError> {
        let mut results = self.0.borrow_mut();
        if results.unanswered.len() >= MAX_UNANSWERED_REQUESTS {
            return Err(HostError {
                kind: ErrorKind::TooLarge,
                message: format!(
                    "the provider holds {MAX_UNANSWERED_REQUESTS} requests it hasn't answered"
                ),
            });
        }
        let id = results.next_request;
        let budget = unread_budget(&results.streams);
        let stream = results
            .streams
            .get_mut(&serve)
            .filter(|stream| !stream.ended)
            .ok_or_else(|| HostError {
                kind: ErrorKind::Failed,
                message: "the provider stopped serving the service".into(),
            })?;
        let outcome = count_unread(stream, budget, request.len()).and_then(|()| {
            let value = ServiceRequest {
                id,
                request: request.to_vec(),
            };
            value.encode().map_err(|_too_large| HostError {
                kind: ErrorKind::TooLarge,
                message: "the request is longer than 4 GiB".into(),
            })
        });
        let refusal = outcome.as_ref().err().cloned();
        // The failure is the last result the serve call gets.
        stream.ended = refusal.is_some();
        results.arrived.push_back(CallResult { id: serve, outcome });
        if let Some(refusal) = refusal {
            return Err(refusal);
        }
        results.received = results.received.and(licence);
        // Refusals recorded before this request say nothing about its answer.
        results.refused_permissions.clear();
        results.next_request += 1;
        results.unanswered.insert(id, Unanswered { caller, serve });
        Ok(())
    }

    /// Records `permission` as refused, unless the record holds it already or is full.
    pub(crate) fn record_refused_permission(&self, permission: &Permission) {
        let refused = &mut self.0.borrow_mut().refused_permissions;
        if !refused.contains(permission) && refused.len() < MAX_REFUSED_PERMISSIONS {
            refused.push(permission.clone());
        }
    }

    /// The permissions the services have refused since the latest request arrived, each once,
    /// in the order they were first refused.
    pub(crate) fn refused_permissions(&self) -> Vec<Permission> {
        self.0.borrow().refused_permissions.clone()
    }

    /// The caller of request `id`, if the node hasn't answered it.
    pub(crate) fn caller(&self, id: u64) -> Option<Caller> {
        let results = self.0.borrow();
        results
            .unanswered
            .get(&id)
            .map(|unanswered| unanswered.caller.clone())
    }

    /// Notes that the node answered request `id`.
    pub(crate) fn answered(&self, id: u64) {
        self.0.borrow_mut().unanswered.remove(&id);
    }

    /// Ends serve call `serve`'s stream, and fails the requests that came through it that the
    /// node hasn't answered, read or not.
    pub(crate) fn end_serve(&self, serve: u64) {
        self.end_stream(serve);
        let mut results = self.0.borrow_mut();
        let (ended, kept): (BTreeMap<_, _>, BTreeMap<_, _>) = mem::take(&mut results.unanswered)
            .into_iter()
            .partition(|(_, unanswered)| unanswered.serve == serve);
        results.unanswered = kept;
        // Not while the inbox is borrowed: a caller can't be this node, but the answer goes
        // through another inbox all the same.
        drop(results);
        for Unanswered { caller, .. } in ended.into_values() {
            caller.fail(
                ErrorKind::Failed,
                "the provider stopped serving the service before it answered",
            );
        }
    }

    /// Ends every stream, so the instance takes no more requests, and fails each request it
    /// hasn't answered with `message`, for a catalog or palette instance that failed
    /// (ADR 0067, ADR 0075). Its callers then don't wait for an answer that won't come.
    pub(crate) fn fail_all(&self, message: &str) {
        let mut results = self.0.borrow_mut();
        for stream in results.streams.values_mut() {
            stream.ended = true;
        }
        let unanswered = mem::take(&mut results.unanswered);
        // Not while the inbox is borrowed, as in `end_serve`.
        drop(results);
        for Unanswered { caller, .. } in unanswered.into_values() {
            caller.fail(ErrorKind::Failed, message);
        }
    }

    /// Queues `answer` for call `id` unless the plugin forgot it, and adds `licence` to what
    /// the node has received if it gets the answer.
    fn push_answer(&self, id: u64, answer: Result<&[u8], HostError>, licence: Licence) {
        let mut results = self.0.borrow_mut();
        if results.unfinished.remove(&id) == Some(false) {
            return;
        }
        let outcome = answer.and_then(|bytes| {
            bytes.to_vec().encode().map_err(|_too_large| HostError {
                kind: ErrorKind::TooLarge,
                message: "the answer is longer than 4 GiB".into(),
            })
        });
        if outcome.is_ok() {
            results.received = results.received.and(licence);
        }
        results.arrived.push_back(CallResult { id, outcome });
    }

    /// Adds `licence` to what the node has received, for what the app hands a panel (ADR 0102).
    pub(crate) fn receive_licence(&self, licence: Licence) {
        let mut results = self.0.borrow_mut();
        results.received = results.received.and(licence);
    }

    /// The licence of every message the node has received on the bus, and of every request and
    /// answer it got from services. It only gets stricter,
    /// so only a new plugin instance, from replacing or restarting the node, clears it.
    pub(crate) fn received_licence(&self) -> Licence {
        self.0.borrow().received
    }

    /// A handle that doesn't keep the inbox alive, for the bus, which outlives nodes.
    pub(crate) fn downgrade(&self) -> WeakInbox {
        WeakInbox(Rc::downgrade(&self.0))
    }

    /// Records that the instance failed, so the command states it reported before no longer
    /// hold (ADR 0078).
    pub(crate) fn mark_failed(&self) {
        let mut results = self.0.borrow_mut();
        results.failures = results.failures.saturating_add(1);
    }

    /// How many times the instance failed, as [`mark_failed`](Self::mark_failed) counted.
    pub(crate) fn failures(&self) -> u64 {
        self.0.borrow().failures
    }

    /// Keeps `state` as how the node's connection stands, until it reports again.
    pub(crate) fn report_connection(&self, state: ConnectionState) {
        self.0.borrow_mut().connection = Some(state);
    }

    /// How the node's connection stands, as it last reported it.
    pub(crate) fn connection(&self) -> Option<ConnectionState> {
        self.0.borrow().connection
    }

    /// Whether connection `id` may take a send now.
    pub(crate) fn stream_state(&self, id: u64) -> StreamState {
        match self.0.borrow().streams.get(&id) {
            None | Some(Stream { ended: true, .. }) => StreamState::Ended,
            Some(Stream {
                node_saw_opened: false,
                ..
            }) => StreamState::Opening,
            Some(Stream {
                node_saw_opened: true,
                ..
            }) => StreamState::Open,
        }
    }

    /// Whether call `id` still takes what is sent to it: requests for a serve call, invocations
    /// for a handle-commands call, or sets for a quoted entries call. Its stream is there and
    /// hasn't ended.
    pub(crate) fn is_serving(&self, id: u64) -> bool {
        self.0
            .borrow()
            .streams
            .get(&id)
            .is_some_and(|stream| !stream.ended)
    }

    /// Whether the inbox still holds anything of connection `id`: an open stream, or events
    /// the node hasn't taken.
    pub(crate) fn knows_stream(&self, id: u64) -> bool {
        self.0.borrow().streams.contains_key(&id)
    }

    /// Ends connection `id`'s stream and throws away the events that wait for the node.
    /// Returns whether the stream was still open, so its socket needs closing.
    pub(crate) fn end_stream(&self, id: u64) -> bool {
        let mut results = self.0.borrow_mut();
        results.arrived.retain(|result| result.id != id);
        results.hidden.remove(&id);
        results
            .streams
            .remove(&id)
            .is_some_and(|stream| !stream.ended)
    }
}

/// Resets unread counters and drops ended streams as the node drains its inbox.
fn reset_streams_for_take(results: &mut Results) {
    results.streams.retain(|_, stream| !stream.ended);
    for stream in results.streams.values_mut() {
        stream.unread_events = 0;
        stream.unread_bytes = 0;
        stream.node_saw_opened = stream.opened;
    }
}

/// Replaces each of `hidden` in a failure's message with `<secret>`.
fn hide_in<T>(outcome: &mut Result<T, HostError>, hidden: &[String]) {
    if let Err(error) = outcome {
        for value in hidden {
            error.message = error.message.replace(value.as_str(), "<secret>");
        }
    }
}

/// How many more unread events, and bytes of messages, the node may hold over all its streams
/// but those of what the app sends, which have their own.
fn unread_budget(streams: &BTreeMap<u64, Stream>) -> (usize, usize) {
    let shared = streams
        .values()
        .filter(|stream| stream.budget == Budget::Shared);
    let (events, bytes) = shared.fold((0, 0), |(events, bytes), stream| {
        (events + stream.unread_events, bytes + stream.unread_bytes)
    });
    (
        MAX_UNREAD_SOCKET_EVENTS.saturating_sub(events),
        MAX_UNREAD_SOCKET_BYTES.saturating_sub(bytes),
    )
}

/// Checks that `event` comes in order: Opened once and first, then messages. Marks the
/// stream opened.
fn check_order(stream: &mut Stream, event: &SocketEvent) -> Result<(), HostError> {
    let out_of_order = |message: &str| {
        Err(HostError {
            kind: ErrorKind::Failed,
            message: message.into(),
        })
    };
    match event {
        SocketEvent::Opened { .. } if stream.opened => {
            out_of_order("the app opened the connection twice")
        }
        SocketEvent::Opened { .. } => {
            stream.opened = true;
            Ok(())
        }
        SocketEvent::Text(_) | SocketEvent::Binary(_) | SocketEvent::ServerEvent { .. }
            if !stream.opened =>
        {
            out_of_order("the app reported a message before the connection opened")
        }
        SocketEvent::Text(_)
        | SocketEvent::Binary(_)
        | SocketEvent::ServerEvent { .. }
        | SocketEvent::Closed { .. } => Ok(()),
    }
}

/// Counts an event or message of `bytes` as unread, or says why the stream fails: the node,
/// with `budget` events and bytes left, has fallen behind.
fn count_unread(
    stream: &mut Stream,
    (events_left, bytes_left): (usize, usize),
    bytes: usize,
) -> Result<(), HostError> {
    if events_left == 0 || bytes > bytes_left {
        return Err(HostError {
            kind: ErrorKind::TooLarge,
            message: "the plugin fell behind: its unread messages passed the host's limit".into(),
        });
    }
    stream.unread_events += 1;
    stream.unread_bytes += bytes;
    Ok(())
}

fn encode_event(event: &SocketEvent) -> Result<Vec<u8>, HostError> {
    event.encode().map_err(|_too_large| HostError {
        kind: ErrorKind::TooLarge,
        message: "the message is longer than 4 GiB".into(),
    })
}

/// The licence rules of what a node has read, while its plugin updates (ADR 0016).
///
/// A [`PluginNode`](crate::PluginNode) sets it to the update's
/// [`Context::read_licence`](achart_core::Context::read_licence) for as long as the plugin
/// handles the Update request, and clears it after. It stays empty during an update whose
/// context doesn't know the rules. During Init it allows everything, since the plugin has read
/// nothing yet. The graph is busy during the update, so this is how a host call made then,
/// such as an HTTP request (ADR 0022) or a sink's write (#152), learns what the plugin may do
/// with the rows it holds.
#[derive(Clone, Debug, Default)]
pub(crate) struct ReadLicence(Rc<Cell<Option<Licence>>>);

impl ReadLicence {
    /// The rules for the Init or Update running now. `None` outside them, or during an update
    /// whose context doesn't know them, so a check should refuse on `None`.
    pub(crate) fn get(&self) -> Option<Licence> {
        self.0.get()
    }

    pub(crate) fn set(&self, licence: Option<Licence>) {
        self.0.set(licence);
    }
}

/// Restores [`NodeLink`]'s step time on drop, so a trap, error or early return never leaves a
/// step's time on later calls.
pub(crate) struct StepGuard<'a> {
    slot: &'a Cell<Option<Timestamp>>,
    previous: Option<Timestamp>,
}

impl Drop for StepGuard<'_> {
    fn drop(&mut self) {
        self.slot.set(self.previous);
    }
}
