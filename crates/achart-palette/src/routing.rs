//! Text-routing rules and Ask context policy (ADR 0075, DESIGN §8).
//!
//! What the user types is private: a plugin whose manifest asks for `net` or `user-hosts` receives
//! the least text it needs, and only with the user's consent.

use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use achart_abi::catalog::MAX_QUERY_BYTES as MAX_CATALOG_QUERY_BYTES;
use achart_abi::manifest::{Manifest, valid_id};
use achart_abi::palette::{
    AskRequest, ChartContext, ContextNode, MAX_CONTEXT_ROWS, MAX_QUERY_BYTES, MAX_QUESTION_BYTES,
    MAX_SYMBOL_BYTES, MAX_TIMEFRAME_BYTES, PaletteError, Scope, TimeRange,
};
use achart_core::{Dataset, LicenceRule, Settings};

use crate::policy::{has_network, is_contained};

#[cfg(test)]
mod tests;

/// The longest symbol-like word sent to a local catalog outside the `@` scope (ADR 0075).
pub const MAX_LOCAL_SYMBOL_WORD_BYTES: usize = 12;

/// How long Enter waits for loading catalogs before running the first row: 1.5 seconds (ADR 0075).
pub const CATALOG_WAIT_TIMEOUT_NANOS: i64 = 1_500_000_000;

/// Host budget for a `palette.search` provider answer: 1.5 seconds (ADR 0075).
pub const SEARCH_BUDGET_NANOS: i64 = 1_500_000_000;

/// Host budget for a `palette.ask` provider answer: 20 seconds (ADR 0075).
pub const ASK_BUDGET_NANOS: i64 = 20_000_000_000;

/// What query text a source catalog may receive for the current input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CatalogRoute {
    /// Send nothing to this catalog.
    Skip,
    /// Send this capped query text to the catalog.
    Query(String),
}

/// Whether a `palette.search` provider receives typed text automatically or only on request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchRoute {
    /// Send nothing and show no manual search trigger.
    Skip,
    /// Send nothing while typing; offer a "Search `<name>`" row that sends the query once.
    ManualOnly,
    /// Send this capped query text as the user types (debounced by the host).
    Send(String),
}

/// What chart context the user allows an Ask provider to receive (ADR 0075).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AskSharing {
    /// Send the question alone, with `context: None`.
    QuestionOnly,
    /// Send the chart's symbol, timeframe, visible range, nodes, and contained nodes' inputs.
    #[default]
    Chart,
    /// Send everything in [`Chart`](Self::Chart) plus up to 1,000 visible series rows when the
    /// rows' licence allows export and redistribution.
    ChartAndPrices,
}

/// A node on the chart the palette opened over, before Ask context filtering.
#[derive(Clone, Debug, PartialEq)]
pub struct ChartNodeSnapshot {
    /// The node's graph id.
    pub node: u64,
    /// The node's plugin id.
    pub plugin: String,
    /// The node's display name.
    pub name: String,
    /// The node's plugin manifest, used to check [`is_contained`].
    pub manifest: Manifest,
    /// The node's input settings; stripped unless the plugin is contained.
    pub inputs: Settings,
}

/// Snapshot of the chart the palette opened over, used to build an [`AskRequest`].
#[derive(Clone, Debug, PartialEq)]
pub struct ChartSnapshot {
    /// The chart's symbol, or empty if none.
    pub symbol: String,
    /// The chart's timeframe, or empty if none.
    pub timeframe: String,
    /// The visible time range, if set.
    pub visible: Option<TimeRange>,
    /// Nodes on the chart, in display order.
    pub nodes: Vec<ChartNodeSnapshot>,
    /// Visible rows of the chart's main series, if any.
    pub rows: Option<Dataset>,
}

/// Inputs describing what an Ask request will send, formatted by [`ask_disclosure`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AskDisclosure<'a> {
    /// Display name of the Ask provider.
    pub provider_name: &'a str,
    /// Effective sharing mode (use [`AskSharing::QuestionOnly`] when no chart is open).
    pub sharing: AskSharing,
    /// Whether the provider's manifest asks for network access (`net` or `user-hosts`).
    pub online: bool,
    /// Whether series rows are withheld because their licence forbids export or redistribution.
    pub rows_blocked_by_licence: bool,
    /// Whether rows or nodes must be dropped to fit the 1,000-row or 56 KiB cap.
    pub trimmed: bool,
}

/// The result of building an [`AskRequest`] under ADR 0075's privacy and size limits.
#[derive(Clone, Debug, PartialEq)]
pub struct BuiltAskRequest {
    /// The encoded-ready request fitting within [`achart_abi::palette::MAX_ASK_REQUEST_BYTES`].
    pub request: AskRequest,
    /// Whether series rows were withheld because their licence forbids export or redistribution.
    pub rows_blocked_by_licence: bool,
    /// Whether rows or nodes were dropped to fit the 1,000-row or 56 KiB cap.
    pub trimmed: bool,
}

