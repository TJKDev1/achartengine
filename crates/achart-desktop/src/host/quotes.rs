//! The quotes of the entries the app shows, from an instance of each source outside the graph
//! (ADR 0102).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use achart_abi::ConnectionState;
use achart_abi::services::VersionRange;
use achart_core::{NodeError, Timestamp};
use achart_host::quotes::{MAX_ENTRIES, QuoteAnswer, SERVICE, valid_entry_id};
use achart_host::{
    Grants, HostServices, Limits, LogLevel, NetBackend, PluginQuotes, Quoted, Runtime, StopSlot,
    StorageBackend,
};
use achart_host_wasmtime::WasmtimePlugin;

use super::factory::node_error;
use super::{FUEL_PER_REQUEST, Host, Loaded, MEMORY_BYTES, YourDefaults, note_start};
use crate::DesktopError;
use crate::net::Network;
use crate::storage::FileStorage;

/// The versions of `source.quotes` the host takes.
const RANGE: &str = "^0.1";

const SECOND: i64 = 1_000_000_000;

/// How long an instance goes without an update when nothing waits for it, so it can time its
/// own reconnect.
const UPDATE_EVERY: i64 = SECOND;

/// The longest wait before a failed instance starts again. An instance that ran this long
/// before it failed starts over with a wait of a second.
const LONGEST_WAIT: i64 = 60 * SECOND;

/// The most bytes of an error the host keeps or passes on that may hold a plugin's own text.
const MAX_ERROR_BYTES: usize = 1024;

/// `text` cut to [`MAX_ERROR_BYTES`].
pub(crate) fn cut_error(mut text: String) -> String {
    text.truncate(text.floor_char_boundary(MAX_ERROR_BYTES));
    // Or the string would keep the room of the whole error.
    text.shrink_to_fit();
    text
}

/// An entry of a source's catalog, for [`Host::set_quoted_entries`] and [`Host::quote`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EntryRef<'a> {
    /// The source plugin's id.
    pub plugin: &'a str,
    /// The entry's id in the source's catalog
    /// ([`Entry::id`](achart_host::catalog::Entry::id)).
    pub id: &'a str,
}

/// What [`Host::quote`] knows about an entry.
#[derive(Clone, Debug, PartialEq)]
pub enum QuoteState {
    /// The source isn't loaded or gives no quotes, so a row shows a dash.
    Unsupported,
    /// No answer yet: the source hasn't given one, waits to start again, or wasn't asked.
    Waiting,
    /// The entry is past the first [`MAX_ENTRIES`] of its source on show, so the source wasn't
    /// asked.
    PastLimit,
    /// The source's latest answer, with the licence of its data.
    Answered(Quoted),
}

/// How a source's quotes stand, from [`Host::quotes_status`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuotesStatus {
    /// The plugin isn't loaded, or gives no quotes in a version the host takes.
    Unsupported,
    /// The plugin gives quotes, and none runs: no entry of it is on show, or the next step
    /// starts it.
    Idle,
    /// It runs. The state is its connection's, as it last reported it, or `None` if it
    /// reported none.
    Running(Option<ConnectionState>),
    /// It failed, and starts again in the first step at or after `retry_at`, or once its
    /// settings, module or grants change.
    Failed {
        /// Why, such as a trap or settings that don't resolve. At most 1 KiB.
        error: NodeError,
        /// When it starts again, in the steps' time.
        retry_at: Timestamp,
    },
}

/// A source's quotes instance on wasmtime.
type Instance = PluginQuotes<WasmtimePlugin<HostServices>>;

/// The entries on show and the instances that quote them.
#[derive(Default)]
pub(super) struct Quotes {
    /// The entries the app shows, by plugin id. No source here is without entries.
    wanted: BTreeMap<String, Wanted>,
    sources: BTreeMap<String, Source>,
    /// Whether what the app reads changed since it last asked.
    changed: bool,
}

/// The entries of one source on show.
#[derive(Debug, Default, PartialEq, Eq)]
struct Wanted {
    /// Those to ask for, at most [`MAX_ENTRIES`].
    ids: BTreeSet<String>,
    past_limit: BTreeSet<String>,
}

/// A source with entries on show.
struct Source {
    /// The settings it runs with, or failed with. `None` if they didn't resolve.
    settings: Option<Vec<u8>>,
    /// The failures in a row, which the next wait grows with.
    failures: u32,
    state: SourceState,
}

enum SourceState {
    Running(Box<Running>),
    Failed {
        error: NodeError,
        retry_at: Timestamp,
    },
}

struct Running {
    instance: Instance,
    /// The set it was given last. Empty before the first.
    asked: BTreeSet<String>,
    started_at: Timestamp,
    updated_at: Timestamp,
}

