//! The palette's calls to its providers and Ask, with their budgets and the user's consent
//! (ADR 0075).
//!
//! [`PaletteProviders`] starts a palette instance of every plugin that serves `palette.search`
//! or `palette.ask` when the palette opens, and stops them when it closes.
//!
//! It sends each provider the text ADR 0075's table allows, and decides from the manifest
//! whether a provider has network. A provider with no network gets the query once it stays
//! unchanged for a moment. A provider with network gets nothing until the user turns on its
//! "search as you type" or picks its `"Search <name>"` row.
//!
//! An Ask provider gets the question only when the user asks, with the context that
//! provider's sharing allows.
//!
//! Budgets run on the time the app passes in, the step time it gives
//! [`Host::step_palette_providers`]. A search answer later than 1.5 seconds is dropped. An Ask
//! with no answer after 20 seconds shows that there's none.
//!
//! What the user picked for each provider, its "search as you type" and what Ask shares, are
//! app settings in [`PALETTE_PROVIDERS`], a schema no screen shows.

use std::collections::{BTreeMap, BTreeSet};

use achart_core::{Dataset, Licence, Timestamp};
use achart_host::Reply;
use achart_host::palette::{
    ASK_SERVICE, AskAnswer, AskRequest, MAX_QUERY_BYTES, MAX_SEARCH_ROWS, Problem,
    Row as ProviderRow, SEARCH_SERVICE, Scope, SearchAnswer, SearchRequest,
};
use achart_host::settings_schema::{
    SettingsSchema, StaticField, StaticGroup, StaticSettingsSchema, ToSchema as _,
};
use achart_palette::{
    ASK_BUDGET_NANOS, AskProvider, AskSharing, ChartSnapshot, Palette, PaletteAction,
    PaletteEffect, ProviderStatus, SEARCH_BUDGET_NANOS, SearchProvider, SearchRoute, Sources,
    build_ask_request, route_search_provider, truncate_utf8,
};

use super::PlanSources;
use crate::trust::describe;
use crate::{DesktopError, Host, PaletteProvider, Preferences, PreferencesError, SavedDefaults};

#[cfg(test)]
mod tests;

/// How long the query must stay unchanged before it goes to the providers that search as the
/// user types: 150 ms, so a word typed at speed is one request rather than one per key.
pub const SEARCH_DEBOUNCE_NANOS: i64 = 150_000_000;

/// The app setting listing, by plugin id and separated by spaces, the providers with network
/// whose "search as you type" the user turned on. Off for every other.
pub const SEARCH_AS_YOU_TYPE_SETTING: &str = "palette.search_as_you_type";

/// The app setting listing the Ask providers that get the question only.
pub const ASK_QUESTION_ONLY_SETTING: &str = "palette.ask_question_only";

/// The app setting listing the Ask providers that get the chart and its prices. Every Ask
/// provider in neither list gets the chart, the default.
pub const ASK_CHART_AND_PRICES_SETTING: &str = "palette.ask_chart_and_prices";

const PROVIDER_FIELDS: [StaticField; 3] = [
    StaticField::text(SEARCH_AS_YOU_TYPE_SETTING, "Search as you type", ""),
    StaticField::text(
        ASK_QUESTION_ONLY_SETTING,
        "Ask shares the question only",
        "",
    ),
    StaticField::text(
        ASK_CHART_AND_PRICES_SETTING,
        "Ask shares chart and prices",
        "",
    ),
];

const PROVIDER_GROUPS: [StaticGroup; 1] =
    [StaticGroup::inputs("Palette providers", &PROVIDER_FIELDS)];

/// The palette's choices for each provider, app settings in a schema no screen shows
/// (ADR 0075, DESIGN §4.7). [`PaletteProviders`] reads and writes them through
/// [`Preferences`].
pub const PALETTE_PROVIDERS: StaticSettingsSchema = StaticSettingsSchema::new(&PROVIDER_GROUPS);

/// The most answers the palette keeps while it is open. It forgets them all when it holds
/// this many, which a session of a few hundred pauses in typing reaches.
const MAX_CACHED_ANSWERS: usize = 256;

/// What the user picked for each provider, as [`PALETTE_PROVIDERS`] holds it. The default is
/// what an empty file holds: every list empty.
#[derive(Default)]
struct Choices {
    as_you_type: BTreeSet<String>,
    question_only: BTreeSet<String>,
    with_prices: BTreeSet<String>,
}

