//! Palette history, frecency scoring, and pure history file encoding/decoding (ADR 0075).
//!
//! History lives outside every workspace and holds at most [`MAX_HISTORY_ENTRIES`] row ids with
//! their use counts and last-used timestamps, oldest first out. It stores no query text, no
//! `palette.search` provider rows, and no sensitive commands.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString as _};
use alloc::vec::Vec;
use core::fmt;

use achart_abi::palette::Scope;
use achart_core::{NodeId, SeriesId, Timestamp};

#[cfg(test)]
mod tests;

/// Maximum number of entries kept in the palette history (ADR 0075).
pub const MAX_HISTORY_ENTRIES: usize = 200;

/// Format version written to the first line of the palette history file.
pub const HISTORY_FORMAT_VERSION: u32 = 1;

const HEADER_PREFIX: &str = "achart-palette-history ";
const HEADER_V1: &str = "achart-palette-history 1";
const NANOS_PER_SECOND: u128 = 1_000_000_000;
const HALF_LIFE_SECONDS: u128 = 7 * 86_400;
const FRECENCY_SCALE: u128 = 1_000_000_000;

const STORABLE_PREFIXES: [&str; 9] = [
    "cmd:app:",
    "cmd:plugin:",
    "sym:",
    "add:",
    "set:app:",
    "set:node:",
    "set:series:",
    "set:defaults:",
    "ws:",
];

/// Stable identifier of a palette row.
///
/// The host assigns every row id from its origin so plugin rows can never collide with host rows
/// or enter history.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RowId(String);

impl RowId {
    /// Row id for an app command.
    #[must_use]
    pub fn app_command(command: &str) -> Self {
        Self(format!("cmd:app:{command}"))
    }

    /// Row id for a plugin command.
    #[must_use]
    pub fn plugin_command(plugin: &str, command: &str) -> Self {
        Self(format!("cmd:plugin:{plugin}:{command}"))
    }

    /// Row id for a catalog entry, keyed by plugin id and entry id.
    #[must_use]
    pub fn catalog_entry(plugin: &str, entry_id: &str) -> Self {
        Self(format!("sym:{plugin}:{entry_id}"))
    }

    /// Row id for adding a plugin node.
    #[must_use]
    pub fn add_plugin(plugin: &str) -> Self {
        Self(format!("add:{plugin}"))
    }

    /// Row id for an app setting.
    #[must_use]
    pub fn app_setting(field: &str) -> Self {
        Self(format!("set:app:{field}"))
    }

    /// Row id for a node setting on the current chart.
    #[must_use]
    pub fn node_setting(node: NodeId, field: &str) -> Self {
        Self(format!("set:node:{}:{field}", node.index()))
    }

    /// Row id for a series setting on the current chart.
    #[must_use]
    pub fn series_setting(series: SeriesId, field: &str) -> Self {
        Self(format!("set:series:{}:{field}", series.0))
    }

    /// Row id for a field of your defaults for `plugin`.
    #[must_use]
    pub fn default_setting(plugin: &str, field: &str) -> Self {
        Self(format!("set:defaults:{plugin}:{field}"))
    }

    /// Row id for a workspace folder.
    #[must_use]
    pub fn workspace(folder: &str) -> Self {
        Self(format!("ws:{folder}"))
    }

    /// Row id for a `palette.search` provider row (never stored in history).
    #[must_use]
    pub fn provider(plugin: &str, row_id: &str) -> Self {
        Self(format!("provider:{plugin}:{row_id}"))
    }

    /// Row id for a manual `"Search <name>"` trigger row (never stored in history).
    #[must_use]
    pub fn provider_search(plugin: &str) -> Self {
        Self(format!("provider-search:{plugin}"))
    }

    /// Row id for a provider retry/problem row (never stored in history).
    #[must_use]
    pub fn provider_status(plugin: &str) -> Self {
        Self(format!("provider-status:{plugin}"))
    }

    /// Row id for a trust review row (never stored in history).
    #[must_use]
    pub fn trust(plugin: &str) -> Self {
        Self(format!("trust:{plugin}"))
    }

    /// Row id for an Ask provider row (never stored in history).
    #[must_use]
    pub fn ask(plugin: &str) -> Self {
        Self(format!("ask:{plugin}"))
    }

    /// Row id for the `@` scope's "All sources" row (never stored in history).
    #[must_use]
    pub fn all_sources() -> Self {
        Self(String::from("all-sources"))
    }

    pub(crate) fn command_level(part: &str) -> Self {
        Self(format!("command-level:{part}"))
    }

    /// Row id for one row of a symbol's level, such as its `4h` timeframe or an app command
    /// that acts on it (never stored in history).
    #[must_use]
    pub fn symbol_level(part: &str) -> Self {
        Self(format!("symbol-level:{part}"))
    }