/// Truncates `text` to the longest valid UTF-8 prefix of at most `max_bytes` bytes.
#[must_use]
pub fn truncate_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = 0;
    for (index, ch) in text.char_indices() {
        let next = index + ch.len_utf8();
        if next > max_bytes {
            break;
        }
        end = next;
    }
    text.get(..end).unwrap_or("")
}

/// Extracts the single symbol-like word from `query` for local catalogs outside `@` (ADR 0075).
///
/// Matches a single word of 1 to [`MAX_LOCAL_SYMBOL_WORD_BYTES`] bytes containing only ASCII
/// letters, digits and `./:-_` (with at least one letter or digit), optionally followed by a
/// timeframe token such as `4h` or `15m`. Returns `None` for longer words, multi-word phrases,
/// or text with other characters.
#[must_use]
pub fn extract_symbol_word(query: &str) -> Option<&str> {
    let mut words = query.split_ascii_whitespace();
    let first = words.next()?;
    if !is_symbol_word(first) {
        return None;
    }
    match words.next() {
        None => Some(first),
        Some(second) if words.next().is_none() && is_timeframe_token(second) => Some(first),
        Some(_) => None,
    }
}

/// Decides what text a source catalog with `manifest` may receive in `scope` for `query`.
///
/// - In [`Scope::Symbols`] (`@`): every catalog receives `query` capped at 256 bytes (including
///   an empty query, which lists default entries per ADR 0067).
/// - Outside a scope (`None`): a catalog with network receives nothing; a local catalog receives
///   [`extract_symbol_word`] or nothing.
/// - In any other scope (`>`, `+`, `#`, `~`, `!`): no catalog receives text.
#[must_use]
pub fn route_catalog(manifest: &Manifest, scope: Option<Scope>, query: &str) -> CatalogRoute {
    match scope {
        Some(Scope::Symbols) => {
            CatalogRoute::Query(truncate_utf8(query.trim(), MAX_CATALOG_QUERY_BYTES).into())
        }
        None => {
            if has_network(manifest) {
                CatalogRoute::Skip
            } else {
                match extract_symbol_word(query) {
                    Some(word) => CatalogRoute::Query(word.into()),
                    None => CatalogRoute::Skip,
                }
            }
        }
        Some(Scope::Commands | Scope::Add | Scope::Settings | Scope::Workspaces | Scope::Ask) => {
            CatalogRoute::Skip
        }
    }
}

/// Decides whether a `palette.search` provider with `manifest` receives `query` while typing.
///
/// - In [`Scope::Ask`] (`!`) or with a blank query: never sends text (`Skip`).
/// - Local providers (no `net` or `user-hosts` in manifest): receive the query capped at 256 bytes.
/// - Networked providers: receive nothing while typing unless `search_as_you_type` is enabled,
///   returning [`SearchRoute::ManualOnly`] so the palette can offer a "Search `<name>`" row.
#[must_use]
pub fn route_search_provider(
    manifest: &Manifest,
    scope: Option<Scope>,
    query: &str,
    search_as_you_type: bool,
) -> SearchRoute {
    if scope == Some(Scope::Ask) {
        return SearchRoute::Skip;
    }
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return SearchRoute::Skip;
    }
    if has_network(manifest) && !search_as_you_type {
        return SearchRoute::ManualOnly;
    }
    SearchRoute::Send(truncate_utf8(trimmed, MAX_QUERY_BYTES).into())
}

/// Whether the palette must show the `"Sent to <name>"` indicator for a `palette.search` provider.
#[must_use]
pub fn shows_sent_to_banner(
    manifest: &Manifest,
    scope: Option<Scope>,
    search_as_you_type: bool,
) -> bool {
    has_network(manifest) && search_as_you_type && scope != Some(Scope::Ask)
}