impl Host {
    /// Sets the entries to quote: every entry the app shows, in all its windows (ADR 0102). Each
    /// call replaces the set of the call before. Call it in each
    /// [`before_step`](crate::MultiWindowApp::before_step), and with no entries once the last
    /// list closes, or the last set keeps running. An entry given twice is asked for once.
    ///
    /// [`step`](Self::step) runs an instance of each source that has entries here and stops the
    /// others, so a source hears only of entries on show. It asks each source for the first
    /// [`MAX_ENTRIES`] of its entries in the order given, and [`quote`](Self::quote) says which
    /// are past that. Nothing here reaches the graph, the journal, the undo history or the
    /// workspace.
    pub fn set_quoted_entries<'a>(&mut self, entries: impl IntoIterator<Item = EntryRef<'a>>) {
        let mut wanted: BTreeMap<String, Wanted> = BTreeMap::new();
        for EntryRef { plugin, id } in entries {
            if !wanted.contains_key(plugin) {
                wanted.insert(plugin.to_owned(), Wanted::default());
            }
            if let Some(source) = wanted.get_mut(plugin) {
                source.add(id);
            }
        }
        // A source whose every id is one no entry can have has nothing to ask for.
        wanted.retain(|_, source| !source.ids.is_empty());
        if wanted != self.quotes.wanted {
            self.quotes.wanted = wanted;
            self.quotes.changed = true;
        }
    }

    /// What is known about `entry`: its latest quote or why there is none.
    ///
    /// A lost connection leaves the quotes as they were, so check
    /// [`quotes_status`](Self::quotes_status) before showing one as live. A failure drops them,
    /// and the entry is [`Waiting`](QuoteState::Waiting).
    ///
    /// An id that no catalog entry can have, empty or over 128 bytes, is
    /// [`Unknown`](QuoteAnswer::Unknown) without asking the source.
    #[must_use]
    pub fn quote(&self, entry: EntryRef<'_>) -> QuoteState {
        let EntryRef { plugin, id } = entry;
        if !self.gives_quotes(plugin) {
            return QuoteState::Unsupported;
        }
        if !valid_entry_id(id) {
            return QuoteState::Answered(Quoted {
                answer: QuoteAnswer::Unknown,
                licence: achart_core::Licence::default(),
            });
        }
        let past_limit = self
            .quotes
            .wanted
            .get(plugin)
            .is_some_and(|wanted| wanted.past_limit.contains(id));
        if past_limit {
            return QuoteState::PastLimit;
        }
        self.quotes
            .sources
            .get(plugin)
            .and_then(|source| source.running())
            .and_then(|running| running.instance.quoted(id))
            .map_or(QuoteState::Waiting, QuoteState::Answered)
    }

    /// How the quotes of the source `plugin` stand. Its prices are out of date while this is
    /// [`Running`](QuotesStatus::Running) with a state other than
    /// [`Connected`](ConnectionState::Connected).
    #[must_use]
    pub fn quotes_status(&self, plugin: &str) -> QuotesStatus {
        if !self.gives_quotes(plugin) {
            return QuotesStatus::Unsupported;
        }
        self.quotes
            .sources
            .get(plugin)
            .map_or(QuotesStatus::Idle, Source::status)
    }

    /// Whether anything [`quote`](Self::quote) or [`quotes_status`](Self::quotes_status) gives
    /// changed since the last call, so the app should draw again. The app calls it in
    /// [`delivered`](crate::MultiWindowApp::delivered), which runs after every step, and returns
    /// `true` from there if this does.
    pub fn take_quotes_changed(&mut self) -> bool {
        std::mem::take(&mut self.quotes.changed)
    }

    /// Runs the sources' quotes for a step at `now`: starts and stops instances for the entries
    /// on show, gives each a set that changed, and updates those with something to do.
    pub(super) fn step_quotes(&mut self, now: Timestamp) {
        let mut sources = std::mem::take(&mut self.quotes.sources);
        let had_sources = sources.len();
        sources.retain(|plugin, _| {
            self.quotes.wanted.contains_key(plugin) && self.gives_quotes(plugin)
        });
        let mut changed = sources.len() != had_sources;
        let wanted = std::mem::take(&mut self.quotes.wanted);
        for (plugin, wanted) in &wanted {
            if !self.gives_quotes(plugin) {
                continue;
            }
            let source = sources.remove(plugin);
            let before = source.as_ref().map(Source::status);
            let stepped = self.step_source(plugin, &wanted.ids, source, now);
            // Taken even when the status changed too, or the next step would report it again.
            let answered = stepped.take_changed();
            changed |= answered || before != Some(stepped.status());
            sources.insert(plugin.clone(), stepped);
        }
        self.quotes.wanted = wanted;
        self.quotes.sources = sources;
        self.quotes.changed |= changed;
    }

    /// Stops the quotes instance of `plugin`, closing its connections, and forgets its failures.
    /// The next step starts one if the plugin is still loaded and has entries on show.
    pub(super) fn stop_quotes(&mut self, plugin: &str) {
        if self.quotes.sources.remove(plugin).is_some() || self.quotes.wanted.contains_key(plugin) {
            self.quotes.changed = true;
        }
    }

    /// Runs one source for a step: `source` as the step before left it, or `None` for one with
    /// no instance yet.
    fn step_source(
        &mut self,
        plugin: &str,
        ids: &BTreeSet<String>,
        source: Option<Source>,
        now: Timestamp,
    ) -> Source {
        let settings = self.quotes_settings(plugin).map_err(node_error);
        let had_source = source.is_some();
        // With other settings the source starts afresh, even one that waits after a failure,
        // since they may be what fixes it.
        let kept = source.filter(|source| source.settings.as_ref() == settings.as_ref().ok());
        // Dropping the source drops its answers. Its status can be the same before and after, so
        // `step_quotes` wouldn't notice: mark the change here.
        self.quotes.changed |= had_source && kept.is_none();
        let (failures, running) = match kept {
            Some(source) if source.waits_at(now) => return source,
            Some(source) => (source.failures, source.into_running()),
            None => (0, None),
        };
        let started_at = running.as_ref().map_or(now, |running| running.started_at);
        let stepped = match (running, &settings) {
            (Some(running), _) => Ok(running),
            (None, Ok(settings)) => self.start_source(plugin, settings, now),
            (None, Err(error)) => Err(error.clone()),
        }
        .and_then(|running| running.stepped(ids, now));
        let (failures, state) = match stepped {
            Ok(running) => (failures, SourceState::Running(running)),
            Err(error) => {
                let ran_long = now.0.saturating_sub(started_at.0) >= LONGEST_WAIT;
                let failures = if ran_long {
                    1
                } else {
                    failures.saturating_add(1)
                };
                (failures, self.log_failure(plugin, error, failures, now))
            }
        };
        Source {
            settings: settings.ok(),
            failures,
            state,
        }
    }

    /// Starts an instance of the source `plugin` with `settings`, which has no set yet.
    fn start_source(
        &mut self,
        plugin: &str,
        settings: &[u8],
        now: Timestamp,
    ) -> Result<Box<Running>, NodeError> {
        Ok(Box::new(Running {
            instance: self.start_quotes(plugin, settings).map_err(node_error)?,
            asked: BTreeSet::new(),
            started_at: now,
            updated_at: now,
        }))
    }

    /// Writes the `failures`th failure in a row of the source `plugin` to its log, and returns
    /// the state that waits after it.
    fn log_failure(
        &self,
        plugin: &str,
        mut error: NodeError,
        failures: u32,
        now: Timestamp,
    ) -> SourceState {
        // Every step until the retry reads it, so one of many megabytes would slow them all.
        error.message = cut_error(error.message);
        let wait = wait_after(failures);
        let logs = self.logs.written_by(plugin);
        // The error may be in the plugin's words, so it isn't part of the host's line.
        logs.write_plugin_text(LogLevel::Warn, &error.message);
        let seconds = wait / SECOND;
        logs.write(
            LogLevel::Warn,
            &format!("the quotes stopped, and start again in {seconds} s"),
        );
        SourceState::Failed {
            error,
            retry_at: Timestamp(now.0.saturating_add(wait)),
        }
    }

    /// Whether the loaded plugin `plugin` gives quotes in a version the host takes.
    fn gives_quotes(&self, plugin: &str) -> bool {
        self.plugins.get(plugin).is_some_and(provides_quotes)
    }

    /// The settings a quotes instance of `plugin` runs with: those of its catalog
    /// ([`open_catalog`](Self::open_catalog)), with your defaults from the preferences the host
    /// holds.
    fn quotes_settings(&self, plugin: &str) -> Result<Vec<u8>, DesktopError> {
        let schema = self
            .plugins
            .get(plugin)
            .and_then(|loaded| loaded.schema.as_ref());
        let saved = self
            .preferences
            .as_ref()
            .zip(schema)
            .map(|(preferences, schema)| preferences.your_defaults(plugin, schema));
        let settings = match &saved {
            Some(saved) => self.catalog_settings(plugin, saved.as_your_defaults()),
            None => self.catalog_settings(plugin, YourDefaults::none()),
        };
        Ok(settings?)
    }

    /// Starts the quotes instance of the loaded plugin `plugin` with `settings` and its grants
    /// now. It shares its catalog's store, where a source keeps the symbols it lists.
    fn start_quotes(&mut self, plugin: &str, settings: &[u8]) -> Result<Instance, DesktopError> {
        let loaded = self
            .plugins
            .get(plugin)
            .ok_or_else(|| DesktopError::UnknownPlugin(plugin.to_owned()))?;
        let id = &loaded.manifest.id;
        let storage: Rc<RefCell<dyn StorageBackend>> =
            Rc::<RefCell<FileStorage>>::clone(&self.catalog_storage);
        let network: Rc<RefCell<dyn NetBackend>> = Rc::<RefCell<Network>>::clone(&self.network);
        let services = HostServices::new(
            self.logs.written_by(id),
            Grants::new(&loaded.manifest, &loaded.approved),
        )
        .with_storage(id, storage)
        .with_net(id, network)
        .for_quotes();
        let link = services.link();
        let limits = Limits {
            fuel: FUEL_PER_REQUEST,
            memory_bytes: MEMORY_BYTES,
            deadline_ticks: None,
        };
        let record = link.stop_record().clone();
        let seed = self.catalog_seeds.next_u64();
        note_start(&record, StopSlot::Quotes, || {
            let instance = self.runtime.instantiate(&loaded.module, limits, services)?;
            Ok(PluginQuotes::open(
                instance,
                settings,
                FUEL_PER_REQUEST,
                seed,
                link,
            )?)
        })
    }
}