impl Choices {
    fn read(preferences: &Preferences) -> Self {
        let settings = preferences.app(&PALETTE_PROVIDERS.to_schema());
        let listed = |setting: &str| -> BTreeSet<String> {
            settings
                .str(setting)
                .unwrap_or_default()
                .split_ascii_whitespace()
                .map(str::to_owned)
                .collect()
        };
        Self {
            as_you_type: listed(SEARCH_AS_YOU_TYPE_SETTING),
            question_only: listed(ASK_QUESTION_ONLY_SETTING),
            with_prices: listed(ASK_CHART_AND_PRICES_SETTING),
        }
    }

    fn sharing(&self, plugin: &str) -> AskSharing {
        if self.question_only.contains(plugin) {
            AskSharing::QuestionOnly
        } else if self.with_prices.contains(plugin) {
            AskSharing::ChartAndPrices
        } else {
            AskSharing::Chart
        }
    }
}

/// A search request a provider holds, and when the palette stops waiting for it.
#[derive(Debug)]
struct Searching {
    reply: Reply,
    key: CacheKey,
    request: SearchRequest,
    deadline: Timestamp,
}

/// The question an Ask provider holds, and when the palette stops waiting for it.
#[derive(Debug)]
struct Asking {
    plugin: String,
    /// Where the answer will wait, or `None` if the question couldn't be sent.
    reply: Option<Reply>,
    deadline: Timestamp,
}

/// A provider, the scope's code and the query it answered.
type CacheKey = (String, Option<u8>, String);

/// What [`PaletteProviders::apply`] acts with.
#[derive(Debug)]
pub struct ProvidersContext<'a> {
    /// The host that runs the providers' instances, whose preferences hold the user's choices
    /// for each provider.
    pub host: &'a mut Host,
    /// The chart the palette opened over, whose context a question may carry.
    pub chart: Option<&'a ChartSnapshot>,
    /// The step time, which the budgets count from.
    pub now: Timestamp,
}

/// What [`PaletteProviders::tick`] changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProvidersTick {
    /// Whether a provider's rows or problem changed, so the app rebuilds the palette's rows
    /// with [`Palette::refresh`].
    pub refresh: bool,
    /// Whether the Ask card changed, so the window draws again.
    pub redraw: bool,
}

/// The palette's providers while it is open: their instances, what each was sent, and its
/// answers (ADR 0075).
#[derive(Debug, Default)]
pub struct PaletteProviders {
    search: Vec<SearchProvider>,
    ask: Vec<AskProvider>,
    /// The query and scope the palette shows, which the providers' rows answer.
    scope: Option<Scope>,
    query: String,
    /// When the query goes to the providers that search as the user types, if it hasn't yet.
    send_at: Option<Timestamp>,
    searching: BTreeMap<String, Searching>,
    asking: Option<Asking>,
    /// Each provider's rows for a query, kept until the palette closes.
    cache: BTreeMap<CacheKey, Vec<ProviderRow>>,
}

impl PaletteProviders {
    /// No providers, as before the palette first opens.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a palette instance of every provider loaded in `host`, as the palette opens, with
    /// your defaults from the host's preferences and the user's choices in [`PALETTE_PROVIDERS`].
    /// Returns the providers that didn't start, which show no rows until the palette opens
    /// again.
    pub fn open(&mut self, host: &mut Host) -> Vec<(String, DesktopError)> {
        self.close(host);
        let choices = host.preferences().map(Choices::read).unwrap_or_default();
        let mut failed = Vec::new();
        for provider in host.palette_providers() {
            let defaults = your_defaults(host, &provider.plugin_id);
            match host.open_palette_provider(&provider.plugin_id, defaults.as_your_defaults()) {
                Ok(()) => self.add(provider, &choices),
                Err(error) => failed.push((provider.plugin_id, error)),
            }
        }
        failed
    }

    /// Lists `provider`, whose instance runs, with what the user picked for it.
    fn add(&mut self, provider: PaletteProvider, choices: &Choices) {
        if provider.search {
            self.search.push(SearchProvider {
                plugin_id: provider.plugin_id.clone(),
                name: provider.name.clone(),
                manifest: provider.manifest.clone(),
                bundled: false,
                installed_at: Timestamp(0),
                commands: provider.commands.clone(),
                search_as_you_type: choices.as_you_type.contains(&provider.plugin_id),
                status: ProviderStatus::Idle,
                refused: None,
            });
        }
        if provider.ask {
            self.ask.push(AskProvider {
                sharing: choices.sharing(&provider.plugin_id),
                plugin_id: provider.plugin_id,
                name: provider.name,
                manifest: provider.manifest,
                bundled: false,
                installed_at: Timestamp(0),
            });
        }
    }

