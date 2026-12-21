//! Local search outside the palette's `@` scope (ADR 0075).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use achart_abi::catalog::SERVICE;
use achart_abi::palette::Scope;
use achart_host::VersionRange;
use achart_palette::CatalogEntry;

use super::{Generation, PaletteHistoryError, PaletteHistoryFile};
use crate::{Host, PaletteSources};

/// A palette session's local entries, with the latest live results overlaid.
///
/// Build with [`PaletteHistoryFile::palette_catalog`] at palette open and rebuild after a
/// change to the index, loaded plugins, permissions or install metadata. Use the default
/// for live results alone, for example when the cache failed to load.
#[derive(Default)]
pub struct PaletteCatalog {
    generation: Option<(Arc<Generation>, u64)>,
    entries: Vec<CatalogEntry>,
    indexed: usize,
    replaced: Vec<(usize, CatalogEntry)>,
}

impl fmt::Debug for PaletteCatalog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PaletteCatalog")
            .field("indexed", &self.indexed)
            .finish_non_exhaustive()
    }
}

impl PaletteHistoryFile {
    /// Joins indexed entries to loaded catalogs the app makes available in `sources.add_plugins`.
    /// The host supplies the current manifest. The app supplies names, bundle status and
    /// install times through [`PaletteSources::commands`] and its edits to those fields.
    /// No catalog starts or receives a query.
    ///
    /// # Errors
    ///
    /// As [`Self::symbol_index`] on first access or after another handle invalidates the index.
    pub fn palette_catalog(
        &mut self,
        host: &Host,
        sources: &PaletteSources,
    ) -> Result<PaletteCatalog, PaletteHistoryError> {
        if !self.is_enabled() {
            return Ok(PaletteCatalog::default());
        }
        let symbols = self.load_symbols()?;
        let range = VersionRange::parse("^0.1");
        let providers = host.bus().providers(SERVICE);
        let available: BTreeMap<_, _> = providers
            .iter()
            .filter_map(|provider| {
                let id = provider.plugin.as_str();
                let plugin = sources.add_plugins.iter().find(|p| p.plugin_id == id)?;
                let manifest = host.manifest(id)?;
                (range.as_ref().is_ok_and(|r| r.contains(provider.version))
                    && manifest == &plugin.manifest)
                    .then_some((id, plugin))
            })
            .collect();
        let entries: Vec<_> = symbols
            .index
            .entries()
            .filter_map(|(id, entry, _)| {
                let plugin = available.get(id)?;
                Some(CatalogEntry {
                    plugin_id: id.to_owned(),
                    plugin_name: plugin.name.clone(),
                    manifest: plugin.manifest.clone(),
                    bundled: plugin.bundled,
                    installed_at: plugin.installed_at,
                    entry: entry.clone(),
                })
            })
            .collect();
        Ok(PaletteCatalog {
            generation: Some((Arc::clone(&symbols.current), symbols.loaded)),
            indexed: entries.len(),
            entries,
            replaced: Vec::new(),
        })
    }
}

impl PaletteCatalog {
    /// Lends [`Sources::catalog_entries`](achart_palette::Sources::catalog_entries) for
    /// the current scope. Pass the app's accepted live entries, unique by plugin and entry id.
    /// In `@`, with history off or after a clear, only those entries appear.
    ///
    /// The returned slice is also the lookup for a picked plugin and entry id. Pass the
    /// selected entry and timeframe to [`Host::open_entry`] for the usual schema checks.
    pub fn entries<'a>(
        &'a mut self,
        history: &PaletteHistoryFile,
        scope: Option<Scope>,
        live: &'a [CatalogEntry],
    ) -> &'a [CatalogEntry] {
        if scope == Some(Scope::Symbols) || !history.is_enabled() || !self.current(history) {
            return live;
        }
        // The index is sorted by (plugin, entry id). Restore only the slots the previous
        // live page shadowed, then append live-only entries after the sorted prefix.
        self.entries.truncate(self.indexed);
        for (slot, entry) in self.replaced.drain(..) {
            if let Some(old) = self.entries.get_mut(slot) {
                *old = entry;
            }
        }
        let mut seen = BTreeSet::new();
        for entry in live {
            if !seen.insert(key(entry)) {
                continue;
            }
            if let Some(index) = self.entries.get_mut(..self.indexed)
                && let Ok(slot) = index.binary_search_by(|old| key(old).cmp(&key(entry)))
                && let Some(old) = index.get_mut(slot)
            {
                self.replaced
                    .push((slot, std::mem::replace(old, entry.clone())));
            } else {
                self.entries.push(entry.clone());
            }
        }
        &self.entries
    }

    fn current(&self, history: &PaletteHistoryFile) -> bool {
        let (Some((generation, loaded)), Some(symbols)) = (&self.generation, &history.symbols)
        else {
            return false;
        };
        Arc::ptr_eq(generation, &symbols.current)
            && *loaded == symbols.loaded
            && symbols.is_current()
    }
}

fn key(entry: &CatalogEntry) -> (&str, &str) {
    (&entry.plugin_id, &entry.entry.id)
}
