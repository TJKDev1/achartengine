//! Host-owned palette rows, grouping, source inputs and default Enter target (ADR 0075).
//!
//! The host assigns every row's [`RowKind`], [`RowIcon`], [`RowOrigin`] and [`RowGroup`]. A
//! plugin supplies only its row's id, title, hint and action, so a plugin row can never pose as a
//! trust row, a host row or a "Best match" group. Provider rows, Ask rows and trust rows stay in
//! a fixed tail after the main groups and are never the default Enter target.

mod build;
mod symbol_level;
mod tail;
#[cfg(test)]
mod tests;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use achart_abi::catalog::{Entry, Problem};
use achart_abi::commands::Command;
use achart_abi::manifest::Manifest;
use achart_abi::palette::{PanePlace, Row as ProviderRow, Scope};
use achart_abi::settings_schema::{Field, SettingsSchema};
use achart_core::{NodeId, SeriesId, Setting, Settings, Timestamp};

use crate::history::{History, RowId};
use crate::query::Intents;
use crate::routing::{AskSharing, ChartSnapshot};

pub use build::{build_rows, build_rows_with};
pub use symbol_level::{SOURCE_ARGUMENT, SYMBOL_ARGUMENT, symbol_level_rows};

/// Host-assigned category of a palette row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    /// Parsed by the app's [`Intents`] hook.
    Intent,
    /// An app or plugin command.
    Command,
    /// A catalog entry (symbol, file or metric).
    Symbol,
    /// A plugin to add to the current chart.
    Add,
    /// An app or chart-node setting.
    Setting,
    /// A workspace folder to open.
    Workspace,
    /// The `@` scope's "All sources" row, which widens the search to every symbol source.
    AllSources,
    /// A row from a `palette.search` provider.
    Provider,
    /// A manual `"Search <name>"` trigger for a networked provider with search-as-you-type off.
    ProviderSearch,
    /// A single retry row for an `Unavailable` or `Failed` provider.
    ProviderProblem,
    /// An Ask provider row.
    Ask,
    /// A trust review row from host grants or a `Denied` answer.
    Trust,
    /// A scope the help list offers, for `?` or `help` (the palette mock's SPEC §2).
    Scope,
}

/// Host-assigned icon for a palette row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowIcon {
    /// App intent.
    Intent,
    /// Command.
    Command,
    /// Market symbol.
    Symbol,
    /// File catalog entry.
    File,
    /// Metric catalog entry.
    Metric,
    /// Add plugin/indicator.
    Add,
    /// Setting.
    Setting,
    /// Workspace.
    Workspace,
    /// Plugin search provider row.
    Plugin,
    /// Ask provider.
    Ask,
    /// Trust / permission review.
    Trust,
    /// Retry / error notice.
    Warning,
    /// Search more sources.
    Search,
}

/// Where a palette row came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowOrigin {
    /// Built-in app entry.
    App,
    /// Installed plugin entry.
    Plugin {
        /// Plugin id.
        id: String,
        /// Human-readable plugin name.
        name: String,
        /// Whether the plugin is bundled with the app (has no permission review screen).
        bundled: bool,
        /// When the plugin was installed (oldest wins ties).
        installed_at: Timestamp,
    },
}

/// Host-assigned group heading under which a row is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowGroup {
    /// The row Enter runs: validated intents from the app's [`Intents`] hook, or, with none and
    /// no scope, the top-ranked row moved out of its kind's group.
    BestMatch,
    /// Previously picked rows shown when the query is empty.
    Recent,
    /// App and plugin commands.
    Commands,
    /// Catalog symbols, files and metrics.
    Symbols,
    /// Plugins and indicators to add.
    Add,
    /// App and node settings.
    Settings,
    /// Workspace folders.
    Workspaces,
    /// Rows from one `palette.search` provider, headed with the plugin's name.
    Provider {
        /// Provider plugin id, shown beside the name when requested.
        plugin_id: String,
        /// Provider plugin display name.
        plugin_name: String,
    },
    /// Ask provider rows.
    Ask,
    /// Trust review rows.
    Trust,
    /// The scopes, listed for `?` or `help`.
    Scopes,
}

