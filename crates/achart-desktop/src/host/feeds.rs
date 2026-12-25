//! The price feeds of the shared account: sources that run beside every workspace, in a small graph
//! of the host's own (ADR 0107).
//!
//! The feeds share the loaded plugins, the network and the log with the workspace's nodes. They
//! have links, a store, claims and a bus of their own, since a node's id says which node it is only
//! within its graph. No edit of the workspace reaches a feed, no save or undo knows it, and nothing
//! can be wired to it.
//!
//! A feed goes through these states:
//!
//! | From | To | When |
//! |------|----|------|
//! | | Starting | [`Host::start_feed`] |
//! | Starting | Running | Its first update ended well |
//! | Starting | Unfit | It has started, and turns out to take inputs |
//! | Starting, Running | Waiting | It failed to start, or an update failed |
//! | Waiting | Starting | The wait is over ([`Failures`]) |
//! | any | Starting | Its plugin got a module or other grants, and can run it |
//! | any | Unfit | Its plugin is gone, or got a module that can't run it |
//!
//! Only [`Host::remove_feed`] ends a feed for good. Each start makes a new instance. While a feed
//! has none, a [`Vacant`] node keeps its place in the graph, so no stopped source stays behind and
//! the graph doesn't grow with each start.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use achart_abi::{ConnectionState, LogLevel, SettingsCodec as _};
use achart_core::{
    Change, ColumnSpec, ColumnType, Context, Dataset, Graph, Input, Node, NodeDescription,
    NodeError, NodeId, RunError, Schema, Timestamp,
};
use achart_host::manifest::Role;
use achart_host::{Bus, Dropped, Layer, StopSlot, WarningKind, check_settings_for, resolve_for};

use super::Host;
use super::factory::Linked;
use super::quotes::cut_error;
use super::restarts::{Failures, UPDATE_EVERY};
use crate::storage::FileStorage;

/// How soon the feeds step again for an answer that came during a step, such as what a source read
/// from its store. A source that stores something in each update gets an answer each time, so
/// without a wait the host would step without a pause.
const ANSWER_WAIT: Duration = Duration::from_millis(50);

/// The number of a price feed. The host uses each once, and it stays the same while the feed starts
/// again and again. It isn't a node's id, so nothing can take a feed for a node of the workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct FeedId(pub(super) u64);

/// The feeds and what they run in.
pub(super) struct Feeds {
    pub(super) graph: Graph,
    /// Each source's store, in a folder of the feeds' own.
    pub(super) storage: Rc<RefCell<FileStorage>>,
    /// One that no node of the workspace is on, so a feed gets no command and no message meant for
    /// them.
    pub(super) bus: Bus,
    by_id: BTreeMap<FeedId, Feed>,
    next: u64,
    /// The places in the graph that removed feeds left, for the next ones. A place of a removed
    /// node would stay empty for good.
    spare: Vec<NodeId>,
}

/// A price feed.
#[derive(Debug)]
pub(crate) struct Feed {
    plugin: String,
    settings: Vec<u8>,
    /// The settings version they are for.
    settings_version: u32,
    state: FeedState,
    /// Its place in the graph, once it has started. It keeps it as long as the feed exists.
    node: Option<NodeId>,
    /// What runs there, in the states Starting and Running only.
    instance: Option<Instance>,
    failures: Failures,
    starts: u64,
}

#[derive(Debug)]
struct Instance {
    linked: Linked,
    started_at: Timestamp,
    /// The step in which the host last had it update.
    updated_at: Timestamp,
}

impl Instance {
    /// When it updates next if nothing else happens. A source has no other way to notice that a
    /// wait of its own is over, such as the one before it connects again.
    const fn next_update(&self) -> Timestamp {
        Timestamp(self.updated_at.0.saturating_add(UPDATE_EVERY))
    }
}

/// How a feed stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FeedState {
    /// The next step starts it.
    Starting,
    /// It runs. A source that stands still because its connection is gone runs too.
    Running {
        /// How its source says that it is connected, and since which step. `None` if it has said
        /// nothing.
        connection: Option<(ConnectionState, Timestamp)>,
    },
    /// It failed, and has no connection. It starts again in the first step at or after `retry_at`.
    Waiting {
        /// Why. The text may be the plugin's, cut to 1 KiB.
        error: NodeError,
        /// When, in the steps' time.
        retry_at: Timestamp,
    },
    /// Its plugin can't run it as it is now. The feed keeps its settings, and starts once a module
    /// of the plugin is loaded that can.
    Unfit(FeedUnfit),
}