/// Builds an [`AskRequest`] from `question`, `sharing`, `chart` and `thread`, enforcing ADR 0075's
/// privacy, licence, row-count and 56 KiB size rules.
///
/// Returns `None` when `question` is empty after trimming.
///
/// - Only nodes whose plugin satisfies [`is_contained`] keep their input values; all others have
///   `inputs: None`.
/// - Series rows whose licence forbids export or redistribution are withheld and flagged in
///   [`BuiltAskRequest::rows_blocked_by_licence`].
/// - If the request exceeds 1,000 rows or 56 KiB encoded, oldest rows are dropped first, then
///   nodes from the end, setting [`BuiltAskRequest::trimmed`].
#[must_use]
pub fn build_ask_request(
    question: &str,
    sharing: AskSharing,
    chart: Option<&ChartSnapshot>,
    thread: u64,
) -> Option<BuiltAskRequest> {
    let trimmed_question = question.trim();
    if trimmed_question.is_empty() {
        return None;
    }
    let question = String::from(truncate_utf8(trimmed_question, MAX_QUESTION_BYTES));
    let (context, rows_blocked_by_licence, mut trimmed) = match (sharing, chart) {
        (AskSharing::QuestionOnly, _) | (_, None) => (None, false, false),
        (AskSharing::Chart, Some(snapshot)) => {
            (Some(context_from_snapshot(snapshot, None)), false, false)
        }
        (AskSharing::ChartAndPrices, Some(snapshot)) => build_chart_and_prices(snapshot),
    };
    let mut request = AskRequest {
        question,
        context,
        thread,
    };
    if fit_request_budget(&mut request) {
        trimmed = true;
    }
    Some(BuiltAskRequest {
        request,
        rows_blocked_by_licence,
        trimmed,
    })
}

/// Formats the Ask row's disclosure line stating what goes where (ADR 0075).
///
/// Examples: `"Question + chart → Analysis · online"`,
/// `"Question + chart → Analysis · online · prices blocked by licence"`.
#[must_use]
pub fn ask_disclosure(info: AskDisclosure<'_>) -> String {
    let payload = match info.sharing {
        AskSharing::QuestionOnly => "Question",
        AskSharing::Chart => "Question + chart",
        AskSharing::ChartAndPrices if info.rows_blocked_by_licence => "Question + chart",
        AskSharing::ChartAndPrices => "Question + chart + prices",
    };
    let mut line = format!("{payload} → {}", info.provider_name);
    if info.online {
        line.push_str(" · online");
    }
    if info.rows_blocked_by_licence && info.sharing == AskSharing::ChartAndPrices {
        line.push_str(" · prices blocked by licence");
    }
    if info.trimmed {
        line.push_str(" · trimmed");
    }
    line
}

/// Computes the [`AskDisclosure`] for a provider, question and chart snapshot without running the
/// full trimming search (ADR 0075).
///
/// When `chart` is `None`, effective sharing falls back to [`AskSharing::QuestionOnly`]. Trimming
/// is detected in O(1) when visible rows exceed [`MAX_CONTEXT_ROWS`], and otherwise by a single
/// [`AskRequest::encode`] check against [`achart_abi::palette::MAX_ASK_REQUEST_BYTES`].
#[must_use]
pub fn preview_ask_disclosure<'a>(
    provider_name: &'a str,
    manifest: &Manifest,
    sharing: AskSharing,
    question: &str,
    chart: Option<&ChartSnapshot>,
) -> AskDisclosure<'a> {
    let online = has_network(manifest);
    let Some(snapshot) = chart else {
        return AskDisclosure {
            provider_name,
            sharing: AskSharing::QuestionOnly,
            online,
            rows_blocked_by_licence: false,
            trimmed: false,
        };
    };
    let blocked = rows_blocked_by_licence(sharing, Some(snapshot));
    let trimmed = needs_ask_trim(sharing, blocked, question, snapshot);
    AskDisclosure {
        provider_name,
        sharing,
        online,
        rows_blocked_by_licence: blocked,
        trimmed,
    }
}

fn needs_ask_trim(
    sharing: AskSharing,
    blocked: bool,
    question: &str,
    snapshot: &ChartSnapshot,
) -> bool {
    let context = match sharing {
        AskSharing::QuestionOnly => return false,
        AskSharing::Chart => context_from_snapshot(snapshot, None),
        AskSharing::ChartAndPrices => {
            if blocked {
                context_from_snapshot(snapshot, None)
            } else if let Some(rows) = snapshot.rows.as_ref() {
                if rows.row_count() > MAX_CONTEXT_ROWS {
                    return true;
                }
                context_from_snapshot(snapshot, Some(rows.clone()))
            } else {
                context_from_snapshot(snapshot, None)
            }
        }
    };
    let trimmed_question = question.trim();
    let probe_question = if trimmed_question.is_empty() {
        String::from("?")
    } else {
        String::from(truncate_utf8(trimmed_question, MAX_QUESTION_BYTES))
    };
    AskRequest {
        question: probe_question,
        context: Some(context),
        thread: 0,
    }
    .encode()
    .is_err()
}

/// Summarises licence blocking for `chart` under `sharing`, without encoding a full request.
#[must_use]
pub fn rows_blocked_by_licence(sharing: AskSharing, chart: Option<&ChartSnapshot>) -> bool {
    if sharing != AskSharing::ChartAndPrices {
        return false;
    }
    let Some(rows) = chart.and_then(|snapshot| snapshot.rows.as_ref()) else {
        return false;
    };
    !rows_allowed_for_ask(rows)
}