impl RowGroup {
    /// Display heading for this group; includes the plugin id for provider groups when
    /// `show_plugin_ids` is `true` (ADR 0075).
    #[must_use]
    pub fn heading(&self, show_plugin_ids: bool) -> String {
        match self {
            Self::BestMatch => String::from("Best match"),
            Self::Recent => String::from("Recent"),
            Self::Commands => String::from("Commands"),
            Self::Symbols => String::from("Symbols"),
            Self::Add => String::from("Add"),
            Self::Settings => String::from("Settings"),
            Self::Workspaces => String::from("Workspaces"),
            Self::Provider {
                plugin_id,
                plugin_name,
            } => {
                if show_plugin_ids {
                    format!("{plugin_name} ({plugin_id})")
                } else {
                    plugin_name.clone()
                }
            }
            Self::Ask => String::from("Ask"),
            Self::Trust => String::from("Permissions"),
            Self::Scopes => String::from("Scopes"),
        }
    }

    /// Whether this group belongs to ADR 0075's fixed tail after all main groups.
    #[must_use]
    pub const fn is_tail(&self) -> bool {
        match self {
            Self::Provider { .. } | Self::Ask | Self::Trust => true,
            Self::BestMatch
            | Self::Recent
            | Self::Commands
            | Self::Symbols
            | Self::Add
            | Self::Settings
            | Self::Workspaces
            | Self::Scopes => false,
        }
    }
}

/// Who owns a command referenced by an action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandOwner {
    /// The app itself.
    App,
    /// A plugin by id.
    Plugin(String),
}

/// Which settings store a setting row targets (ADR 0075).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingTarget {
    /// An app preference (`Preferences::set_app_value`, outside graph undo history).
    App,
    /// A node's own layer, layer 7 (`Host::set_layer_value`, undoable graph edit).
    Node {
        /// The node on the current chart.
        node: NodeId,
        /// Display name of the node.
        node_name: String,
        /// Owning plugin id.
        plugin_id: String,
    },
    /// A series' own layer (ADR 0065, #652), which `Host::set_layer_value` sets as it does a
    /// node's.
    Series {
        /// The series on the current chart.
        series: SeriesId,
        /// Display name of the series.
        series_name: String,
        /// Owning plugin id.
        plugin_id: String,
    },
    /// Your defaults for a plugin, which its next node starts from (ADR 0062): an edit writes
    /// the preferences file and the workspace's copy as one undo step (#615).
    Defaults {
        /// The plugin.
        plugin_id: String,
        /// Display name of the plugin.
        plugin_name: String,
    },
}

/// What a row shows last at its end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowValue {
    /// Muted text, such as a workspace's "Current" or a setting's value.
    Text(String),
    /// A switch, on or off: a setting that is a boolean.
    Switch(bool),
}