    /// Keep the catalog id on the row: a command need not take the source, and its symbol
    /// argument need not be the catalog entry id. Both the part and the id can contain colons.
    pub(crate) fn for_symbol(plugin: &str, entry: &str, part: &str) -> Self {
        let catalog = Self::catalog_entry(plugin, entry);
        Self(format!("symbol-pick:{}:{part}{catalog}", part.len()))
    }

    /// The plugin and entry ids for a catalog row or a pick on its symbol level.
    #[must_use]
    pub fn catalog_key(&self) -> Option<(&str, &str)> {
        let id = self.picked_catalog_entry().unwrap_or(self.as_str());
        // Plugin ids cannot contain colons, but entry ids can.
        id.strip_prefix("sym:")?.split_once(':')
    }

    fn picked_catalog_entry(&self) -> Option<&str> {
        let (len, rest) = self.0.strip_prefix("symbol-pick:")?.split_once(':')?;
        rest.get(len.parse::<usize>().ok()?..)
    }

    /// Whether this is one of a symbol's level's rows, which open no level of their own.
    pub(crate) fn is_symbol_level(&self) -> bool {
        self.0.starts_with("symbol-level:") || self.0.starts_with("symbol-pick:")
    }

    /// Row id for an app intent row (never stored in history).
    #[must_use]
    pub fn intent(id: &str) -> Self {
        Self(format!("intent:{id}"))
    }

    /// Row id for a scope in the help list (never stored in history).
    #[must_use]
    pub fn scope(scope: Scope) -> Self {
        Self(format!("scope:{}", scope.prefix()))
    }

    /// Row id for a checked plan step (never stored in history).
    #[must_use]
    pub fn plan_step(step_id: u32) -> Self {
        Self(format!("plan:step:{step_id}"))
    }

    /// Row id for a plan's `"Run N steps"` row (never stored in history).
    #[must_use]
    pub fn plan_run() -> Self {
        Self(String::from("plan:run"))
    }

    /// The raw identifier string, ordered in byte order for deterministic tie-breaks.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether this row id may be stored in the palette history file (ADR 0075).
    ///
    /// Commands, catalog entries, installable plugins, settings and workspaces may be stored;
    /// provider rows, trust rows, Ask rows, intents and plan steps never are.
    #[must_use]
    pub fn is_storable(&self) -> bool {
        STORABLE_PREFIXES.iter().any(|prefix| {
            self.0
                .strip_prefix(prefix)
                .is_some_and(|rest| !rest.is_empty())
        })
    }

    fn belongs_to_plugin(&self, plugin: &str) -> bool {
        let prefix_match = |prefix: &str| {
            self.0
                .strip_prefix(prefix)
                .and_then(|rest| rest.strip_prefix(plugin))
                .is_some_and(|tail| tail.starts_with(':'))
        };
        prefix_match("cmd:plugin:")
            || prefix_match("set:defaults:")
            || prefix_match("sym:")
            || self.0.strip_prefix("add:") == Some(plugin)
    }
}

impl fmt::Display for RowId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Whether a picked row is sensitive and therefore excluded from palette history (ADR 0075).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sensitivity {
    /// Ordinary row eligible for history if [`RowId::is_storable`] is `true`.
    Normal,
    /// Sensitive command that must never be recorded in history.
    Sensitive,
}

/// One recorded row in the palette history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    /// The row's stable identifier.
    pub id: RowId,
    /// How many times the user picked this row (at least 1).
    pub count: u32,
    /// When the user last picked this row.
    pub last_used: Timestamp,
}

/// Result of decoding a palette history file, keeping valid entries and reporting skipped lines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DecodedHistory {
    /// The recovered history entries, capped at [`MAX_HISTORY_ENTRIES`].
    pub history: History,
    /// Any malformed, non-storable, duplicate or overflow lines skipped while reading.
    pub warnings: Vec<HistoryWarning>,
}

/// A problem found on one line while reading a palette history file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryWarning {
    /// One-based line number in the file (0 for cap eviction after reading).
    pub line: usize,
    /// Short explanation of why the line was skipped.
    pub reason: &'static str,
}

impl fmt::Display for HistoryWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line == 0 {
            f.write_str(self.reason)
        } else {
            write!(f, "line {}: {}", self.line, self.reason)
        }
    }
}

/// Fatal error when a history file's header is missing or has an unsupported version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryError {
    /// The first line is not `achart-palette-history <version>`.
    InvalidHeader,
    /// The file names a history format version this crate does not read.
    UnsupportedVersion(String),
}

impl fmt::Display for HistoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidHeader => {
                f.write_str("palette history must start with `achart-palette-history 1`")
            }
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported palette history version `{version}`")
            }
        }
    }
}