    /// Stops every palette instance, as the palette closes. The requests they hold fail, and
    /// what they answered is forgotten.
    pub fn close(&mut self, host: &mut Host) {
        host.close_palette_providers();
        *self = Self::default();
    }

    /// The `palette.search` providers with their rows, for [`Sources::search_providers`]. The
    /// app sets whether each is bundled and when it was installed, as for commands.
    pub fn search_providers_mut(&mut self) -> &mut [SearchProvider] {
        &mut self.search
    }

    /// The `palette.ask` providers, for [`Sources::ask_providers`].
    pub fn ask_providers_mut(&mut self) -> &mut [AskProvider] {
        &mut self.ask
    }

    /// `sources` with these providers in it.
    #[must_use]
    pub fn sources<'a>(&'a self, sources: Sources<'a>) -> Sources<'a> {
        Sources {
            search_providers: &self.search,
            ask_providers: &self.ask,
            ..sources
        }
    }

    /// Acts on `effect` from the palette: a changed query, a picked `"Search <name>"` or Retry
    /// row, a question, the `"Sent to <name>"` marker's Turn off, or the palette closing.
    /// Returns whether it was one of those, so the app handles the rest.
    ///
    /// # Errors
    ///
    /// What [`Preferences::set_app_value`] reports when Turn off can't be saved. The provider
    /// stops getting text all the same.
    pub fn apply(
        &mut self,
        effect: &PaletteEffect,
        context: ProvidersContext<'_>,
    ) -> Result<bool, PreferencesError> {
        let ProvidersContext { host, chart, now } = context;
        match effect {
            PaletteEffect::QueryChanged { scope, query } => {
                self.query_changed(*scope, query, now);
            }
            PaletteEffect::Activate(PaletteAction::SearchProviderOnce {
                plugin,
                query,
                scope,
            }) => {
                let _sent = self.send_search(host, plugin, search_request(*scope, query), now);
            }
            PaletteEffect::Activate(PaletteAction::RetryProvider { plugin }) => {
                self.retry(host, plugin, now);
            }
            PaletteEffect::SubmitAsk {
                plugin,
                question,
                thread,
            } => {
                let sharing = self
                    .ask
                    .iter()
                    .find(|provider| provider.plugin_id == *plugin)
                    .map(|provider| provider.sharing);
                let built = sharing
                    .and_then(|sharing| build_ask_request(question, sharing, chart, *thread));
                self.ask(host, plugin, built.map(|built| built.request), now);
            }
            PaletteEffect::DisableSearchAsYouType { plugin } => {
                self.set_search_as_you_type(host, plugin, false)?;
            }
            PaletteEffect::Close => {
                self.close(host);
            }
            PaletteEffect::Activate(_)
            | PaletteEffect::UpdatePreview { .. }
            | PaletteEffect::PreviewRow { .. }
            | PaletteEffect::AbandonPreview
            | PaletteEffect::RunPlan { .. }
            | PaletteEffect::SymbolSearchChanged(_)
            | PaletteEffect::Rebind(_)
            | PaletteEffect::TogglePin { .. } => return Ok(false),
        }
        Ok(true)
    }

    /// Turns `plugin`'s "search as you type" on or off and saves it in the host's preferences.
    /// Turning it off forgets the request the provider holds.
    ///
    /// # Errors
    ///
    /// [`PreferencesError::NotHeld`] if the host holds no preferences, and what
    /// [`Preferences::set_app_value`] reports. The choice holds while the palette is open all the
    /// same.
    pub fn set_search_as_you_type(
        &mut self,
        host: &mut Host,
        plugin: &str,
        on: bool,
    ) -> Result<(), PreferencesError> {
        if let Some(provider) = self
            .search
            .iter_mut()
            .find(|provider| provider.plugin_id == plugin)
        {
            provider.search_as_you_type = on;
            if !on {
                provider.status = ProviderStatus::Idle;
                self.searching.remove(plugin);
            }
        }
        let preferences = host.preferences_mut().ok_or(PreferencesError::NotHeld)?;
        save_listed(preferences, SEARCH_AS_YOU_TYPE_SETTING, plugin, on)
    }

