//! Catalog entries the host has already seen in the picker or the palette (ADR 0075).
//!
//! The host decides which pages to accept, including request limits and privacy settings.
//! It owns persistence outside workspaces, chart provenance and schema checks at open time.
//! The index never requests a listing or keeps a query or cursor.

mod codec;

pub use codec::MAX_SYMBOL_INDEX_BYTES;

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use core::fmt;

use achart_abi::catalog::{CatalogAnswer, CatalogError, Entry, Page};
use achart_abi::manifest::valid_id;
use achart_core::Timestamp;

/// Maximum entries across all plugins (#524).
pub const MAX_INDEXED_SYMBOLS: usize = 20_000;

type Key = (String, String);

/// Local catalog entries keyed by plugin id and the source's stable entry id.
///
/// At capacity the least recently returned or used entry goes first, including the incoming
/// entry. Ties evict the lexicographically smallest (plugin id, entry id) pair.
#[derive(Clone, Debug, Default)]
pub struct SymbolIndex {
    entries: BTreeMap<Key, (Entry, Timestamp)>,
    // One record per key so eviction never scans the catalog or accumulates stale timestamps.
    activity: BTreeSet<(Timestamp, Key)>,
}

/// Why a page couldn't be indexed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymbolIndexError {
    /// The source id isn't a valid plugin id.
    InvalidPluginId,
    /// The page breaks the catalog contract.
    InvalidPage(CatalogError),
}

impl fmt::Display for SymbolIndexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPluginId => f.write_str("invalid catalog plugin id"),
            Self::InvalidPage(error) => error.fmt(f),
        }
    }
}

impl core::error::Error for SymbolIndexError {}

impl SymbolIndex {
    /// Records a page accepted by the host at the supplied time.
    ///
    /// Each return replaces the full entry. An earlier clock reading never moves activity
    /// backwards, even if a successful use was more recent than this return.
    ///
    /// # Errors
    ///
    /// An invalid plugin id or catalog page leaves the whole index unchanged.
    pub fn record_page(
        &mut self,
        plugin: &str,
        page: &Page,
        returned: Timestamp,
    ) -> Result<(), SymbolIndexError> {
        if !valid_id(plugin) {
            return Err(SymbolIndexError::InvalidPluginId);
        }
        // The ABI encoder checks the encoded size as well as the fields and duplicate ids.
        CatalogAnswer::Page(page.clone())
            .encode()
            .map_err(SymbolIndexError::InvalidPage)?;
        for entry in &page.entries {
            let key = (String::from(plugin), entry.id.clone());
            let active = self.record_activity(&key, returned);
            self.entries.insert(key, (entry.clone(), active));
            if self.entries.len() > MAX_INDEXED_SYMBOLS
                && let Some((_, oldest)) = self.activity.pop_first()
            {
                self.entries.remove(&oldest);
            }
        }
        Ok(())
    }

    /// Looks up an entry and the latest time it was returned or used.
    #[must_use]
    pub fn get(&self, plugin: &str, id: &str) -> Option<(&Entry, Timestamp)> {
        self.entries
            .get(&(String::from(plugin), String::from(id)))
            .map(|(entry, active)| (entry, *active))
    }

    /// Yields plugin id, entry and latest activity in plugin id then entry id order.
    #[must_use]
    pub fn entries(&self) -> impl ExactSizeIterator<Item = (&str, &Entry, Timestamp)> {
        self.entries
            .iter()
            .map(|((plugin, _), (entry, active))| (plugin.as_str(), entry, *active))
    }

    /// Records a successful use without replacing the entry. Returns false for an unknown key.
    pub fn touch(&mut self, plugin: &str, id: &str, used: Timestamp) -> bool {
        let key = (String::from(plugin), String::from(id));
        if !self.entries.contains_key(&key) {
            return false;
        }
        self.record_activity(&key, used);
        true
    }

    /// Forgets every entry returned by a plugin.
    pub fn remove_plugin(&mut self, plugin: &str) {
        self.entries.retain(|(source, _), _| source != plugin);
        self.activity.retain(|(_, (source, _))| source != plugin);
    }

    /// Forgets all entries when the host clears palette history.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn record_activity(&mut self, key: &Key, now: Timestamp) -> Timestamp {
        let active = if let Some((_, previous)) = self.entries.get_mut(key) {
            self.activity.remove(&(*previous, key.clone()));
            *previous = now.max(*previous);
            *previous
        } else {
            now
        };
        self.activity.insert((active, key.clone()));
        active
    }
}

#[cfg(test)]
mod tests;