/// What picking a [`PaletteRow`] instructs the host to do.
#[derive(Clone, Debug, PartialEq)]
pub enum PaletteAction {
    /// Run an app command, with validated arguments if it declares parameters.
    RunAppCommand {
        /// Command id.
        command: String,
        /// Validated arguments, or `None` when none were supplied.
        arguments: Option<Settings>,
    },
    /// Run a plugin command, with validated arguments if it declares parameters.
    RunPluginCommand {
        /// Plugin id.
        plugin: String,
        /// Command id.
        command: String,
        /// Validated arguments, or `None` when none were supplied.
        arguments: Option<Settings>,
    },
    /// Open a command's parameter form level.
    OpenCommandForm {
        /// Command owner.
        owner: CommandOwner,
        /// Command id.
        command: String,
        /// Starting argument values.
        arguments: Settings,
    },
    /// Open a catalog entry on the current chart, with an optional parsed timeframe index.
    OpenCatalogEntry {
        /// Source plugin id.
        plugin: String,
        /// Catalog entry id.
        entry_id: String,
        /// Matched timeframe index in `entry.timeframes`, or `None` for the entry's default.
        timeframe: Option<usize>,
    },
    /// Open a symbol requested by a `palette.search` provider row (asks catalogs only on pick).
    OpenSymbol {
        /// Symbol text, 1 to 64 bytes.
        symbol: String,
    },
    /// Add an installed plugin to the chart with parsed inputs and pane placement.
    AddPlugin {
        /// Plugin id.
        plugin: String,
        /// Validated input settings.
        inputs: Settings,
        /// Price pane or new pane.
        place: PanePlace,
    },
    /// Open the form level for an Add plugin so the user can edit inputs (and preview if
    /// contained).
    OpenAddForm {
        /// Plugin id.
        plugin: String,
        /// Starting input values.
        inputs: Settings,
        /// Target pane.
        place: PanePlace,
    },
    /// Set an app preference value (`Preferences::set_app_value`).
    SetAppSetting {
        /// Setting name.
        field: String,
        /// New validated value.
        value: Setting,
    },
    /// Set a series' own settings layer value (`Host::set_layer_value`).
    SetSeriesSetting {
        /// Target series id.
        series: SeriesId,
        /// Setting name.
        field: String,
        /// New validated value.
        value: Setting,
    },
    /// Set a value of your defaults for a plugin (ADR 0062, #615).
    SetDefaultSetting {
        /// The plugin.
        plugin: String,
        /// Setting name.
        field: String,
        /// New validated value.
        value: Setting,
    },
    /// Set a node's own settings layer value (`Host::set_layer_value`, layer 7).
    SetNodeSetting {
        /// Target node id.
        node: NodeId,
        /// Setting name.
        field: String,
        /// New validated value.
        value: Setting,
    },
    /// Open the settings screen focused on this setting ("Open in settings").
    OpenSettingInForm {
        /// Target app or node.
        target: SettingTarget,
        /// Setting name.
        field: String,
    },
    /// Open a workspace folder.
    OpenWorkspace {
        /// Workspace folder path.
        folder: String,
    },
    /// Widens the `@` search from the current source and the pins to every symbol source
    /// ([`SymbolSearch::AllSources`]). The palette handles it and stays open.
    SearchAllSources,
    /// Send the current query once to a networked `palette.search` provider.
    SearchProviderOnce {
        /// Provider plugin id.
        plugin: String,
        /// Capped query text.
        query: String,
        /// Active scope.
        scope: Option<Scope>,
    },
    /// Retry a failed or unavailable `palette.search` provider.
    RetryProvider {
        /// Provider plugin id.
        plugin: String,
    },
    /// Submit a question to an Ask provider.
    SubmitAsk {
        /// Ask provider plugin id.
        plugin: String,
        /// Question text.
        question: String,
    },
    /// Open ADR 0059's permission review prompt on one non-bundled plugin.
    ReviewPlugin {
        /// Plugin id to review.
        plugin: String,
    },
    /// Does nothing on Enter (used for a bundled plugin's trust row, which has no review screen).
    NoOp,
    /// Narrow the palette to `scope`, as typing its prefix does. The palette does it itself and
    /// never hands it to the host.
    UseScope {
        /// The scope to use.
        scope: Scope,
    },
}

/// One host-owned row in the command palette.
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteRow {
    /// Host-assigned stable row identifier.
    pub id: RowId,
    /// Host-assigned row kind.
    pub kind: RowKind,
    /// Host-assigned icon.
    pub icon: RowIcon,
    /// Where the row came from.
    pub origin: RowOrigin,
    /// Group heading under which the row appears.
    pub group: RowGroup,
    /// Primary display label.
    pub title: String,
    /// Secondary display hint (empty for none).
    pub hint: String,
    /// Formatted keyboard shortcut label, if bound.
    pub shortcut: Option<String>,
    /// Whether a toggle command is on, for the app's and the plugins' toggles alike, or `None`
    /// for a row that isn't a toggle or whose state is unknown (ADR 0078). The palette draws a
    /// dot at the end of the row of one that is on, and a screen reader hears it as checked.
    pub toggled_on: Option<bool>,
    /// The symbol's last price and change, for a symbol row whose quote the host passed in
    /// [`Sources::quotes`], or `None`.
    pub quote: Option<SymbolQuote>,
    /// Whether the underlying command is sensitive (never Recent, never default Enter).
    pub sensitive: bool,
    /// Whether this row may become the default Enter target when a query is typed.
    pub can_be_default: bool,
    /// What the row shows last at its end: muted text, such as a workspace's "Current" or a
    /// setting's value, or a switch for a setting that is on or off.
    pub value: Option<RowValue>,
    /// The alias that found the row, when its title and hint don't say it, which the row
    /// shows as a badge (#682). `None` for a row its own words matched.
    pub why: Option<String>,
    /// Action performed when the user activates this row.
    pub action: PaletteAction,
}

/// An app command registered in the palette.
#[derive(Clone, Debug, PartialEq)]
pub struct AppCommand {
    /// Command definition with aliases, keywords, flags and optional parameters schema.
    pub command: Command,
    /// Formatted shortcut label from the keymap, if bound.
    pub shortcut: Option<String>,
    /// Whether the command, a toggle, is on, or `None` if it isn't a toggle or its state is
    /// unknown (ADR 0078).
    pub toggled_on: Option<bool>,
}