/// Why a source can't be a feed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FeedUnfit {
    /// The host has no store for feeds ([`Host::open_feeds`]).
    NotOpen,
    /// The plugin isn't loaded.
    NoPlugin,
    /// A developer tool loaded the plugin. A feed is the user's, and so are its settings and the
    /// prices that reach their account, so only the app's plugin runs it (ADR 0074).
    DeveloperTool,
    /// It is no source: its nodes aren't compute nodes, or the node takes inputs.
    NoSource,
    /// It needs this service of another plugin, and no plugin answers a feed.
    NeedsService(String),
    /// The plugin declares no settings, so it can't say which market it shows.
    NoSettings,
    /// The settings don't fit the plugin, for this reason.
    Settings(String),
}

impl fmt::Display for FeedUnfit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotOpen => f.write_str("the host has no store for price feeds"),
            Self::NoPlugin => f.write_str("its plugin isn't loaded"),
            Self::DeveloperTool => f.write_str("a developer tool loaded its plugin"),
            Self::NoSource => f.write_str("the plugin is no source"),
            Self::NeedsService(name) => {
                write!(f, "it needs the service {name}, which no feed can use")
            }
            Self::NoSettings => f.write_str(
                "the plugin declares no settings, so it can't say which market it shows",
            ),
            Self::Settings(why) => write!(f, "its settings don't fit: {why}"),
        }
    }
}

impl std::error::Error for FeedUnfit {}

impl Feed {
    pub(crate) const fn state(&self) -> &FeedState {
        &self.state
    }

    /// The settings it runs with, encoded, and the settings version they are for. A new version of
    /// the plugin may have changed them, so whoever saves the feed saves these.
    pub(crate) fn settings(&self) -> (&[u8], u32) {
        (&self.settings, self.settings_version)
    }

    /// Its node and what runs there, if an instance does.
    fn running(&self) -> Option<(NodeId, &Instance)> {
        self.node.zip(self.instance.as_ref())
    }

    /// How many instances of it have started. When this goes up, a new instance runs, whose rows
    /// have nothing to do with those of the one before.
    pub(crate) const fn starts(&self) -> u64 {
        self.starts
    }
}

impl Feeds {
    fn new(storage: FileStorage) -> Self {
        let mut graph = Graph::new();
        graph.set_undo_limit(0);
        graph.stop_recording();
        Self {
            graph,
            storage: Rc::new(RefCell::new(storage)),
            bus: Bus::new(),
            by_id: BTreeMap::new(),
            next: 0,
            spare: Vec::new(),
        }
    }

    /// Frees the names in the store whose feeds are gone, and answers the claims the others made.
    fn settle_claims(&mut self) {
        let running = self.by_id.values().filter_map(Feed::running);
        let nodes = running.map(|(node, instance)| (node, &instance.linked.link));
        self.storage.borrow_mut().settle_claims(nodes);
    }

    /// Takes the feed's instance out of the graph, if it has one, which closes its connections.
    fn close(&mut self, id: FeedId) -> Option<Instance> {
        let feed = self.by_id.get_mut(&id)?;
        let (node, instance) = feed.node.zip(feed.instance.take())?;
        // The node is there and a vacant one always builds, so this can't fail.
        let mut build = |_: &NodeDescription| {
            let vacant: Box<dyn Node> = Box::new(Vacant);
            Ok(vacant)
        };
        let _always = self.graph.replace(node, vacant(), &mut build);
        Some(instance)
    }

    /// The output of the feed's node that `is_it`, once its first update has sent it.
    fn output(&self, id: FeedId, is_it: impl Fn(&Schema) -> bool) -> Option<&Dataset> {
        let (node, _) = self.by_id.get(&id)?.running()?;
        let port = self.graph.outputs(node)?.iter().position(is_it)?;
        self.graph.output(node.output(port))
    }
}

impl Host {
    /// Lets feeds run, with their stores in `storage`. It must be a folder that no workspace has,
    /// since the feeds go on while another opens.
    pub(crate) fn open_feeds(&mut self, storage: FileStorage) {
        self.feeds = Some(Feeds::new(storage));
    }