    /// Sets what Ask sends `plugin` and saves it in the host's preferences.
    ///
    /// # Errors
    ///
    /// [`PreferencesError::NotHeld`] if the host holds no preferences, and what
    /// [`Preferences::set_app_value`] reports. Both lists are saved even when the first fails,
    /// so a provider isn't left in both. The choice holds while the palette is open all the
    /// same.
    pub fn set_ask_sharing(
        &mut self,
        host: &mut Host,
        plugin: &str,
        sharing: AskSharing,
    ) -> Result<(), PreferencesError> {
        if let Some(provider) = self
            .ask
            .iter_mut()
            .find(|provider| provider.plugin_id == plugin)
        {
            provider.sharing = sharing;
        }
        let preferences = host.preferences_mut().ok_or(PreferencesError::NotHeld)?;
        let question_only = save_listed(
            preferences,
            ASK_QUESTION_ONLY_SETTING,
            plugin,
            sharing == AskSharing::QuestionOnly,
        );
        let with_prices = save_listed(
            preferences,
            ASK_CHART_AND_PRICES_SETTING,
            plugin,
            sharing == AskSharing::ChartAndPrices,
        );
        question_only.and(with_prices)
    }

    /// Runs the providers at `now`, in this order:
    ///
    /// 1. Sends the query that stayed unchanged for [`SEARCH_DEBOUNCE_NANOS`].
    /// 2. Steps the providers' instances.
    /// 3. Takes the search answers, and drops any past its budget.
    /// 4. Gives an Ask answer to `palette`, its plan checked against `plans`, the
    ///    [`PlanSources`] for the chart the palette opened over, or tells it
    ///    there's none once the budget is past.
    ///
    /// The app calls it on each tick while the palette is open, and when the host's event loop
    /// [delivered](crate::MultiWindowApp::delivered).
    ///
    /// `now` must not go back.
    pub fn tick(
        &mut self,
        host: &mut Host,
        palette: &mut Palette,
        plans: &PlanSources,
        now: Timestamp,
    ) -> ProvidersTick {
        let mut tick = ProvidersTick::default();
        if self.send_at.is_some_and(|send_at| now >= send_at) {
            self.send_at = None;
            tick.refresh |= self.send_query(host, now);
        }
        // A trapped instance fails its requests, which the replies below report.
        let _failed = host.step_palette_providers(now);
        tick.refresh |= self.take_search_answers(host, now);
        tick.redraw |= self.take_ask_answer(palette, plans, now);
        tick
    }

    /// The query changed: shows each provider's rows for it if it answered it before, and
    /// sends it once it stays unchanged for [`SEARCH_DEBOUNCE_NANOS`]. A request a provider
    /// holds for the old query is forgotten, so its answer is dropped.
    fn query_changed(&mut self, scope: Option<Scope>, query: &str, now: Timestamp) {
        self.scope = scope;
        query.clone_into(&mut self.query);
        self.searching.clear();
        for provider in &mut self.search {
            let key = (
                provider.plugin_id.clone(),
                scope.map(Scope::code),
                query.trim().to_owned(),
            );
            provider.refused = None;
            provider.status = self.cache.get(&key).map_or(ProviderStatus::Idle, |rows| {
                ProviderStatus::Ready(rows.clone())
            });
        }
        self.send_at = Some(Timestamp(now.0.saturating_add(SEARCH_DEBOUNCE_NANOS)));
    }

    /// Sends the current query to each provider that may get it as the user types and hasn't
    /// answered it. Returns whether a provider's status changed.
    fn send_query(&mut self, host: &Host, now: Timestamp) -> bool {
        let mut changed = false;
        for index in 0..self.search.len() {
            let Some(provider) = self.search.get(index) else {
                continue;
            };
            let route = route_search_provider(
                &provider.manifest,
                self.scope,
                &self.query,
                provider.search_as_you_type,
            );
            let SearchRoute::Send(text) = route else {
                continue;
            };
            if matches!(provider.status, ProviderStatus::Ready(_)) {
                continue;
            }
            let plugin = provider.plugin_id.clone();
            changed |= self.send_search(host, &plugin, search_request(self.scope, &text), now);
        }
        changed
    }

    /// The user picked Retry on `plugin`'s failed row: starts its instance again if it
    /// stopped, and sends the current query again.
    fn retry(&mut self, host: &mut Host, plugin: &str, now: Timestamp) {
        // Starting a running instance does nothing, so this starts only one that stopped.
        let defaults = your_defaults(host, plugin);
        if let Err(error) = host.open_palette_provider(plugin, defaults.as_your_defaults()) {
            if let Some(provider) = self.provider_mut(plugin) {
                provider.refused = None;
                provider.status = ProviderStatus::Problem {
                    problem: Problem::Failed,
                    message: error.to_string(),
                };
            }
            return;
        }
        let request = search_request(
            self.scope,
            truncate_utf8(self.query.trim(), MAX_QUERY_BYTES),
        );
        let key = (
            plugin.to_owned(),
            self.scope.map(Scope::code),
            request.query.clone(),
        );
        self.cache.remove(&key);
        let _sent = self.send_search(host, plugin, request, now);
    }

