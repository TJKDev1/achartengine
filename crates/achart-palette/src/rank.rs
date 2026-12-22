//! Deterministic matching, alias demotion, frecency ranking and tie-breaking (ADR 0075).
//!
//! Ranking obeys ADR 0075's rules:
//! - Keywords rank strictly below every title and alias tier.
//! - An alias that equals another entry's title or id, or a third-party alias that equals a known
//!   symbol, is demoted to the keyword tier so a plugin cannot outrank another entry or symbol.
//! - Sensitive commands match only when their title, alias or id equals or starts with the query.
//! - Ties break by frecency, then app before plugins, then plugin install order (oldest first),
//!   then row id in byte order.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use core::cmp::Ordering;

use achart_core::Timestamp;

use crate::history::RowId;

#[cfg(test)]
mod tests;

/// Match quality tier, ordered best (`Exact`) to worst (`Keyword`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MatchTier {
    /// Query equals the title, non-demoted alias or id (case-insensitive).
    Exact,
    /// Title, non-demoted alias or id starts with the query.
    Prefix,
    /// A word inside the title or non-demoted alias starts with the query.
    WordStart,
    /// Query appears as a contiguous substring.
    Substring,
    /// Query characters appear in order as a subsequence.
    Fuzzy,
    /// Query matches a keyword or a demoted alias (always below title and alias tiers).
    Keyword,
}

/// Match quality score; smaller values sort first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MatchScore {
    /// Primary match tier.
    pub tier: MatchTier,
    /// Tie-breaker within a tier (lower is tighter/earlier).
    pub sub_rank: u16,
}

/// Origin ordering for tie-breaking: app rows before plugin rows, oldest installed plugin first
/// (ADR 0075).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum InstallOrder {
    /// Built-in app entry (always precedes plugin entries on a tie).
    App,
    /// Plugin entry ordered by installation timestamp (oldest first), then plugin id in byte order.
    Plugin {
        /// When the user installed the plugin.
        installed_at: Timestamp,
        /// Plugin identifier as a final tie-break if two plugins share an install timestamp.
        plugin_id: String,
    },
}

/// Complete deterministic ranking key for a matched palette row.
///
/// Smaller `RankKey` values sort earlier in the result list:
/// 1. Better [`MatchScore`] (lower tier, then lower sub-rank).
/// 2. More [`context`](Self::context) points, for a symbol row close to the current chart.
/// 3. Higher frecency score.
/// 4. Earlier [`InstallOrder`] (app first, then oldest installed plugin).
/// 5. Smaller [`RowId`] in byte order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RankKey {
    /// Quality of the text match.
    pub match_score: MatchScore,
    /// How close a symbol row is to the current chart: 2 points if it comes from the chart's
    /// source and 1 if it is the chart's symbol, so `btc` on a Coinbase BTC/USD chart puts
    /// Coinbase's BTC/USD first, then its other BTC markets. Other rows have 0.
    pub context: u8,
    /// Frecency boost from [`History::frecency`](crate::History::frecency), or `0` for unused or
    /// sensitive entries.
    pub frecency: u64,
    /// Origin priority on ties.
    pub install_order: InstallOrder,
    /// Final deterministic tie-break in byte order.
    pub id: RowId,
}

impl Ord for RankKey {
    fn cmp(&self, other: &Self) -> Ordering {
        self.match_score
            .cmp(&other.match_score)
            .then_with(|| other.context.cmp(&self.context))
            .then_with(|| other.frecency.cmp(&self.frecency))
            .then_with(|| self.install_order.cmp(&other.install_order))
            .then_with(|| self.id.cmp(&other.id))
    }
}

impl PartialOrd for RankKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Index of entry titles, ids and known symbols used to demote colliding aliases to the keyword
/// tier (ADR 0075).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AliasContext {
    entry_names: BTreeMap<String, usize>,
    symbols: BTreeSet<String>,
}