    /// Starts a feed of the source `plugin`, in the next step.
    ///
    /// `settings` are resolved, so every setting has its value, and are for the settings version
    /// `version`. No layer of a workspace and none of your defaults reaches a feed, so the caller
    /// resolves them once and keeps them with their version. If the plugin has a newer version by
    /// now, it upgrades them. [`Feed::settings`] has them as they are then.
    ///
    /// A plugin that declares no settings can't be a feed, also with empty `settings`: it can't say
    /// which market it shows. If a later version had a setting for that, the feed would run on with
    /// its default.
    ///
    /// # Errors
    ///
    /// Why the plugin can't run it. No feed is made then, so the caller tries again once the plugin
    /// is loaded or has another module. That a source takes inputs shows only once it has started,
    /// so such a feed is [`FeedState::Unfit`] after the next step.
    pub(crate) fn start_feed(
        &mut self,
        plugin: &str,
        settings: Vec<u8>,
        version: u32,
    ) -> Result<FeedId, FeedUnfit> {
        let (settings, settings_version) = self.settings_for_feed(plugin, settings, version)?;
        self.offer_commands(plugin);
        let feeds = self.feeds.as_mut().ok_or(FeedUnfit::NotOpen)?;
        let id = FeedId(feeds.next);
        feeds.next += 1;
        let feed = Feed {
            plugin: plugin.to_owned(),
            settings,
            settings_version,
            state: FeedState::Starting,
            node: None,
            instance: None,
            failures: Failures::default(),
            starts: 0,
        };
        feeds.by_id.insert(id, feed);
        Ok(id)
    }

    /// Ends the feed for good, with its connections. Returns whether there was one.
    pub(crate) fn remove_feed(&mut self, id: FeedId) -> bool {
        let Some(feeds) = &mut self.feeds else {
            return false;
        };
        drop(feeds.close(id));
        self.logs
            .retain_stops(|_, slot| slot != StopSlot::Feed(id.0));
        let Some(feed) = feeds.by_id.remove(&id) else {
            return false;
        };
        // What it claimed must be free before another feed gets its place, or that one would have
        // it.
        feeds.settle_claims();
        feeds.spare.extend(feed.node);
        true
    }

    /// The feed `id`, until it is removed.
    pub(crate) fn feed(&self, id: FeedId) -> Option<&Feed> {
        self.feeds.as_ref()?.by_id.get(&id)
    }

    /// The bars of the feed `id`, as its source sent them: the first output with `open`, `high`,
    /// `low` and `close`, keyed by time. `None` while no instance runs, until the source has sent
    /// it, or if the source has no such output.
    ///
    /// They stay while the source is disconnected, so they may be old. They are current only while
    /// the state is [`FeedState::Running`] with [`ConnectionState::Connected`], and then only up to
    /// `complete_to` if [`feed_market`](Self::feed_market) has one. Without a connection the source
    /// doesn't say. The host can't tell a quiet market from a source that sends nothing.
    ///
    /// Each start makes a new instance, whose bars begin anew. So after a failure or a new version
    /// of the plugin there are few bars or none for a while, which says nothing about the market.
    /// [`Feed::starts`] tells a new instance from a quiet market.
    pub(crate) fn feed_bars(&self, id: FeedId) -> Option<&Dataset> {
        self.feeds
            .as_ref()?
            .output(id, |schema| schema.satisfies(&bars()).is_ok())
    }

    /// What the source of the feed `id` says of its market, in its output `market`. `None` while no
    /// instance runs, until the source has sent it, or if the source has no such output. A market
    /// without it can't be traded.
    ///
    /// It is the first output with every column of that schema, also those whose values may be
    /// missing. A list of a source's markets has `market`, `base` and `quote` too, but no
    /// `complete_to`.
    pub(crate) fn feed_market(&self, id: FeedId) -> Option<&Dataset> {
        self.feeds
            .as_ref()?
            .output(id, |schema| schema.satisfies(&market()).is_ok())
    }

    /// How long the feeds can wait after the latest step until they need another, or `None` if only
    /// a caller gives them something to do. News from the network wakes the host by itself.
    pub(crate) fn until_feeds(&self) -> Option<Duration> {
        let feeds = self.feeds.as_ref()?;
        if feeds.graph.feedback_waiting() {
            return Some(Duration::ZERO);
        }
        let until = |at: Timestamp| {
            let now = self.stepped_at.map_or(at.0, |now| now.0);
            Duration::from_nanos(u64::try_from(at.0.saturating_sub(now)).unwrap_or(0))
        };
        let waits = feeds.by_id.values().filter_map(|feed| match &feed.state {
            FeedState::Starting => Some(Duration::ZERO),
            FeedState::Running { .. } => {
                let instance = feed.instance.as_ref()?;
                let next = until(instance.next_update());
                let has_results = instance.linked.link.has_results();
                Some(if has_results {
                    next.min(ANSWER_WAIT)
                } else {
                    next
                })
            }
            FeedState::Waiting { retry_at, .. } => Some(until(*retry_at)),
            FeedState::Unfit(_) => None,
        });
        waits.min()
    }