    /// Sends `request` to `plugin`, replacing the request it holds. Returns whether the
    /// provider's status changed.
    fn send_search(
        &mut self,
        host: &Host,
        plugin: &str,
        request: SearchRequest,
        now: Timestamp,
    ) -> bool {
        let Some(provider) = self
            .search
            .iter_mut()
            .find(|provider| provider.plugin_id == plugin)
        else {
            return false;
        };
        let reply = request.encode().ok().and_then(|bytes| {
            host.bus()
                .call_palette(plugin, SEARCH_SERVICE, bytes, Licence::default())
                .ok()
        });
        provider.refused = None;
        let Some(reply) = reply else {
            provider.status = ProviderStatus::Problem {
                problem: Problem::Unavailable,
                message: String::from("Busy"),
            };
            return true;
        };
        provider.status = ProviderStatus::Loading;
        self.searching.insert(
            plugin.to_owned(),
            Searching {
                reply,
                key: (
                    plugin.to_owned(),
                    request.scope.map(Scope::code),
                    request.query.trim().to_owned(),
                ),
                request,
                deadline: Timestamp(now.0.saturating_add(SEARCH_BUDGET_NANOS)),
            },
        );
        true
    }

    /// Sends `request` to the Ask provider `plugin`, or fails the question if there's none or
    /// the bus can't take it.
    fn ask(&mut self, host: &Host, plugin: &str, request: Option<AskRequest>, now: Timestamp) {
        let reply = request.and_then(|request| {
            let licence = licence_of(&request);
            let bytes = request.encode().ok()?;
            host.bus()
                .call_palette(plugin, ASK_SERVICE, bytes, licence)
                .ok()
        });
        self.asking = Some(Asking {
            plugin: plugin.to_owned(),
            reply,
            deadline: Timestamp(now.0.saturating_add(ASK_BUDGET_NANOS)),
        });
    }

    /// Takes the search answers that arrived, and drops those past their budget. Returns
    /// whether a provider's status changed.
    fn take_search_answers(&mut self, host: &Host, now: Timestamp) -> bool {
        let mut changed = false;
        let plugins: Vec<String> = self.searching.keys().cloned().collect();
        for plugin in plugins {
            let Some(searching) = self.searching.get(&plugin) else {
                continue;
            };
            // Past the budget an answer is dropped, even one that waits: it arrived at a step
            // after the deadline, or the tick before would have taken it.
            let status = if now > searching.deadline {
                ProviderStatus::Idle
            } else {
                match searching.reply.take() {
                    Some(Ok(answer)) => search_status(&answer.message, &searching.request),
                    Some(Err(error)) => ProviderStatus::Problem {
                        problem: Problem::Failed,
                        message: error.message,
                    },
                    None => continue,
                }
            };
            if let Some(searching) = self.searching.remove(&plugin) {
                self.answered(host, &plugin, searching.key, status);
                changed = true;
            }
        }
        changed
    }

    /// Shows `status` as `plugin`'s answer to the query in `key`, keeps its rows for that
    /// query, and records what the host refused it if it answered `Denied`.
    fn answered(&mut self, host: &Host, plugin: &str, key: CacheKey, status: ProviderStatus) {
        if let ProviderStatus::Ready(rows) = &status {
            if self.cache.len() >= MAX_CACHED_ANSWERS {
                self.cache.clear();
            }
            self.cache.insert(key, rows.clone());
        }
        let denied = matches!(
            status,
            ProviderStatus::Problem {
                problem: Problem::Denied,
                ..
            }
        );
        let refused = if denied {
            refused_in_words(host, plugin)
        } else {
            None
        };
        if let Some(provider) = self.provider_mut(plugin) {
            provider.status = status;
            provider.refused = refused;
        }
    }

    /// The `palette.search` provider `plugin`.
    fn provider_mut(&mut self, plugin: &str) -> Option<&mut SearchProvider> {
        self.search
            .iter_mut()
            .find(|provider| provider.plugin_id == plugin)
    }