impl core::error::Error for HistoryError {}

/// Recent picks and use counts for frecency ranking (ADR 0075).
///
/// The host persists this via [`encode`](Self::encode) and [`decode`](Self::decode) outside every
/// workspace. All timestamps are supplied by the caller; this type never reads a wall clock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct History {
    enabled: bool,
    entries: BTreeMap<RowId, (u32, Timestamp)>,
}

impl Default for History {
    fn default() -> Self {
        Self::new()
    }
}

impl History {
    /// An empty history with recording enabled.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            enabled: true,
            entries: BTreeMap::new(),
        }
    }

    /// An empty history with recording turned off (e.g. safe mode or user preference).
    #[must_use]
    pub const fn disabled() -> Self {
        Self {
            enabled: false,
            entries: BTreeMap::new(),
        }
    }

    /// Whether history recording and frecency boosting are turned on.
    #[must_use]
    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Turns history recording and frecency boosting on or off without discarding existing entries.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Removes every entry from the history.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Number of stored entries (at most [`MAX_HISTORY_ENTRIES`]).
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no entries are stored.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Looks up the recorded entry for `id`, if present.
    #[must_use]
    pub fn get(&self, id: &RowId) -> Option<HistoryEntry> {
        let &(count, last_used) = self.entries.get(id)?;
        Some(HistoryEntry {
            id: id.clone(),
            count,
            last_used,
        })
    }

    /// Every entry, ordered most recently used first and then by row id in byte order.
    #[must_use]
    pub fn entries(&self) -> Vec<HistoryEntry> {
        let mut list: Vec<HistoryEntry> = self
            .entries
            .iter()
            .map(|(id, &(count, last_used))| HistoryEntry {
                id: id.clone(),
                count,
                last_used,
            })
            .collect();
        list.sort_by(|a, b| b.last_used.cmp(&a.last_used).then_with(|| a.id.cmp(&b.id)));
        list
    }

    /// Records a pick of `id` at `now`, returning whether history changed.
    ///
    /// A timeframe or command on a symbol's level counts as a pick of its catalog entry.
    /// Skips disabled history, sensitive picks and ids that cannot be stored after resolving
    /// the pick (see [`RowId::is_storable`]). Evicts the oldest entry when exceeding
    /// [`MAX_HISTORY_ENTRIES`].
    pub fn record(&mut self, id: &RowId, sensitivity: Sensitivity, now: Timestamp) -> bool {
        let catalog = id
            .picked_catalog_entry()
            .map(|key| RowId(String::from(key)));
        let id = catalog.as_ref().unwrap_or(id);
        if !self.enabled || sensitivity == Sensitivity::Sensitive || !id.is_storable() {
            return false;
        }
        let next_count = self
            .entries
            .get(id)
            .map_or(1, |&(count, _)| count.saturating_add(1));
        self.entries.insert(id.clone(), (next_count, now));
        self.evict_overflow();
        true
    }

    /// Removes one entry by `id`, returning whether it was present.
    pub fn remove(&mut self, id: &RowId) -> bool {
        self.entries.remove(id).is_some()
    }

    /// Removes all entries belonging to `plugin` (commands, catalog entries and add rows).
    pub fn remove_plugin(&mut self, plugin: &str) {
        self.entries.retain(|id, _| !id.belongs_to_plugin(plugin));
    }

    /// Deterministic frecency score for `id` at `now`, or `0` when disabled or absent.
    #[must_use]
    pub fn frecency(&self, id: &RowId, now: Timestamp) -> u64 {
        if !self.enabled {
            return 0;
        }
        let Some(&(count, last_used)) = self.entries.get(id) else {
            return 0;
        };
        frecency_score(count, last_used, now)
    }

    /// Encodes the history into the line-based text format for persistence.
    ///
    /// Format: header line `achart-palette-history 1`, followed by one entry per line as
    /// `<count>\t<last_used_nanos>\t<escaped_row_id>`.
    #[must_use]
    pub fn encode(&self) -> String {
        let mut out = String::from(HEADER_V1);
        out.push('\n');
        for entry in self.entries() {
            let escaped = escape_id(entry.id.as_str());
            out.push_str(&entry.count.to_string());
            out.push('\t');
            out.push_str(&entry.last_used.0.to_string());
            out.push('\t');
            out.push_str(&escaped);
            out.push('\n');
        }
        out
    }

    /// Decodes a history file written by [`encode`](Self::encode).
    ///
    /// Malformed, non-storable, or duplicate lines are skipped and returned in
    /// [`DecodedHistory::warnings`] so a damaged line does not wipe the remaining history.
    ///
    /// # Errors
    ///
    /// Returns [`HistoryError`] if the header line is missing, invalid, or names an unsupported
    /// version.
    pub fn decode(text: &str) -> Result<DecodedHistory, HistoryError> {
        let mut lines = text.lines().enumerate();
        let Some((_, first)) = lines.next() else {
            return Err(HistoryError::InvalidHeader);
        };
        check_header(first)?;
        let mut history = Self::new();
        let mut warnings = Vec::new();
        for (index, line) in lines {
            if line.is_empty() {
                continue;
            }
            let line_no = index + 1;
            match parse_entry_line(line) {
                Ok(entry) => insert_decoded(&mut history, entry, line_no, &mut warnings),
                Err(reason) => warnings.push(HistoryWarning {
                    line: line_no,
                    reason,
                }),
            }
        }
        if history.evict_overflow() > 0 {
            warnings.push(HistoryWarning {
                line: 0,
                reason: "history held more than 200 entries; oldest entries were dropped",
            });
        }
        Ok(DecodedHistory { history, warnings })
    }

    /// Evicts oldest entries (smallest `(last_used, id)`) until at most [`MAX_HISTORY_ENTRIES`]
    /// remain, returning how many were dropped.
    fn evict_overflow(&mut self) -> usize {
        let excess = self.entries.len().saturating_sub(MAX_HISTORY_ENTRIES);
        if excess == 0 {
            return 0;
        }
        let mut by_age: Vec<(Timestamp, RowId)> = self
            .entries
            .iter()
            .map(|(id, &(_, last_used))| (last_used, id.clone()))
            .collect();
        by_age.sort_unstable();
        for (_, id) in by_age.into_iter().take(excess) {
            self.entries.remove(&id);
        }
        excess
    }
}