    /// Starts the feeds that are due and steps the feeds' graph. A feed that fails is this module's
    /// matter, and no error of the step.
    pub(super) fn step_feeds(&mut self, now: Timestamp) {
        let Some(feeds) = &self.feeds else {
            return;
        };
        let due = feeds.by_id.iter().filter(|(_, feed)| feed.is_due(now));
        let due: Vec<FeedId> = due.map(|(&id, _)| id).collect();
        for id in due {
            self.start_instance(id, now);
        }
        let Some(feeds) = &mut self.feeds else {
            return;
        };
        feeds.settle_claims();
        for (plugin, note) in feeds.storage.borrow_mut().start_step() {
            self.logs.written_by(&plugin).write(LogLevel::Warn, &note);
        }
        for feed in feeds.by_id.values_mut() {
            let Some((node, instance)) = feed.node.zip(feed.instance.as_mut()) else {
                continue;
            };
            if instance.linked.link.has_results() || now >= instance.next_update() {
                instance.updated_at = now;
                feeds.graph.wake(node);
            }
        }
        let errors = feeds.graph.step(now).err().unwrap_or_default();
        feeds.settle_claims();
        // Nobody sends commands on the feeds' bus, so none can be unreached.
        let _unreached = feeds.bus.deliver();
        for error in errors {
            self.note_failed_update(error, now);
        }
        for feed in self
            .feeds
            .iter_mut()
            .flat_map(|feeds| feeds.by_id.values_mut())
        {
            feed.note_update(now);
        }
    }

    /// Tries each feed of `plugin` again, whatever its state, since the plugin got a module or
    /// other grants, or is gone. One that the plugin can't run now stops, so none goes on with the
    /// old module.
    pub(super) fn refit_feeds_of(&mut self, plugin: &str) {
        self.offer_commands(plugin);
        for id in self.feeds_of(plugin) {
            let Some(feed) = self.feed(id) else {
                continue;
            };
            let (settings, version) = (feed.settings.clone(), feed.settings_version);
            let fitted = self.settings_for_feed(plugin, settings, version);
            let Some(feeds) = &mut self.feeds else {
                return;
            };
            drop(feeds.close(id));
            let Some(feed) = feeds.by_id.get_mut(&id) else {
                continue;
            };
            self.logs
                .retain_stops(|_, slot| slot != StopSlot::Feed(id.0));
            match fitted {
                Ok((settings, settings_version)) => {
                    feed.settings = settings;
                    feed.settings_version = settings_version;
                    feed.failures = Failures::default();
                    feed.state = FeedState::Starting;
                }
                Err(unfit) => self.mark_unfit(id, unfit),
            }
        }
    }

    /// Puts the commands of `plugin` on the feeds' bus, or takes them off if it isn't loaded.
    /// Nobody can send one there, but the bus refuses what a source reports of a command it doesn't
    /// know.
    fn offer_commands(&self, plugin: &str) {
        let Some(feeds) = &self.feeds else {
            return;
        };
        match self.plugins.get(plugin) {
            Some(loaded) => feeds.bus.install_commands(plugin, loaded.commands.clone()),
            None => feeds.bus.remove_commands(plugin),
        }
    }

    fn feeds_of(&self, plugin: &str) -> Vec<FeedId> {
        let feeds = self.feeds.iter().flat_map(|feeds| &feeds.by_id);
        feeds
            .filter(|(_, feed)| feed.plugin == plugin)
            .map(|(&id, _)| id)
            .collect()
    }