/// A plugin command registered in the palette.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginCommand {
    /// Owning plugin id.
    pub plugin_id: String,
    /// Owning plugin display name.
    pub plugin_name: String,
    /// Owning plugin manifest (determines sensitivity).
    pub manifest: Manifest,
    /// Whether the plugin is bundled with the app.
    pub bundled: bool,
    /// When the plugin was installed.
    pub installed_at: Timestamp,
    /// Command definition.
    pub command: Command,
    /// Formatted shortcut label from the keymap, if bound.
    pub shortcut: Option<String>,
    /// Whether the command, a toggle, is on, as the plugin last reported, or `None` if it isn't
    /// a toggle or its state is unknown (ADR 0078). The host reads it again each time it
    /// refreshes the rows, so a palette that stays open follows a change.
    pub toggled_on: Option<bool>,
}

/// A catalog entry from an active catalog or the local symbol index.
#[derive(Clone, Debug, PartialEq)]
pub struct CatalogEntry {
    /// Source plugin id.
    pub plugin_id: String,
    /// Source plugin display name.
    pub plugin_name: String,
    /// Source plugin manifest.
    pub manifest: Manifest,
    /// Whether the source plugin is bundled.
    pub bundled: bool,
    /// When the source plugin was installed.
    pub installed_at: Timestamp,
    /// The catalog entry itself (ADR 0067).
    pub entry: Entry,
}

/// A plugin whose catalog lists symbols, shown as a source tab in the `@` scope (ADR 0067,
/// ADR 0075).
///
/// The user pins sources, not entries: a pinned source's catalog starts when `@` opens, beside
/// the current chart's, and its tab comes first. The app keeps the pins where its symbol picker
/// keeps them and passes them in here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolSource {
    /// Source plugin id, shown as the tab's tooltip.
    pub plugin_id: String,
    /// Source plugin display name, shown on the tab.
    pub name: String,
    /// Whether the user pinned it.
    pub pinned: bool,
    /// Whether the current chart's symbol comes from it.
    pub current: bool,
}

/// Which sources a search in the `@` scope reaches (ADR 0075's amendment for #708).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SymbolSearch {
    /// The current chart's source and the pinned ones: the Pinned tab, where `@` opens.
    #[default]
    CurrentAndPinned,
    /// Every source in [`Sources::symbol_tabs`], after the user picked "All sources".
    AllSources,
    /// One source's tab, by plugin id.
    Source(String),
}

impl SymbolSearch {
    /// Whether this search reaches the source `plugin_id` among `sources`. A plugin that isn't
    /// in `sources` has no tab, so every search but another source's tab reaches its entries.
    #[must_use]
    pub fn reaches(&self, sources: &[SymbolSource], plugin_id: &str) -> bool {
        let source = sources.iter().find(|source| source.plugin_id == plugin_id);
        match self {
            Self::CurrentAndPinned => source.is_none_or(|source| source.pinned || source.current),
            Self::AllSources => true,
            Self::Source(tab) => tab == plugin_id,
        }
    }

    /// The plugin ids among `sources` this search reaches, in `sources` order: the catalogs the
    /// host runs for the `@` scope.
    #[must_use]
    pub fn reached<'a>(&self, sources: &'a [SymbolSource]) -> Vec<&'a str> {
        sources
            .iter()
            .map(|source| source.plugin_id.as_str())
            .filter(|plugin_id| self.reaches(sources, plugin_id))
            .collect()
    }
}

/// Which way a symbol's price moved, for the colour of its change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuoteTrend {
    /// The price rose.
    Up,
    /// The price fell.
    Down,
    /// No change.
    Flat,
}

/// A symbol's last price and change, which the host already holds from an open chart or the
/// watchlist (ADR 0075's amendment for #708). The palette asks no plugin for prices; a symbol
/// without a quote shows none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolQuote {
    /// Source plugin id of the catalog entry.
    pub plugin_id: String,
    /// Catalog entry id.
    pub entry_id: String,
    /// Last price, formatted by the host at the symbol's precision, such as `"67,412.50"`.
    pub price: String,
    /// Change over the host's period, formatted, such as `"+2.14%"`.
    pub change: String,
    /// Which way the price moved.
    pub trend: QuoteTrend,
}