impl AliasContext {
    /// Empty alias context.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entry_names: BTreeMap::new(),
            symbols: BTreeSet::new(),
        }
    }

    /// Registers an entry's title or id so another entry's alias matching it ranks as a keyword.
    pub fn register_entry_name(&mut self, name: &str) {
        let lower = name.to_lowercase();
        if lower.is_empty() {
            return;
        }
        let count = self.entry_names.entry(lower).or_insert(0);
        *count = count.saturating_add(1);
    }

    /// Registers a known symbol name (such as `btc` or `BTC/USDT`) so a third-party alias matching
    /// it ranks as a keyword.
    pub fn register_symbol(&mut self, symbol: &str) {
        let lower = symbol.to_lowercase();
        if !lower.is_empty() {
            self.symbols.insert(lower);
        }
    }

    /// Whether `alias` on an entry with `own_title` and `own_id` must be demoted to the keyword
    /// tier (ADR 0075).
    ///
    /// Demotes when `alias` equals another entry's registered title or id, or when `!is_app` and
    /// `alias` equals a registered symbol.
    #[must_use]
    pub fn is_demoted(&self, alias: &str, is_app: bool, own_title: &str, own_id: &str) -> bool {
        let lower = alias.to_lowercase();
        if !is_app && self.symbols.contains(&lower) {
            return true;
        }
        let total = self.entry_names.get(&lower).copied().unwrap_or(0);
        let own_title_match = usize::from(own_title.to_lowercase() == lower);
        let own_id_match = usize::from(own_id.to_lowercase() == lower);
        total > own_title_match + own_id_match
    }
}

/// Fields of a candidate entry examined during matching.
#[derive(Clone, Copy, Debug)]
pub struct MatchCandidate<'a> {
    /// Entry display title.
    pub title: &'a str,
    /// Entry identifier (such as command id or plugin id).
    pub id: &'a str,
    /// Declared aliases.
    pub aliases: &'a [String],
    /// Declared keywords.
    pub keywords: &'a [String],
    /// Whether this entry belongs to the app itself (controls third-party symbol alias demotion).
    pub is_app: bool,
    /// Whether this entry is sensitive (restricts matching to exact/prefix on title, alias or id).
    pub sensitive: bool,
}

/// The alias of `candidate` that matched `query` better than its title, id and keywords did, if
/// one did:
/// what the row's why badge names, since the row's text doesn't say why it's listed (#682).
/// An alias demoted to the keyword tier still counts, as it still found the row.
#[must_use]
pub fn matched_alias<'a>(
    query: &str,
    candidate: &MatchCandidate<'a>,
    aliases: &AliasContext,
) -> Option<&'a str> {
    let query_lower = query.trim().to_lowercase();
    if query_lower.is_empty() {
        return None;
    }
    let name: fn(&str, &str) -> Option<MatchScore> = if candidate.sensitive {
        prefix_or_exact
    } else {
        match_lower
    };
    let mut own = better_score(
        name(&query_lower, &candidate.title.to_lowercase()),
        name(&query_lower, &candidate.id.to_lowercase()),
    );
    for keyword in candidate.keywords {
        own = better_score(
            own,
            match_keyword_lower(&query_lower, &keyword.to_lowercase()),
        );
    }
    let mut best: Option<(MatchScore, &'a str)> = None;
    for alias in candidate.aliases {
        let demoted = aliases.is_demoted(alias, candidate.is_app, candidate.title, candidate.id);
        let score = match (demoted, candidate.sensitive) {
            (true, true) => None,
            (true, false) => match_keyword_lower(&query_lower, &alias.to_lowercase()),
            (false, _) => name(&query_lower, &alias.to_lowercase()),
        };
        if let Some(score) = score
            && best.is_none_or(|(kept, _)| score < kept)
        {
            best = Some((score, alias.as_str()));
        }
    }
    let (score, alias) = best?;
    own.is_none_or(|own| score < own).then_some(alias)
}

/// Matches `query` against `candidate` using ADR 0075's alias-demotion and sensitivity rules.
#[must_use]
pub fn match_candidate(
    query: &str,
    candidate: &MatchCandidate<'_>,
    aliases: &AliasContext,
) -> Option<MatchScore> {
    let query_lower = query.trim().to_lowercase();
    if query_lower.is_empty() {
        return None;
    }
    if candidate.sensitive {
        return match_sensitive(&query_lower, candidate, aliases);
    }
    match_terms(
        &query_lower,
        candidate,
        aliases,
        match_lower,
        match_keyword_lower,
    )
}