    /// Checks that `plugin` as it is loaded now can run a feed with `settings` of settings version
    /// `version`, and returns the settings it takes for them, with the version they are for.
    ///
    /// A newer version of the plugin upgrades them by the steps of its schema (ADR 0062). A setting
    /// it adds gets its default. If it can't take over a value, that is an error, also if it has no
    /// such setting any more: the value may be the market, which would then be the default one.
    fn settings_for_feed(
        &self,
        plugin: &str,
        settings: Vec<u8>,
        version: u32,
    ) -> Result<(Vec<u8>, u32), FeedUnfit> {
        let loaded = self.plugins.get(plugin).ok_or(FeedUnfit::NoPlugin)?;
        if loaded.dev_stores.is_some() {
            return Err(FeedUnfit::DeveloperTool);
        }
        if loaded.role != Role::Compute {
            return Err(FeedUnfit::NoSource);
        }
        if let Some(needed) = loaded.services.needs.first() {
            return Err(FeedUnfit::NeedsService(needed.name.clone()));
        }
        let schema = loaded.schema.as_ref();
        let schema = schema.filter(|schema| schema.fields().next().is_some());
        let schema = schema.ok_or(FeedUnfit::NoSettings)?;
        let wants = schema.version;
        let other_version = || {
            let why = format!("they are for settings version {version}, and it has {wants}");
            FeedUnfit::Settings(why)
        };
        let unreadable = || FeedUnfit::Settings("they can't be read, or are too large".into());
        let settings = if version == wants {
            settings
        } else {
            let layer = Layer {
                name: "the feed's settings",
                version,
                values: &settings,
            };
            let upgraded = resolve_for(schema, &[layer], Some(plugin));
            if let Some(lost) = upgraded.warnings.first() {
                return Err(match &lost.kind {
                    WarningKind::TooLarge { .. } | WarningKind::Malformed(_) => unreadable(),
                    WarningKind::Newer(_) => other_version(),
                    WarningKind::Dropped(Dropped { field, .. })
                    | WarningKind::DoesNotFit { field, .. }
                    | WarningKind::Unknown { name: field } => FeedUnfit::Settings(format!(
                        "settings version {wants} can't take over `{field}`"
                    )),
                });
            }
            let encoded = upgraded.settings.encode();
            encoded.map_err(|error| FeedUnfit::Settings(error.to_string()))?
        };
        check_settings_for(schema, &settings, Some(plugin))
            .map_err(|error| FeedUnfit::Settings(error.message))?;
        Ok((settings, wants))
    }

    /// Starts an instance of the feed `id` at `now`.
    fn start_instance(&mut self, id: FeedId, now: Timestamp) {
        let Some(feeds) = &mut self.feeds else {
            return;
        };
        let Some(feed) = feeds.by_id.get_mut(&id) else {
            return;
        };
        feed.state = FeedState::Starting;
        feed.node = feed.node.or_else(|| feeds.spare.pop());
        let node = feed.node;
        let description = NodeDescription {
            kind: feed.plugin.clone(),
            settings: feed.settings.clone(),
            settings_version: feed.settings_version,
        };
        let built = self.build_feed(id, node, description);
        let Some(feeds) = &mut self.feeds else {
            return;
        };
        let (node, linked) = match built {
            Ok(built) => built,
            Err(error) => return self.fail_feed(id, error, now, now),
        };
        let is_source = feeds.graph.inputs(node).is_some_and(<[Schema]>::is_empty);
        if let Some(feed) = feeds.by_id.get_mut(&id) {
            feed.starts += 1;
            feed.node = Some(node);
            feed.instance = Some(Instance {
                linked,
                started_at: now,
                updated_at: now,
            });
        }
        if !is_source {
            drop(feeds.close(id));
            self.mark_unfit(id, FeedUnfit::NoSource);
        }
    }

    /// Notes that a feed's update failed with `error` in the step at `now`.
    fn note_failed_update(&mut self, error: RunError, now: Timestamp) {
        let Some(feeds) = &mut self.feeds else {
            return;
        };
        let failed = error.node();
        let mut running = feeds.by_id.iter();
        let has_node = |feed: &Feed| feed.running().is_some_and(|(node, _)| node == failed);
        let Some(id) = running.find_map(|(&id, feed)| has_node(feed).then_some(id)) else {
            return;
        };
        let Some(instance) = feeds.close(id) else {
            return;
        };
        // If the host stopped it, the feed has the reason until an instance runs in its place.
        let record = instance.linked.link.stop_record();
        record.keep(StopSlot::Feed(id.0));
        let error = match error {
            RunError::Node { error, .. } => error,
            // The others name the node, which says nothing outside the feeds' graph.
            RunError::WrongOutputCount { .. }
            | RunError::OutputMismatch { .. }
            | RunError::MissingReset { .. }
            | RunError::UnansweredReset { .. }
            | RunError::Edit { .. } => NodeError {
                message: "its rows don't fit the outputs it declared".into(),
            },
        };
        self.fail_feed(id, error, instance.started_at, now);
    }