    /// Takes the Ask answer if it arrived, or ends the wait past its budget. Returns whether
    /// the Ask card changed.
    fn take_ask_answer(
        &mut self,
        palette: &mut Palette,
        plans: &PlanSources,
        now: Timestamp,
    ) -> bool {
        let Some(asking) = &self.asking else {
            return false;
        };
        let Some(reply) = &asking.reply else {
            self.asking = None;
            palette.receive_ask_answer(
                AskAnswer::Problem {
                    problem: Problem::Failed,
                    message: String::from("The question couldn't be sent."),
                },
                &plans.environment(),
            );
            return true;
        };
        if now > asking.deadline {
            // As for a search, an answer past the budget is dropped even if it waits.
            self.asking = None;
            palette.ask_timed_out();
            return true;
        }
        let answer = match reply.take() {
            Some(Ok(answer)) => {
                AskAnswer::decode(&answer.message).unwrap_or_else(|_| AskAnswer::Problem {
                    problem: Problem::Failed,
                    message: String::from("The answer didn't read."),
                })
            }
            Some(Err(error)) => AskAnswer::Problem {
                problem: Problem::Failed,
                message: error.message,
            },
            None => return false,
        };
        self.asking = None;
        palette.receive_ask_answer(answer, &plans.environment());
        true
    }

    /// The plugin whose answer to a question the palette waits for, if any.
    #[must_use]
    pub fn asking(&self) -> Option<&str> {
        self.asking.as_ref().map(|asking| asking.plugin.as_str())
    }
}

/// A request for the providers' best rows for `query` in `scope`.
fn search_request(scope: Option<Scope>, query: &str) -> SearchRequest {
    SearchRequest {
        query: query.to_owned(),
        scope,
        limit: MAX_SEARCH_ROWS,
    }
}

/// A search answer's bytes as the provider's status: its rows, its problem, or Failed when
/// they don't read or break the request's limit.
fn search_status(bytes: &[u8], request: &SearchRequest) -> ProviderStatus {
    let answer = match SearchAnswer::decode(bytes) {
        Ok(answer) if answer.check_limit(request).is_ok() => answer,
        Ok(_) | Err(_) => {
            return ProviderStatus::Problem {
                problem: Problem::Failed,
                message: String::from("The answer didn't read."),
            };
        }
    };
    match answer {
        SearchAnswer::Rows(rows) => ProviderStatus::Ready(rows),
        SearchAnswer::Problem { problem, message } => ProviderStatus::Problem { problem, message },
    }
}

/// What the host refused `plugin`'s palette instance since its latest request, in the words
/// of the trust screens, or `None` if it refused nothing.
fn refused_in_words(host: &Host, plugin: &str) -> Option<String> {
    let refused = host.palette_refused_permissions(plugin);
    let words: Vec<String> = refused
        .iter()
        .map(|permission| describe(permission).summary)
        .collect();
    (!words.is_empty()).then(|| words.join(", "))
}

/// What the rows in `request` allow, which joins the Ask instance's licence record.
fn licence_of(request: &AskRequest) -> Licence {
    request
        .context
        .as_ref()
        .and_then(|context| context.rows.as_ref())
        .map_or_else(Licence::default, Dataset::licence)
}

/// Your defaults for `plugin` in the host's preferences, or none for a plugin with no settings
/// schema or a host that holds no preferences.
fn your_defaults(host: &Host, plugin: &str) -> SavedDefaults {
    let Some(preferences) = host.preferences() else {
        return SavedDefaults::default();
    };
    host.settings_schemas()
        .find(|(id, _)| *id == plugin)
        .map(|(_, schema): (&str, &SettingsSchema)| preferences.your_defaults(plugin, schema))
        .unwrap_or_default()
}

/// Adds `plugin` to, or removes it from, the list in the app setting `setting`.
fn save_listed(
    preferences: &mut Preferences,
    setting: &str,
    plugin: &str,
    listed: bool,
) -> Result<(), PreferencesError> {
    let schema = PALETTE_PROVIDERS.to_schema();
    let current = preferences.app(&schema);
    let mut plugins: BTreeSet<String> = current
        .str(setting)
        .unwrap_or_default()
        .split_ascii_whitespace()
        .map(str::to_owned)
        .collect();
    let changed = if listed {
        plugins.insert(plugin.to_owned())
    } else {
        plugins.remove(plugin)
    };
    if !changed {
        return Ok(());
    }
    let joined = plugins.into_iter().collect::<Vec<_>>().join(" ");
    preferences.set_app_value(&schema, setting, joined)
}