/// As [`match_candidate`], for the words before a value, such as `period` in `period 21`.
///
/// The title, id and aliases match only at the word-start tier or better, and keywords and
/// demoted aliases only in full or as a prefix, so a value never attaches to a fragment such as
/// `back` in `lookback` (ADR 0077).
pub(crate) fn match_name_before_value(
    query: &str,
    candidate: &MatchCandidate<'_>,
    aliases: &AliasContext,
) -> Option<MatchScore> {
    let query_lower = query.trim().to_lowercase();
    if query_lower.is_empty() {
        return None;
    }
    if candidate.sensitive {
        return match_sensitive(&query_lower, candidate, aliases);
    }
    match_terms(
        &query_lower,
        candidate,
        aliases,
        match_word_start_or_better,
        match_keyword_prefix,
    )
}

/// The best score of `candidate`'s title, id and aliases under `match_name`, and of its keywords
/// and demoted aliases under `match_keyword`. A bare query passes [`match_lower`] and
/// [`match_keyword_lower`]; the words before a value pass the stricter pair.
fn match_terms(
    query_lower: &str,
    candidate: &MatchCandidate<'_>,
    aliases: &AliasContext,
    match_name: fn(&str, &str) -> Option<MatchScore>,
    match_keyword: fn(&str, &str) -> Option<MatchScore>,
) -> Option<MatchScore> {
    let mut best = match_name(query_lower, &candidate.title.to_lowercase());
    best = better_score(best, match_name(query_lower, &candidate.id.to_lowercase()));
    for alias in candidate.aliases {
        let score = if aliases.is_demoted(alias, candidate.is_app, candidate.title, candidate.id) {
            match_keyword(query_lower, &alias.to_lowercase())
        } else {
            match_name(query_lower, &alias.to_lowercase())
        };
        best = better_score(best, score);
    }
    for keyword in candidate.keywords {
        let score = match_keyword(query_lower, &keyword.to_lowercase());
        best = better_score(best, score);
    }
    best
}

/// [`match_lower`] without its substring and fuzzy tiers.
fn match_word_start_or_better(query_lower: &str, text_lower: &str) -> Option<MatchScore> {
    match_lower(query_lower, text_lower).filter(|score| score.tier <= MatchTier::WordStart)
}

/// [`match_keyword_lower`] without its substring match.
fn match_keyword_prefix(query_lower: &str, keyword_lower: &str) -> Option<MatchScore> {
    keyword_lower
        .starts_with(query_lower)
        .then(|| match_keyword_lower(query_lower, keyword_lower))
        .flatten()
}

/// Whether `query` matches a sensitive command's `title`, `aliases` or `id` in full or as a
/// prefix (ADR 0075).
#[must_use]
pub fn is_sensitive_match(query: &str, title: &str, aliases: &[String], id: &str) -> bool {
    let query_lower = query.trim().to_lowercase();
    if query_lower.is_empty() {
        return false;
    }
    let candidate = MatchCandidate {
        title,
        id,
        aliases,
        keywords: &[],
        is_app: false,
        sensitive: true,
    };
    match_sensitive(&query_lower, &candidate, &AliasContext::new()).is_some()
}

/// Matches `query` against a single `text` string across exact, prefix, word-start, substring and
/// fuzzy tiers.
#[must_use]
pub fn match_text(query: &str, text: &str) -> Option<MatchScore> {
    let query_lower = query.trim().to_lowercase();
    if query_lower.is_empty() {
        return None;
    }
    match_lower(&query_lower, &text.to_lowercase())
}

fn match_sensitive(
    query_lower: &str,
    candidate: &MatchCandidate<'_>,
    aliases: &AliasContext,
) -> Option<MatchScore> {
    let mut best = prefix_or_exact(query_lower, &candidate.title.to_lowercase());
    best = better_score(
        best,
        prefix_or_exact(query_lower, &candidate.id.to_lowercase()),
    );
    for alias in candidate.aliases {
        if aliases.is_demoted(alias, candidate.is_app, candidate.title, candidate.id) {
            continue;
        }
        best = better_score(best, prefix_or_exact(query_lower, &alias.to_lowercase()));
    }
    best
}