    /// Lets the feed `id`, whose instance started at `started_at` and is gone, wait after `error`.
    fn fail_feed(
        &mut self,
        id: FeedId,
        mut error: NodeError,
        started_at: Timestamp,
        now: Timestamp,
    ) {
        let Some(feed) = self
            .feeds
            .as_mut()
            .and_then(|feeds| feeds.by_id.get_mut(&id))
        else {
            return;
        };
        error.message = cut_error(error.message);
        let wait = feed.failures.count(started_at, now);
        let logs = self.logs.written_by(&feed.plugin);
        logs.name_feed(id.0);
        // The error may be in the plugin's words, so it isn't part of the host's line.
        logs.write_plugin_text(LogLevel::Warn, &error.message);
        let seconds = wait.seconds;
        let line = format!("the price feed stopped, and starts again in {seconds} s");
        logs.write(LogLevel::Warn, &line);
        feed.state = FeedState::Waiting {
            error,
            retry_at: wait.retry_at,
        };
    }

    /// Notes that the plugin of the feed `id`, whose instance is gone, can't run it. It doesn't
    /// start until the plugin can.
    fn mark_unfit(&mut self, id: FeedId, unfit: FeedUnfit) {
        let Some(feed) = self
            .feeds
            .as_mut()
            .and_then(|feeds| feeds.by_id.get_mut(&id))
        else {
            return;
        };
        let logs = self.logs.written_by(&feed.plugin);
        logs.name_feed(id.0);
        // What the plugin calls a service or a setting stays out of the host's line.
        logs.write(
            LogLevel::Warn,
            "the price feed stopped, since the plugin can't run it",
        );
        logs.write_plugin_text(LogLevel::Warn, &cut_error(unfit.to_string()));
        feed.state = FeedState::Unfit(unfit);
    }
}

impl Feed {
    /// Whether the step at `now` starts an instance.
    fn is_due(&self, now: Timestamp) -> bool {
        match &self.state {
            FeedState::Starting => true,
            FeedState::Waiting { retry_at, .. } => now >= *retry_at,
            FeedState::Running { .. } | FeedState::Unfit(_) => false,
        }
    }

    /// Notes that the step at `now` went well for the feed's instance, if it has one.
    fn note_update(&mut self, now: Timestamp) {
        let Some(instance) = &self.instance else {
            return;
        };
        let before = match &self.state {
            FeedState::Running { connection } => *connection,
            FeedState::Starting | FeedState::Waiting { .. } | FeedState::Unfit(_) => None,
        };
        let says = instance.linked.link.connection();
        let is_as_before = before.map(|(state, _)| state) == says;
        let connection = if is_as_before {
            before
        } else {
            says.map(|state| (state, now))
        };
        self.state = FeedState::Running { connection };
    }
}

/// The node in the place of a feed that has no instance. It does nothing.
#[derive(Debug)]
struct Vacant;

/// What the feeds' graph has as the description of a [`Vacant`] node.
fn vacant() -> NodeDescription {
    NodeDescription {
        kind: "vacant".into(),
        settings: Vec::new(),
        settings_version: 1,
    }
}

impl Node for Vacant {
    fn inputs(&self) -> Vec<Schema> {
        vec![]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![])
    }
}

/// What a source's bars have to have.
fn bars() -> Schema {
    let prices = ["open", "high", "low", "close"];
    Schema {
        columns: prices
            .map(|name| ColumnSpec::new(name, ColumnType::F64))
            .into(),
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

/// The schema of a source's output `market` (ADR 0107): `achart_trading::market_schema` again,
/// since no part of the host depends on that crate. A test checks that the two agree.
fn market() -> Schema {
    use ColumnType::{F64, I64, Str};
    let columns = [
        ("time", ColumnType::Timestamp),
        ("market", Str),
        ("base", Str),
        ("quote", Str),
        ("size_step", F64),
        ("price_step", F64),
        ("min_size", F64),
        ("min_value", F64),
        ("exits", I64),
        ("complete_to", ColumnType::Timestamp),
    ];
    Schema {
        columns: columns
            .map(|(name, kind)| ColumnSpec::new(name, kind))
            .into(),
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

#[cfg(test)]
mod tests;