impl Wanted {
    /// Adds the entry `id`, unless it is here already or no entry can have the id.
    fn add(&mut self, id: &str) {
        if !valid_entry_id(id) || self.ids.contains(id) {
            return;
        }
        if self.ids.len() < MAX_ENTRIES {
            self.ids.insert(id.to_owned());
        } else {
            self.past_limit.insert(id.to_owned());
        }
    }
}

impl Running {
    /// Gives the instance the set `ids` if it changed, and updates it if it has something to
    /// do. A failure drops the instance.
    fn stepped(
        mut self: Box<Self>,
        ids: &BTreeSet<String>,
        now: Timestamp,
    ) -> Result<Box<Self>, NodeError> {
        if self.asked != *ids {
            self.instance.ask(ids)?;
            self.asked.clone_from(ids);
        }
        let idle_for = now.0.saturating_sub(self.updated_at.0);
        if self.instance.has_work() || idle_for >= UPDATE_EVERY {
            self.updated_at = now;
            self.instance.update(now).inspect_err(|_| {
                let record = self.instance.link().stop_record();
                record.keep(StopSlot::Quotes);
            })?;
        }
        Ok(self)
    }
}

impl Source {
    /// Whether it failed and doesn't start again at `now` yet.
    fn waits_at(&self, now: Timestamp) -> bool {
        match self.state {
            SourceState::Running(_) => false,
            SourceState::Failed { retry_at, .. } => now < retry_at,
        }
    }