fn prefix_or_exact(query_lower: &str, text_lower: &str) -> Option<MatchScore> {
    if text_lower == query_lower {
        Some(MatchScore {
            tier: MatchTier::Exact,
            sub_rank: 0,
        })
    } else if text_lower.starts_with(query_lower) {
        Some(MatchScore {
            tier: MatchTier::Prefix,
            sub_rank: 0,
        })
    } else {
        None
    }
}

fn match_lower(query_lower: &str, text_lower: &str) -> Option<MatchScore> {
    if text_lower.is_empty() {
        return None;
    }
    if let Some(score) = prefix_or_exact(query_lower, text_lower) {
        return Some(score);
    }
    if let Some(word_index) = word_start_index(query_lower, text_lower) {
        return Some(MatchScore {
            tier: MatchTier::WordStart,
            sub_rank: u16::try_from(word_index).unwrap_or(u16::MAX),
        });
    }
    if let Some(offset) = text_lower.find(query_lower) {
        return Some(MatchScore {
            tier: MatchTier::Substring,
            sub_rank: u16::try_from(offset).unwrap_or(u16::MAX),
        });
    }
    fuzzy_penalty(query_lower, text_lower).map(|penalty| MatchScore {
        tier: MatchTier::Fuzzy,
        sub_rank: penalty,
    })
}

fn match_keyword_lower(query_lower: &str, keyword_lower: &str) -> Option<MatchScore> {
    if keyword_lower.is_empty() {
        return None;
    }
    let sub_rank = if keyword_lower == query_lower {
        0
    } else if keyword_lower.starts_with(query_lower) {
        1
    } else if keyword_lower.contains(query_lower) {
        2
    } else {
        return None;
    };
    Some(MatchScore {
        tier: MatchTier::Keyword,
        sub_rank,
    })
}

/// Whether `text_lower` has a word that starts with `query_lower`, as the word-start tier
/// counts words: so `ma` is in "moving average" as a word, but not in "remap".
pub(crate) fn has_word_starting(text_lower: &str, query_lower: &str) -> bool {
    !query_lower.is_empty() && word_start_index(query_lower, text_lower).is_some()
}

fn word_start_index(query_lower: &str, text_lower: &str) -> Option<usize> {
    let mut word_index = 0usize;
    let mut at_boundary = true;
    for (byte_index, ch) in text_lower.char_indices() {
        if is_separator(ch) {
            at_boundary = true;
            continue;
        }
        if at_boundary {
            if text_lower
                .get(byte_index..)
                .is_some_and(|rest| rest.starts_with(query_lower))
            {
                return Some(word_index);
            }
            word_index = word_index.saturating_add(1);
            at_boundary = false;
        }
    }
    None
}

/// Computes a subsequence penalty (lower is tighter) if every character of `query_lower` appears
/// in `text_lower` in order.
fn fuzzy_penalty(query_lower: &str, text_lower: &str) -> Option<u16> {
    let mut query_chars = query_lower.chars().peekable();
    let mut penalty: u16 = 0;
    let mut previous_match: Option<usize> = None;
    let mut at_boundary = true;
    for (pos, ch) in text_lower.chars().enumerate() {
        if query_chars.peek().copied() == Some(ch) {
            let _matched = query_chars.next();
            if let Some(prev) = previous_match {
                let gap = pos.saturating_sub(prev + 1);
                penalty = penalty.saturating_add(u16::try_from(gap).unwrap_or(u16::MAX));
            } else {
                let lead = if at_boundary { 0 } else { 4 };
                penalty = penalty.saturating_add(lead);
            }
            previous_match = Some(pos);
        }
        at_boundary = is_separator(ch);
    }
    query_chars.peek().is_none().then_some(penalty)
}

const fn is_separator(ch: char) -> bool {
    ch.is_ascii_whitespace() || matches!(ch, '-' | '_' | '.' | '/' | ':')
}

pub(crate) fn better_score(a: Option<MatchScore>, b: Option<MatchScore>) -> Option<MatchScore> {
    match (a, b) {
        (Some(left), Some(right)) => Some(left.min(right)),
        (Some(score), None) | (None, Some(score)) => Some(score),
        (None, None) => None,
    }
}