fn build_chart_and_prices(snapshot: &ChartSnapshot) -> (Option<ChartContext>, bool, bool) {
    let Some(rows) = snapshot.rows.as_ref() else {
        return (Some(context_from_snapshot(snapshot, None)), false, false);
    };
    if !rows_allowed_for_ask(rows) {
        return (Some(context_from_snapshot(snapshot, None)), true, false);
    }
    (
        Some(context_from_snapshot(snapshot, Some(rows.clone()))),
        false,
        false,
    )
}

fn rows_allowed_for_ask(rows: &Dataset) -> bool {
    let licence = rows.licence();
    licence.export == LicenceRule::Allowed && licence.redistribute == LicenceRule::Allowed
}

fn context_from_snapshot(snapshot: &ChartSnapshot, rows: Option<Dataset>) -> ChartContext {
    let visible = snapshot.visible.filter(|range| range.start <= range.end);
    let mut seen = BTreeSet::new();
    let mut nodes = Vec::new();
    for node in &snapshot.nodes {
        if !valid_id(&node.plugin) || !seen.insert(node.node) {
            continue;
        }
        let inputs = is_contained(&node.manifest).then(|| node.inputs.clone());
        nodes.push(ContextNode {
            node: node.node,
            plugin: node.plugin.clone(),
            name: node.name.clone(),
            inputs,
        });
    }
    ChartContext {
        symbol: truncate_utf8(&snapshot.symbol, MAX_SYMBOL_BYTES).into(),
        timeframe: truncate_utf8(&snapshot.timeframe, MAX_TIMEFRAME_BYTES).into(),
        visible,
        nodes,
        rows,
    }
}

/// Drops oldest rows first, then trailing nodes, until `request.encode()` fits 56 KiB.
/// Returns `true` if anything was dropped.
fn fit_request_budget(request: &mut AskRequest) -> bool {
    if request.encode().is_ok() {
        return false;
    }
    let mut trimmed = false;
    if trim_rows_to_fit(request) {
        trimmed = true;
    }
    while matches!(request.encode(), Err(PaletteError::RequestTooLarge)) {
        let popped = request
            .context
            .as_mut()
            .and_then(|context| context.nodes.pop())
            .is_some();
        if popped {
            trimmed = true;
        } else {
            if request.context.take().is_some() {
                trimmed = true;
            }
            break;
        }
    }
    trimmed
}

/// Binary-searches the largest suffix of `context.rows` (at most [`MAX_CONTEXT_ROWS`]) that fits
/// within 56 KiB. Called only when `request.encode()` already failed.
fn trim_rows_to_fit(request: &mut AskRequest) -> bool {
    let Some(original) = request.context.as_mut().and_then(|ctx| ctx.rows.take()) else {
        return false;
    };
    let count = original.row_count();
    // Check whether keeping zero rows fits; if not, leave `rows: None` so nodes get trimmed next.
    if matches!(request.encode(), Err(PaletteError::RequestTooLarge)) {
        return true;
    }
    let cap = count.min(MAX_CONTEXT_ROWS);
    let candidates: Vec<usize> = (1..=cap).collect();
    let keep = candidates.partition_point(|&rows_kept| {
        if let Some(ctx) = request.context.as_mut() {
            ctx.rows = original.copy_rows((count - rows_kept)..count);
        }
        request.encode().is_ok()
    });
    if let Some(ctx) = request.context.as_mut() {
        ctx.rows = if keep == 0 {
            None
        } else {
            original.copy_rows((count - keep)..count)
        };
    }
    true
}

fn is_symbol_word(word: &str) -> bool {
    if word.is_empty() || word.len() > MAX_LOCAL_SYMBOL_WORD_BYTES {
        return false;
    }
    let mut has_alnum = false;
    for byte in word.bytes() {
        if byte.is_ascii_alphanumeric() {
            has_alnum = true;
        } else if !matches!(byte, b'.' | b'/' | b':' | b'-' | b'_') {
            return false;
        }
    }
    has_alnum
}

fn is_timeframe_token(word: &str) -> bool {
    let Some((digits, unit)) = split_timeframe_parts(word) else {
        return false;
    };
    if !matches!(
        unit,
        't' | 'T' | 's' | 'S' | 'm' | 'M' | 'h' | 'H' | 'd' | 'D' | 'w' | 'W'
    ) {
        return false;
    }
    digits.parse::<u32>().is_ok_and(|count| count >= 1)
}

fn split_timeframe_parts(word: &str) -> Option<(&str, char)> {
    let mut chars = word.char_indices();
    let (last_index, unit) = chars.next_back()?;
    let digits = word.get(..last_index)?;
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((digits, unit))
}