/// Deterministic integer frecency score combining use `count` and recency relative to `now`.
///
/// Uses a 7-day rational half-life in `u128` arithmetic so the result is bit-for-bit identical on
/// every platform without floating-point transcendentals.
#[must_use]
pub fn frecency_score(count: u32, last_used: Timestamp, now: Timestamp) -> u64 {
    if count == 0 {
        return 0;
    }
    let age_nanos = now.0.saturating_sub(last_used.0).max(0).cast_unsigned();
    let age_secs = u128::from(age_nanos) / NANOS_PER_SECOND;
    let numerator = u128::from(count)
        .saturating_mul(FRECENCY_SCALE)
        .saturating_mul(HALF_LIFE_SECONDS);
    let denominator = HALF_LIFE_SECONDS.saturating_add(age_secs);
    let score = numerator / denominator;
    u64::try_from(score).unwrap_or(u64::MAX).max(1)
}

fn check_header(first: &str) -> Result<(), HistoryError> {
    if first == HEADER_V1 {
        return Ok(());
    }
    if let Some(version) = first.strip_prefix(HEADER_PREFIX)
        && !version.is_empty()
    {
        return Err(HistoryError::UnsupportedVersion(String::from(version)));
    }
    Err(HistoryError::InvalidHeader)
}

fn parse_entry_line(line: &str) -> Result<HistoryEntry, &'static str> {
    let mut parts = line.split('\t');
    let count_str = parts.next().ok_or("missing use count")?;
    let time_str = parts.next().ok_or("missing last-used timestamp")?;
    let escaped_id = parts.next().ok_or("missing row id")?;
    if parts.next().is_some() {
        return Err("unexpected extra tab column");
    }
    let count = count_str
        .parse::<u32>()
        .ok()
        .ok_or("use count is not a valid u32")?;
    if count == 0 {
        return Err("use count must be at least 1");
    }
    let nanos = time_str
        .parse::<i64>()
        .ok()
        .ok_or("last-used timestamp is not a valid i64")?;
    let raw_id = unescape_id(escaped_id)?;
    let id = RowId(raw_id);
    if !id.is_storable() {
        return Err("row id is not storable in palette history");
    }
    Ok(HistoryEntry {
        id,
        count,
        last_used: Timestamp(nanos),
    })
}

fn insert_decoded(
    history: &mut History,
    entry: HistoryEntry,
    line: usize,
    warnings: &mut Vec<HistoryWarning>,
) {
    if history.entries.contains_key(&entry.id) {
        warnings.push(HistoryWarning {
            line,
            reason: "duplicate row id skipped",
        });
        return;
    }
    history
        .entries
        .insert(entry.id, (entry.count, entry.last_used));
}

fn escape_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

fn unescape_id(escaped: &str) -> Result<String, &'static str> {
    let mut out = String::with_capacity(escaped.len());
    let mut chars = escaped.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        let next = chars.next().ok_or("trailing backslash in row id")?;
        match next {
            '\\' => out.push('\\'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            _ => return Err("unknown escape sequence in row id"),
        }
    }
    Ok(out)
}
