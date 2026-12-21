use std::collections::{BTreeMap, BTreeSet};

use achart_draw::theme::GenericFamily;

use crate::{Inter, PreparedFont};

/// App fonts in registration order, starting with bundled Inter Regular.
#[derive(Debug)]
pub struct FontRegistry {
    entries: Vec<Entry>,
}

#[derive(Debug)]
struct Entry {
    family: String,
    weight: u16,
    generic: GenericFamily,
    font: PreparedFont,
}

/// An owned snapshot of the fonts to try for one family list and weight.
///
/// Share this selection between measurement and drawing. Later registrations and
/// changes to installed files cannot change the selected instances.
#[derive(Clone, Debug)]
pub struct FontSelection {
    fonts: Vec<PreparedFont>,
    missing: Vec<String>,
}

impl FontRegistry {
    /// Starts with Inter Regular registered as `ui` at weight 400.
    ///
    /// Returns `None` only if the bundled font cannot be opened.
    #[must_use]
    pub fn new() -> Option<Self> {
        let mut registry = Self {
            entries: Vec::new(),
        };
        registry.register(
            "Inter",
            400,
            GenericFamily::Ui,
            Inter::new()?.prepared().clone(),
        );
        Some(registry)
    }

    /// Adds one prepared instance. Family names compare in Unicode lowercase.
    ///
    /// Use the face’s numeric weight (400 for regular). Weights are not rounded or clamped.
    /// Earlier registrations win ties, including the built-in Inter at weight 400.
    pub fn register(
        &mut self,
        family: &str,
        weight: u16,
        generic: GenericFamily,
        font: PreparedFont,
    ) {
        self.entries.push(Entry {
            family: family.to_lowercase(),
            weight,
            generic,
            font,
        });
    }

    /// Selects from registered fonts alone, even when `system-fonts` is enabled.
    ///
    /// Pass the families and numeric weight from the draw theme. Named families
    /// contribute their closest CSS weight. A generic name contributes one such
    /// match per registered family in first registration order.
    #[must_use]
    pub fn select(&self, families: &[String], weight: u16) -> FontSelection {
        self.resolve(families, weight, |_| None)
    }

    /// Like [`Self::select`], consulting installed fonts only for unregistered names.
    ///
    /// Generic families use only explicit registrations, including bundled Inter.
    /// Call at setup: the first match for each installed face reads its file.
    /// The catalog reuses successful loads until the next discovery.
    #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
    #[must_use]
    pub fn select_with_system(
        &self,
        families: &[String],
        weight: u16,
        catalog: &crate::system::Catalog,
    ) -> FontSelection {
        self.resolve(families, weight, |name| catalog.prepared(name, weight))
    }

    fn resolve(
        &self,
        families: &[String],
        weight: u16,
        installed: impl Fn(&str) -> Option<PreparedFont>,
    ) -> FontSelection {
        let mut selection = FontSelection {
            fonts: Vec::new(),
            missing: Vec::new(),
        };
        for name in families {
            if let Some(generic) = GenericFamily::from_name(name) {
                let matches = self.generic_matches(generic, weight);
                if matches.is_empty() {
                    selection.missing.push(name.clone());
                }
                selection
                    .fonts
                    .extend(matches.into_iter().map(|entry| entry.font.clone()));
            } else if let Some(font) = self
                .closest(&name.to_lowercase(), weight)
                .or_else(|| installed(name))
            {
                selection.fonts.push(font);
            } else {
                selection.missing.push(name.clone());
            }
        }
        selection
            .fonts
            .extend(self.entries.iter().map(|entry| entry.font.clone()));
        let mut seen = BTreeSet::new();
        selection.fonts.retain(|font| seen.insert(font.id()));
        selection
    }

    fn generic_matches(&self, generic: GenericFamily, weight: u16) -> Vec<&Entry> {
        let mut best = BTreeMap::<&str, &Entry>::new();
        let mut order = Vec::new();
        for entry in self.entries.iter().filter(|entry| entry.generic == generic) {
            let family = entry.family.as_str();
            let current = best.entry(family).or_insert_with(|| {
                order.push(family);
                entry
            });
            if weight_rank(weight, entry.weight) < weight_rank(weight, current.weight) {
                *current = entry;
            }
        }
        order
            .into_iter()
            .filter_map(|family| best.remove(family))
            .collect()
    }

    fn closest(&self, family: &str, weight: u16) -> Option<PreparedFont> {
        self.entries
            .iter()
            .filter(|entry| entry.family == family)
            .min_by_key(|entry| weight_rank(weight, entry.weight))
            .map(|entry| entry.font.clone())
    }
}

impl FontSelection {
    /// Family matches in preference order, then all remaining registered instances
    /// in registration order. Each [`crate::FontId`] occurs once, including Inter.
    #[must_use]
    pub fn fonts(&self) -> &[PreparedFont] {
        &self.fonts
    }

    /// Warnings for named or generic families that could not be found or loaded, in request order.
    #[must_use]
    pub fn missing_families(&self) -> &[String] {
        &self.missing
    }
}

// CSS Fonts searches toward lighter weights below 400 and heavier weights above 500.
// Between 400 and 500 it tries heavier weights through 500 before looking below the request.
pub(crate) fn weight_rank(requested: u16, available: u16) -> (u8, u16) {
    let group = match requested {
        0..400 => u8::from(available > requested),
        400..=500 if available > 500 => 2,
        _ => u8::from(available < requested),
    };
    (group, requested.abs_diff(available))
}