    fn into_running(self) -> Option<Box<Running>> {
        match self.state {
            SourceState::Running(running) => Some(running),
            SourceState::Failed { .. } => None,
        }
    }

    fn running(&self) -> Option<&Running> {
        match &self.state {
            SourceState::Running(running) => Some(running),
            SourceState::Failed { .. } => None,
        }
    }

    fn status(&self) -> QuotesStatus {
        match &self.state {
            SourceState::Running(running) => QuotesStatus::Running(running.instance.connection()),
            SourceState::Failed { error, retry_at } => QuotesStatus::Failed {
                error: error.clone(),
                retry_at: *retry_at,
            },
        }
    }

    /// Whether an answer changed since the last call.
    fn take_changed(&self) -> bool {
        self.running()
            .is_some_and(|running| running.instance.take_changed())
    }
}

fn provides_quotes(loaded: &Loaded) -> bool {
    let Ok(range) = VersionRange::parse(RANGE) else {
        return false;
    };
    loaded
        .services
        .provided(SERVICE)
        .is_some_and(|version| range.contains(version))
}

/// How long a source waits after its `failures`th failure in a row: 1 second, then twice as
/// long each time, up to [`LONGEST_WAIT`].
fn wait_after(failures: u32) -> i64 {
    let doublings = failures.saturating_sub(1);
    2_i64
        .checked_pow(doublings)
        .and_then(|factor| factor.checked_mul(SECOND))
        .map_or(LONGEST_WAIT, |wait| wait.min(LONGEST_WAIT))
}

#[cfg(test)]
mod tests;
