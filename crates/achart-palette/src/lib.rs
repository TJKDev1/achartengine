//! Command palette model and `achart-ui` view for AChartEngine (ADR 0075).
//!
//! `achart-palette` holds everything shared by the desktop and web hosts:
//! - scope prefix parsing (`>`, `@`, `+`, `#`, `~`, `!`);
//! - contract-driven query parsing (command parameters, Add plugin inputs and pane placement,
//!   symbol + timeframe, setting + value) plus the [`Intents`] hook for app-specific phrases;
//! - deterministic ranking with integer frecency, alias collision demotion, sensitive-command
//!   prefix-only matching, and tie-breaking by install order and row id;
//! - the 1.5-second Enter wait while loading catalogs answer;
//! - host-owned row building with a fixed tail for search providers, Ask rows and trust rows;
//! - the privacy text-routing table and Ask context trimming/licence enforcement;
//! - Ask plan validation, greyed rejection reasons, host-generated step titles and undo titles;
//! - a bounded local index of catalog entries returned to the host;
//! - pure palette history file encoding/decoding with malformed-line recovery;
//! - modal overlay drawing, clamping, focus and keyboard/pointer routing with `achart-ui`.
//!
//! The crate is `#![no_std]` + `alloc` with no windowing, runtime or I/O dependencies. Every
//! timestamp is passed in explicitly by the caller (DESIGN §7).

#![no_std]

extern crate alloc;

pub mod form;
pub mod history;
pub mod plan;
pub mod policy;
pub mod query;
pub mod rank;
pub mod routing;
pub mod rows;
pub mod scope;
pub mod symbol_index;
pub mod view;
pub mod wait;

#[cfg(test)]
pub(crate) mod test_support;

pub use form::{FormState, FormTarget};
pub use history::{
    DecodedHistory, HISTORY_FORMAT_VERSION, History, HistoryEntry, HistoryError, HistoryWarning,
    MAX_HISTORY_ENTRIES, RowId, Sensitivity, frecency_score,
};
pub use plan::{
    CheckedPlan, CheckedStep, PlanEnvironment, PlanNode, PlanPlugin, StepRejection, StepStatus,
    check_plan, format_partial_stop,
};
pub use policy::{
    ContainmentReason, containment_rejection, has_network, is_contained, is_sensitive_command,
    is_sensitive_plugin, previews_before_a_pick,
};
pub use query::{
    FieldScope, IntentAction, IntentContext, IntentRow, Intents, NoIntents, ParsedAdd,
    find_timeframe_index, format_setting_value, parse_add_inputs, parse_add_inputs_for,
    parse_command_arguments, parse_schema_inputs, parse_schema_inputs_for, parse_setting_query,
    parse_setting_query_for, parse_setting_value, parse_setting_value_for, parse_symbol_timeframe,
    split_words,
};
pub use rank::{
    AliasContext, InstallOrder, MatchCandidate, MatchScore, MatchTier, RankKey, is_sensitive_match,
    match_candidate, match_text, matched_alias,
};
pub use routing::{
    ASK_BUDGET_NANOS, AskDisclosure, AskSharing, BuiltAskRequest, CATALOG_WAIT_TIMEOUT_NANOS,
    CatalogRoute, ChartNodeSnapshot, ChartSnapshot, MAX_LOCAL_SYMBOL_WORD_BYTES,
    SEARCH_BUDGET_NANOS, SearchRoute, ask_disclosure, build_ask_request, extract_symbol_word,
    preview_ask_disclosure, route_catalog, route_search_provider, rows_blocked_by_licence,
    shows_sent_to_banner, truncate_utf8,
};
pub use rows::{
    AddPlugin, AppCommand, AskProvider, BuiltRows, CatalogEntry, CommandOwner, InputAlias,
    PaletteAction, PaletteRow, PaletteSetting, PluginCommand, ProviderStatus, QueryContext,
    QuoteTrend, RowGroup, RowIcon, RowKind, RowOrigin, RowValue, SOURCE_ARGUMENT, SYMBOL_ARGUMENT,
    SearchProvider, SeriesPlugin, SettingTarget, Sources, SymbolQuote, SymbolSearch, SymbolSource,
    TrustNotice, Workspace, build_rows, build_rows_with, symbol_level_rows,
};
pub use scope::{
    ParsedQuery, Scope, parse_scope, scope_label, scope_placeholder, strip_scope_prefix,
};
pub use symbol_index::{
    MAX_INDEXED_SYMBOLS, MAX_SYMBOL_INDEX_BYTES, SymbolIndex, SymbolIndexError,
};
pub use view::{
    AskSession, CommandLevel, DrawContext, KeyEdit, KeyFeedback, PREVIEW_REST_NANOS, Palette,
    PaletteEffect, PaletteFrame, PaletteLevel, PaletteResponse, PaletteStyle, Placement,
    PrimaryKey, palette_rect,
};
pub use wait::{
    CatalogWait, EnterDecision, EnterWait, QueryState, SelectionState, WaitResolution,
    catalog_queries,
};
