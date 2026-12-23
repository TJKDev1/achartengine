use std::collections::{BTreeMap, BTreeSet};

use achart_draw::theme::GenericFamily;

use crate::{Inter, PreparedFont};

/// Bundled Inter, app registrations and optional installed faces for named requests.
#[derive(Debug)]
pub struct FontRegistry {
    entries: Vec<Entry>,
    #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
    system: BTreeMap<(String, u16), PreparedFont>,
}

#[derive(Clone, Debug)]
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
    /// Starts with Inter Regular at weight 400, Medium at 500 and SemiBold at 600, all as `ui`.
    ///
    /// Returns `None` only if a built-in font cannot be opened.
    #[must_use]
    pub fn new() -> Option<Self> {
        let mut registry = Self {
            entries: Vec::new(),
            #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
            system: BTreeMap::new(),
        };
        for (weight, face) in [
            (400, Inter::new()?),
            (500, Inter::medium()?),
            (600, Inter::semibold()?),
        ] {
            registry.register("Inter", weight, GenericFamily::Ui, face.prepared().clone());
        }
        Some(registry)
    }

    /// Adds one prepared instance. Family names compare in Unicode lowercase.
    ///
    /// Use the face’s numeric weight (400 for regular). Weights are not rounded or clamped.
    /// Earlier registrations win ties, including the built-in Inter at weights 400, 500 and 600.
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

    /// Copies the registrations and replaces all installed matches with those requested.
    ///
    /// Call at setup. The catalog reads each matching face on first use. Registered
    /// families (including Inter) take precedence at every weight. Generic names
    /// use registrations alone. Unknown or unreadable faces stay missing.
    ///
    /// Each installed match applies only to its requested name (in Unicode lowercase)
    /// and requested weight, even if the catalog chose a different weight.
    #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
    #[must_use]
    pub fn with_system_fonts<'a>(
        &self,
        catalog: &crate::system::Catalog,
        requests: impl IntoIterator<Item = (&'a str, u16)>,
    ) -> Self {
        let mut system = BTreeMap::new();
        for (name, weight) in requests {
            let family = name.to_lowercase();
            if GenericFamily::from_name(name).is_some()
                || self.entries.iter().any(|entry| entry.family == family)
            {
                continue;
            }
            if let Some(font) = catalog.prepared(name, weight) {
                system.insert((family, weight), font);
            }
        }
        Self {
            entries: self.entries.clone(),
            system,
        }
    }

    /// Selects from registrations and prepared installed matches without reading files.
    ///
    /// Pass the families and numeric weight from the draw theme. Named families
    /// contribute their closest CSS weight. A generic name contributes one such
    /// match per registered family in first registration order.
    #[must_use]
    pub fn select(&self, families: &[String], weight: u16) -> FontSelection {
        #[cfg(all(feature = "system-fonts", not(target_family = "wasm")))]
        let installed = |name| self.system.get(&(name, weight)).cloned();
        #[cfg(not(all(feature = "system-fonts", not(target_family = "wasm"))))]
        let installed = |_| None;
        self.resolve(families, weight, installed)
    }

    /// Like [`Self::select`], using this catalog for unregistered names instead of saved matches.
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
        self.resolve(families, weight, |name| catalog.prepared(&name, weight))
    }

    fn resolve(
        &self,
        families: &[String],
        weight: u16,
        installed: impl Fn(String) -> Option<PreparedFont>,
    ) -> FontSelection {
        let mut selection = FontSelection {
            fonts: Vec::new(),
            missing: Vec::new(),
        };
        for name in families {
            if let Some(generic) = GenericFamily::from_name(name) {
                let matches = self.family_matches(Some(generic), weight);
                if matches.is_empty() {
                    selection.missing.push(name.clone());
                }
                selection
                    .fonts
                    .extend(matches.into_iter().map(|entry| entry.font.clone()));
                continue;
            }
            let family = name.to_lowercase();
            if let Some(font) = self.closest(&family, weight).or_else(|| installed(family)) {
                selection.fonts.push(font);
            } else {
                selection.missing.push(name.clone());
            }
        }
        for entry in self.family_matches(None, weight) {
            selection.fonts.push(entry.font.clone());
        }
        // A different weight may cover a glyph that the closest face lacks.
        selection
            .fonts
            .extend(self.entries.iter().map(|entry| entry.font.clone()));
        let mut seen = BTreeSet::new();
        selection.fonts.retain(|font| seen.insert(font.id()));
        selection
    }

    fn family_matches(&self, generic: Option<GenericFamily>, weight: u16) -> Vec<&Entry> {
        let mut best = BTreeMap::<&str, &Entry>::new();
        let mut order = Vec::new();
        for entry in self
            .entries
            .iter()
            .filter(|entry| generic.is_none_or(|group| entry.generic == group))
        {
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
    /// Requested matches first, then the closest weight of each registered family
    /// in first registration order, then remaining faces in registration order.
    /// Each [`crate::FontId`] occurs once, including Inter.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FontId, INTER};

    fn instance() -> PreparedFont {
        PreparedFont::new(skrifa::Font::new(INTER, 0).unwrap())
    }

    fn ids(selection: &FontSelection) -> Vec<FontId> {
        selection.fonts().iter().map(PreparedFont::id).collect()
    }

    #[test]
    fn generic_matches_only_its_group_in_first_family_order() {
        let mut registry = FontRegistry::new().unwrap();
        let light = instance();
        let other = instance();
        let serif = instance();
        let bold = instance();
        let tied = instance();
        registry.register("Zulu", 300, GenericFamily::Mono, light.clone());
        registry.register("Alpha", 400, GenericFamily::Mono, other.clone());
        registry.register("Zulu", 600, GenericFamily::Serif, serif.clone());
        registry.register("ZULU", 700, GenericFamily::Mono, bold.clone());
        registry.register("Zulu", 700, GenericFamily::Mono, tied.clone());

        let selected = registry.select(&["mono".into()], 600);
        assert!(selected.missing_families().is_empty());
        assert_eq!(
            ids(&selected),
            [
                bold.id(),
                other.id(),
                FontId::INTER_SEMIBOLD,
                serif.id(),
                FontId::INTER,
                FontId::INTER_MEDIUM,
                light.id(),
                tied.id()
            ]
        );
    }

    #[test]
    fn names_choose_the_first_css_match_before_remaining_registrations() {
        let mut registry = FontRegistry::new().unwrap();
        let regular = instance();
        let bold = instance();
        let tied = instance();
        registry.register("École", 400, GenericFamily::Ui, regular.clone());
        registry.register("École", 800, GenericFamily::Ui, bold.clone());
        registry.register("École", 800, GenericFamily::Ui, tied.clone());
        registry.register("Alias", 800, GenericFamily::Mono, bold.clone());
        let selected = registry.select(
            &["éCOLE".into(), "Alias".into(), "Inter".into(), "ui".into()],
            600,
        );
        assert!(selected.missing_families().is_empty());
        assert_eq!(
            ids(&selected),
            [
                bold.id(),
                FontId::INTER_SEMIBOLD,
                FontId::INTER,
                FontId::INTER_MEDIUM,
                regular.id(),
                tied.id()
            ]
        );
    }

    #[test]
    fn fallback_preserves_family_order_and_matches_weight_within_each_family() {
        let mut registry = FontRegistry::new().unwrap();
        let bold = instance();
        let other = instance();
        let regular = instance();
        registry.register("Zulu", 700, GenericFamily::Serif, bold.clone());
        registry.register("Alpha", 400, GenericFamily::Mono, other.clone());
        registry.register("Zulu", 400, GenericFamily::Serif, regular.clone());
        let families = ["ui".into()];
        assert_eq!(
            ids(&registry.select(&families, 400)),
            [
                FontId::INTER,
                regular.id(),
                other.id(),
                FontId::INTER_MEDIUM,
                FontId::INTER_SEMIBOLD,
                bold.id()
            ]
        );
        assert_eq!(
            ids(&registry.select(&families, 600)),
            [
                FontId::INTER_SEMIBOLD,
                bold.id(),
                other.id(),
                FontId::INTER,
                FontId::INTER_MEDIUM,
                regular.id()
            ]
        );
    }

    #[test]
    fn missing_generics_and_names_warn_in_request_order() {
        let registry = FontRegistry::new().unwrap();
        let selected = registry.select(
            &[
                "Inter".into(),
                "mono".into(),
                "Unknown".into(),
                "serif".into(),
                "ui".into(),
            ],
            400,
        );
        assert_eq!(selected.missing_families(), ["mono", "Unknown", "serif"]);
        assert_eq!(
            ids(&selected),
            [FontId::INTER, FontId::INTER_MEDIUM, FontId::INTER_SEMIBOLD]
        );
    }

    #[test]
    fn any_weight_draws_in_the_closest_built_in_face() {
        let registry = FontRegistry::new().unwrap();
        for (weight, face) in [
            (100, FontId::INTER),
            (400, FontId::INTER),
            (500, FontId::INTER_MEDIUM),
            (501, FontId::INTER_SEMIBOLD),
            (600, FontId::INTER_SEMIBOLD),
            (900, FontId::INTER_SEMIBOLD),
        ] {
            for family in ["Inter", "ui", "Unknown"] {
                let selected = registry.select(&[family.into()], weight);
                assert_eq!(ids(&selected).first(), Some(&face), "{family} at {weight}");
            }
        }
    }

    #[test]
    fn an_app_can_add_other_weights_of_inter() {
        let mut registry = FontRegistry::new().unwrap();
        let bold = instance();
        registry.register("Inter", 700, GenericFamily::Ui, bold.clone());
        registry.register("Inter", 500, GenericFamily::Ui, instance());
        let first = |weight| ids(&registry.select(&["ui".into()], weight))[0];
        assert_eq!(first(700), bold.id());
        assert_eq!(first(600), FontId::INTER_SEMIBOLD);
        assert_eq!(first(500), FontId::INTER_MEDIUM, "the built-in face wins");
    }
}