/// An installed plugin that can be added to a chart from the `+` scope or unscoped search.
#[derive(Clone, Debug, PartialEq)]
pub struct AddPlugin {
    /// Plugin id.
    pub plugin_id: String,
    /// Human-readable name shown in the palette.
    pub name: String,
    /// Search aliases (e.g. `ma` for Moving Average).
    pub aliases: Vec<String>,
    /// Aliases that also set inputs, such as `sma` for a Moving Average of type SMA.
    pub input_aliases: Vec<InputAlias>,
    /// Search keywords.
    pub keywords: Vec<String>,
    /// Plugin manifest (determines containment for live previews and plans).
    pub manifest: Manifest,
    /// Whether the plugin is bundled.
    pub bundled: bool,
    /// When the plugin was installed.
    pub installed_at: Timestamp,
    /// Settings schema describing the plugin's inputs.
    pub schema: SettingsSchema,
    /// Default pane placement when the query does not name one.
    pub default_place: PanePlace,
}

/// An alias of an [`AddPlugin`] that also sets some of its inputs.
///
/// A query matches it in full or from its start. If the alias is also another entry's name or a
/// symbol, it ranks below that entry, as a keyword does. Its values take the place of the schema's defaults: `sma 50` gives
/// `50` to the first input the alias leaves open, and `sma 50 type=ema` still sets the type.
#[derive(Clone, Debug, PartialEq)]
pub struct InputAlias {
    /// The alias, such as `sma`.
    pub alias: String,
    /// The inputs it sets, such as `type` to `sma`. The alias finds nothing if the plugin's
    /// schema has no such input or refuses the value.
    pub inputs: Settings,
}

/// A loaded series plugin whose settings can appear in the palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeriesPlugin {
    /// Plugin id from the manifest.
    pub plugin_id: String,
    /// Display name from the manifest.
    pub name: String,
    /// Whether the plugin is bundled.
    pub bundled: bool,
    /// When the plugin was installed.
    pub installed_at: Timestamp,
}

/// An app or chart-node setting searchable in the `#` scope or unscoped search.
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteSetting {
    /// Whether this setting belongs to the app or to a node on the current chart.
    pub target: SettingTarget,
    /// Settings section heading, such as `"Appearance"` or `"Inputs"`.
    pub group_label: String,
    /// Field schema describing type, limits and label.
    pub field: Field,
    /// Current resolved value.
    pub current: Setting,
}

/// A workspace folder searchable in the `~` scope or unscoped search.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workspace {
    /// Folder path or identifier used to open the workspace. The palette never matches the
    /// query against it, so a path's words such as `btc` don't make the workspace a match.
    pub folder: String,
    /// Display name shown in the palette, which the query matches.
    pub name: String,
    /// Whether this is the workspace open now, which its row says as "Current".
    pub current: bool,
    /// How many charts the workspace holds, or `None` if the app doesn't know, such as when its
    /// summary failed or hasn't loaded. A row that isn't current shows this count, and nothing
    /// when it's `None`.
    pub charts: Option<usize>,
    /// When the workspace was last saved, on the clock of [`QueryContext::now`], or `None` if the
    /// app doesn't know. The row's hint says how long ago that was, such as `2 h ago`.
    pub saved: Option<Timestamp>,
}

/// Current status of a `palette.search` provider for the active query.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum ProviderStatus {
    /// No request in flight and no answer yet.
    #[default]
    Idle,
    /// A request is currently in flight.
    Loading,
    /// Provider returned a page of rows.
    Ready(Vec<ProviderRow>),
    /// Provider returned a contract problem (`Denied`, `Unavailable` or `Failed`).
    Problem {
        /// Kind of problem.
        problem: Problem,
        /// Provider message.
        message: String,
    },
}

/// State of one installed `palette.search` provider.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchProvider {
    /// Provider plugin id.
    pub plugin_id: String,
    /// Provider display name.
    pub name: String,
    /// Provider manifest (determines network access and sensitivity).
    pub manifest: Manifest,
    /// Whether the plugin is bundled.
    pub bundled: bool,
    /// When the plugin was installed.
    pub installed_at: Timestamp,
    /// The provider's own declared commands, used to validate `RowAction::Command`.
    pub commands: Vec<Command>,
    /// User's per-provider "search as you type" setting (off by default for networked providers).
    pub search_as_you_type: bool,
    /// Current answer or problem for the active query.
    pub status: ProviderStatus,
    /// What the host refused the provider since its latest request, in words, such as
    /// "Connect to these servers", or `None` if it refused nothing. A `Denied` answer is only
    /// the plugin's claim, so its trust row offers the host's review only when this is set.
    pub refused: Option<String>,
}

/// State of one installed `palette.ask` provider.
#[derive(Clone, Debug, PartialEq)]
pub struct AskProvider {
    /// Provider plugin id.
    pub plugin_id: String,
    /// Provider display name.
    pub name: String,
    /// Provider manifest (determines `"online"` marker).
    pub manifest: Manifest,
    /// Whether the plugin is bundled.
    pub bundled: bool,
    /// When the plugin was installed.
    pub installed_at: Timestamp,
    /// User's sharing level for this provider.
    pub sharing: AskSharing,
}

/// A host-generated trust notice for a plugin needing review or denied a permission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustNotice {
    /// Plugin id.
    pub plugin_id: String,
    /// Plugin display name.
    pub plugin_name: String,
    /// Whether the plugin is bundled (bundled plugins have no review screen).
    pub bundled: bool,
    /// When the plugin was installed.
    pub installed_at: Timestamp,
    /// Short explanation shown as the row's hint.
    pub reason: String,
}

/// All host inputs from which [`build_rows`] constructs the palette's rows.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sources<'a> {
    /// Registered app commands.
    pub app_commands: &'a [AppCommand],
    /// Registered plugin commands.
    pub plugin_commands: &'a [PluginCommand],
    /// Catalog entries from active catalogs and the local symbol index.
    pub catalog_entries: &'a [CatalogEntry],
    /// Installed plugins that can be added to a chart.
    pub add_plugins: &'a [AddPlugin],
    /// Series plugins used to identify and rank settings, without offering Add rows.
    pub series_plugins: &'a [SeriesPlugin],
    /// Searchable app and chart-node settings.
    pub settings: &'a [PaletteSetting],
    /// Known workspace folders.
    pub workspaces: &'a [Workspace],
    /// Installed `palette.search` providers and their latest answers.
    pub search_providers: &'a [SearchProvider],
    /// Installed `palette.ask` providers.
    pub ask_providers: &'a [AskProvider],
    /// Host trust notices for unapproved or denied plugins.
    pub trust_notices: &'a [TrustNotice],
    /// Plugins whose catalogs list symbols, with their pins, for the `@` scope's tabs.
    pub symbol_tabs: &'a [SymbolSource],
    /// Prices the host already holds for catalog entries.
    pub quotes: &'a [SymbolQuote],
    /// Ids of the app commands a symbol's level lists after its timeframes, such as Add alert
    /// and Compare. Each runs with the symbol in its text parameter [`SYMBOL_ARGUMENT`], and with
    /// the source's plugin id in [`SOURCE_ARGUMENT`] when the command has that parameter. An id
    /// the app doesn't declare, a sensitive command, or one whose parameters refuse the symbol
    /// gets no row.
    pub symbol_commands: &'a [String],
    /// Current chart's symbol, if any.
    pub chart_symbol: Option<&'a str>,
    /// Current chart's timeframe, if any.
    pub chart_timeframe: Option<&'a str>,
    /// Snapshot of the current chart, used for Ask disclosure notices.
    pub chart_snapshot: Option<&'a ChartSnapshot>,
}

/// Borrowed context for querying, ranking and building palette rows.
#[derive(Clone, Copy, Debug)]
pub struct QueryContext<'a> {
    /// Host sources.
    pub sources: &'a Sources<'a>,
    /// App intent parser.
    pub intents: &'a dyn Intents,
    /// Palette history for Recent and frecency.
    pub history: &'a History,
    /// Explicit logical timestamp supplied by the caller.
    pub now: Timestamp,
}

/// Built palette rows in display order, together with the default Enter target.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BuiltRows {
    /// All rows in display order (main section followed by the fixed tail).
    pub rows: Vec<PaletteRow>,
    /// Index in `rows` of the row Enter runs by default, or `None` when empty query or only
    /// sensitive/tail rows exist.
    pub default_enter: Option<usize>,
    /// Networked search providers currently receiving typed text, for the `"Sent to <name>"`
    /// banner: `(plugin_id, plugin_name)`.
    pub sent_to: Vec<(String, String)>,
}

impl BuiltRows {
    /// Finds the index of `id` in [`rows`](Self::rows), preserving user selection across async
    /// updates.
    #[must_use]
    pub fn index_of(&self, id: &RowId) -> Option<usize> {
        self.rows.iter().position(|row| &row.id == id)
    }

    /// Returns the row at `index`, if present.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&PaletteRow> {
        self.rows.get(index)
    }
}
