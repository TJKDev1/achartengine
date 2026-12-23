//! The shared text shaper follows the window, panel or shell making the call.
//! Only the event loop prepares installed faces, before it hands control to the app.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use achart_draw::text::{Measure, Metrics, Run};
use achart_draw::theme::{FontToken, GenericFamily, Theme, WeightToken};
use achart_draw::{Font, Weight};
use achart_text::FontRegistry;

use super::Host;

/// Only the tokens that affect shaping. Resolved fonts share their family lists.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fonts {
    families: [Font; FontToken::ALL.len()],
    weights: [u16; WeightToken::ALL.len()],
}

impl Fonts {
    pub(crate) fn of(theme: &Theme) -> Self {
        Self {
            families: FontToken::ALL.map(|token| theme.font(token)),
            weights: WeightToken::ALL.map(|token| theme.weight(token.into())),
        }
    }

    fn resolve<'a>(&self, run: &Run<'a>) -> Run<'a> {
        let [ui, mono, axis] = &self.families;
        let [text, label, strong, selected] = self.weights;
        let font = match &run.font {
            Font::Token(FontToken::Ui) => ui,
            Font::Token(FontToken::Mono) => mono,
            Font::Token(FontToken::Axis) => axis,
            Font::Resolved(_) => &run.font,
        };
        let weight = match run.weight {
            Weight::Token(WeightToken::Text) => text,
            Weight::Token(WeightToken::Label) => label,
            Weight::Token(WeightToken::Strong) => strong,
            Weight::Token(WeightToken::Selected) => selected,
            Weight::Number(number) => number,
        };
        Run {
            font: font.clone(),
            weight: Weight::Number(weight),
            ..*run
        }
    }
}

/// Switching between two open windows must not invalidate both layouts on every frame.
pub(super) struct TextMeasurer {
    pub(super) shaper: achart_frontend_wgpu::TextMeasurer,
    active: RefCell<Fonts>,
    themes: RefCell<Vec<Fonts>>,
    // Keep only the last ad hoc theme, even if an app edits a family on each keystroke.
    unlisted: RefCell<Option<Fonts>>,
    /// What a test runs before each measure.
    #[cfg(test)]
    before_measure: RefCell<Option<Box<dyn Fn()>>>,
}

impl TextMeasurer {
    pub(super) fn new() -> Option<Self> {
        Some(Self {
            shaper: achart_frontend_wgpu::TextMeasurer::new().ok()?,
            active: RefCell::new(Fonts::of(&Theme::default())),
            themes: RefCell::default(),
            unlisted: RefCell::default(),
            #[cfg(test)]
            before_measure: RefCell::default(),
        })
    }

    /// Runs `hook` before each measure from now on.
    #[cfg(test)]
    pub(super) fn before_measure(&self, hook: impl Fn() + 'static) {
        *self.before_measure.borrow_mut() = Some(Box::new(hook));
    }

    pub(super) fn enter(self: &Rc<Self>, fonts: &Fonts) -> RestoreFonts {
        RestoreFonts(Rc::clone(self), self.active.replace(fonts.clone()))
    }
}

impl Measure for TextMeasurer {
    fn measure(&self, run: &Run<'_>) -> Metrics {
        #[cfg(test)]
        if let Some(hook) = &*self.before_measure.borrow() {
            hook();
        }
        self.shaper.measure(&self.active.borrow().resolve(run))
    }

    fn generation(&self) -> u64 {
        // A native widget can move between windows. Give each distinct font set a
        // stable cache key until the host changes the collection or the scale.
        let active = self.active.borrow();
        let themes = self.themes.borrow();
        let slot = themes
            .iter()
            .position(|fonts| fonts == &*active)
            .unwrap_or_else(|| {
                let mut last = self.unlisted.borrow_mut();
                if last.as_ref() != Some(&*active) && last.replace(active.clone()).is_some() {
                    self.shaper.next_generation();
                }
                themes.len()
            });
        self.shaper.generation().wrapping_add((slot as u64) << 32)
    }
}

/// A shell call can move the host into a bridge and call a panel in another theme.
#[must_use]
pub(crate) struct RestoreFonts(Rc<TextMeasurer>, Fonts);

impl Drop for RestoreFonts {
    fn drop(&mut self) {
        std::mem::swap(&mut *self.0.active.borrow_mut(), &mut self.1);
    }
}

#[derive(Default)]
pub(super) struct Registries {
    app: Option<Arc<FontRegistry>>,
    current: Option<Arc<FontRegistry>>,
    /// Named, not generic, families that the themes in use ask for and `current` lacks.
    missing: Vec<String>,
    #[cfg(feature = "system-fonts")]
    requests: std::collections::BTreeSet<(String, u16)>,
    #[cfg(feature = "system-fonts")]
    catalog: Option<achart_text::system::Catalog>,
}

impl Registries {
    pub(super) fn new(measurer: Option<&TextMeasurer>) -> Self {
        let app = measurer.map(|measure| measure.shaper.fonts());
        Self {
            current: app.clone(),
            app,
            missing: Vec::new(),
            #[cfg(feature = "system-fonts")]
            requests: std::collections::BTreeSet::new(),
            #[cfg(feature = "system-fonts")]
            catalog: None,
        }
    }
}

impl Host {
    /// Supplies app fonts to the measurer and every window. Call before starting the loop.
    /// Registering any weight takes precedence over installed faces for the entire family.
    /// Register faces on a fresh registry to keep bundled Inter as the fallback.
    pub fn set_fonts(&mut self, fonts: Arc<FontRegistry>) {
        if self
            .fonts
            .app
            .as_ref()
            .is_some_and(|app| Arc::ptr_eq(app, &fonts))
        {
            return;
        }
        if let Some(measure) = &self.measurer {
            measure.themes.borrow_mut().clear();
        }
        #[cfg(feature = "system-fonts")]
        self.fonts.requests.clear();
        self.fonts.missing.clear();
        self.fonts.app = Some(Arc::clone(&fonts));
        self.install_fonts(fonts);
    }

    /// The registry in use, including installed faces prepared for the current themes.
    /// Returns None only when bundled Inter failed to load.
    #[must_use]
    pub fn fonts(&self) -> Option<&Arc<FontRegistry>> {
        self.fonts.current.as_ref()
    }

    /// Font families that a theme in use asks for but that are neither registered nor installed.
    ///
    /// Each spelling appears once: first those from the app's theme, then the windows', then the
    /// charts'. Text falls back to the next family in its theme's font list. An app can show
    /// these beside [`ThemeStack::problems`](crate::ThemeStack::problems).
    ///
    /// Empty until the event loop runs, which updates it before drawing when a theme's fonts
    /// change or after [`set_fonts`](Self::set_fonts). The host looks for installed fonts once,
    /// so a font the user installs later stays listed until the app restarts. The generic names
    /// `ui`, `mono` and `serif` are left out, because the app provides those. Without the
    /// `system-fonts` feature, every family the app didn't register is listed, except Inter.
    #[must_use]
    pub fn missing_families(&self) -> &[String] {
        &self.fonts.missing
    }

    fn install_fonts(&mut self, fonts: Arc<FontRegistry>) {
        if let Some(measure) = &self.measurer {
            measure.shaper.set_fonts(Arc::clone(&fonts));
        }
        self.fonts.current = Some(fonts);
    }

    pub(crate) fn enter_theme(&self, theme: &Theme) -> Option<RestoreFonts> {
        self.measurer
            .as_ref()
            .map(|measure| measure.enter(&Fonts::of(theme)))
    }

    /// Returns the registry for all open renderers on first use or after a change.
    pub(crate) fn follow_fonts<'a>(
        &mut self,
        themes: impl Iterator<Item = &'a Theme> + Clone,
    ) -> Option<&Arc<FontRegistry>> {
        let measure = self.measurer.as_ref()?;
        let requested = themes.clone();
        let fonts = themes.map(Fonts::of);
        if measure.themes.borrow().iter().cloned().eq(fonts.clone()) {
            return None;
        }
        let fonts: Vec<_> = fonts.collect();
        measure.active.replace(fonts.first()?.clone());
        let first = measure.themes.replace(fonts).is_empty() && measure.unlisted.borrow().is_none();
        let generation = self.measure_generation();
        #[cfg(feature = "system-fonts")]
        self.prepare_fonts(requested.clone());
        self.fonts.missing = self.find_missing(requested);
        if !first && self.measure_generation() == generation {
            self.fonts_changed();
        }
        self.fonts()
    }

    fn find_missing<'a>(&self, themes: impl Iterator<Item = &'a Theme>) -> Vec<String> {
        let mut missing = Vec::new();
        let Some(registry) = &self.fonts.current else {
            return missing;
        };
        let selections = themes.flat_map(|theme| {
            // The registry finds an installed face only at a weight it was prepared for, so a
            // fixed 400 could report an installed family as missing.
            let weight = theme.weight(WeightToken::Text.into());
            FontToken::ALL.map(|token| registry.select(theme.families(&token.into()), weight))
        });
        for selection in selections {
            for name in without_generics(selection.missing_families()) {
                if !missing.contains(name) {
                    missing.push(name.clone());
                }
            }
        }
        missing
    }

    #[cfg(feature = "system-fonts")]
    fn prepare_fonts<'a>(&mut self, themes: impl Iterator<Item = &'a Theme>) {
        let Some(app) = &self.fonts.app else { return };
        let mut requests = std::collections::BTreeSet::new();
        for theme in themes {
            request_families(app, theme, &mut requests);
        }
        if requests == self.fonts.requests {
            return;
        }
        let fonts = if requests.is_empty() {
            Arc::clone(app)
        } else {
            let catalog = self
                .fonts
                .catalog
                .get_or_insert_with(achart_text::system::Catalog::discover);
            Arc::new(
                app.with_system_fonts(
                    catalog,
                    requests
                        .iter()
                        .map(|(name, weight)| (name.as_str(), *weight)),
                ),
            )
        };
        self.fonts.requests = requests;
        self.install_fonts(fonts);
    }
}

/// Leaves out the generic names `ui`, `mono` and `serif`.
fn without_generics(families: &[String]) -> impl Iterator<Item = &String> {
    families
        .iter()
        .filter(|name| GenericFamily::from_name(name).is_none())
}

#[cfg(feature = "system-fonts")]
fn request_families(
    app: &FontRegistry,
    theme: &Theme,
    requests: &mut std::collections::BTreeSet<(String, u16)>,
) {
    // Registration wins at every weight, so one lookup finds all unregistered names.
    for token in FontToken::ALL {
        let font = Font::Token(token);
        let selection = app.select(theme.families(&font), 400);
        for name in without_generics(selection.missing_families()) {
            for weight in WeightToken::ALL {
                requests.insert((name.clone(), theme.weight(weight.into())));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::tests::host;
    use crate::tests::empty_folder;
    use achart_draw::theme::{Kind, Layer, Value};
    use achart_text::Inter;

    fn theme(families: &str) -> Theme {
        let mut layer = Layer::new("window");
        layer.set(
            FontToken::Ui,
            Value::parse_for(Kind::Font, families).unwrap(),
        );
        layer.set(
            WeightToken::Text,
            Value::parse_for(Kind::Weight, "700").unwrap(),
        );
        Theme::default().with(layer)
    }

    #[test]
    fn shell_measurement_uses_the_recorded_fonts_then_restores_the_window() {
        let mut host = host(&empty_folder("shell-measure-fonts"));
        let measure = host.measurer.clone().unwrap();
        let window = theme("mono");
        let shell = theme("serif");
        let _window = host.enter_theme(&window);
        assert!(host.enter_shell_theme().is_none());
        host.record_shell_theme(&shell);
        {
            let _shell = host.enter_shell_theme();
            assert_eq!(*measure.active.borrow(), Fonts::of(&shell));
        }
        assert_eq!(*measure.active.borrow(), Fonts::of(&window));
    }

    #[test]
    fn unlisted_themes_do_not_share_cached_widths() {
        let mut host = host(&empty_folder("unlisted-fonts"));
        let before = {
            let _early = host.enter_theme(&theme("Early, ui"));
            host.measurer().generation()
        };
        let base = Theme::default();
        let _registry = host.follow_fonts([&base].into_iter());
        let measure = host.measurer();
        let app = measure.generation();
        assert_ne!(before, app);
        let _first = host.enter_theme(&theme("First, ui"));
        let first = measure.generation();
        assert_ne!(first, app);
        assert_eq!(first, measure.generation());
        {
            let _second = host.enter_theme(&theme("Second, ui"));
            assert_ne!(measure.generation(), first);
        }
        assert_ne!(measure.generation(), first);
    }

    #[test]
    fn each_weight_token_resolves_to_the_themes_own_value() {
        let mut layer = Layer::new("weights");
        for (token, weight) in WeightToken::ALL
            .into_iter()
            .zip(["300", "500", "700", "900"])
        {
            layer.set(token, Value::parse_for(Kind::Weight, weight).unwrap());
        }
        let theme = Theme::default().with(layer.clone());
        layer.set(
            WeightToken::Label,
            Value::parse_for(Kind::Weight, "800").unwrap(),
        );
        let bolder = Theme::default().with(layer);
        let resolved = |theme: &Theme| {
            WeightToken::ALL.map(|token| {
                let run = Run {
                    content: "Hi",
                    size: 12.0,
                    font: FontToken::Ui.into(),
                    weight: token.into(),
                };
                Fonts::of(theme).resolve(&run).weight
            })
        };
        assert_eq!(resolved(&theme), [300, 500, 700, 900].map(Weight::Number));
        assert_eq!(resolved(&bolder), [300, 800, 700, 900].map(Weight::Number));
    }

    #[test]
    fn registered_names_skip_discovery_and_the_shaper_keeps_the_same_registry() {
        let mut host = host(&empty_folder("registered-fonts"));
        let measure = host.measurer.clone().unwrap();
        let base = Theme::default();
        let _first = host.follow_fonts([&base].into_iter());
        let mut registry = FontRegistry::new().unwrap();
        registry.register(
            "Display",
            400,
            GenericFamily::Serif,
            Inter::new().unwrap().prepared().clone(),
        );
        let registry = Arc::new(registry);
        host.set_fonts(Arc::clone(&registry));
        let window = theme("DISPLAY, serif");
        let themes = [&base, &window];
        assert!(Arc::ptr_eq(
            &registry,
            host.follow_fonts(themes.into_iter()).unwrap()
        ));
        assert!(Arc::ptr_eq(&registry, &measure.shaper.fonts()));
        let generation = measure.generation();
        let mut window_generation = None;
        for _ in 0..2 {
            let _window = host.enter_theme(&window);
            assert_ne!(measure.generation(), generation);
            assert_eq!(
                *window_generation.get_or_insert(measure.generation()),
                measure.generation()
            );
            let run = Run {
                content: "Hi",
                size: 12.0,
                font: FontToken::Ui.into(),
                weight: WeightToken::Text.into(),
            };
            let resolved = measure.active.borrow().resolve(&run);
            assert_eq!(resolved.font, window.font(FontToken::Ui));
            assert_eq!(resolved.weight, Weight::Number(700));
            {
                let _shell = host.enter_theme(&base);
                assert_eq!(
                    measure.active.borrow().resolve(&run).font,
                    base.font(FontToken::Ui)
                );
                assert_eq!(measure.active.borrow().resolve(&resolved), resolved);
            }
            assert_eq!(measure.active.borrow().resolve(&run), resolved);
        }
        assert!(host.follow_fonts(themes.into_iter()).is_none());
        assert_eq!(measure.generation(), generation);
        #[cfg(feature = "system-fonts")]
        assert!(host.fonts.catalog.is_none());
    }

    #[test]
    fn missing_families_follow_the_themes_and_registered_fonts() {
        let mut host = host(&empty_folder("missing-families"));
        assert!(host.missing_families().is_empty());
        let base = Theme::default();
        let window = theme("No Such Face, Inter, ui");
        let chart = theme("Nor This One, No Such Face, mono");
        let _registry = host.follow_fonts([&base, &window, &chart].into_iter());
        assert_eq!(
            host.missing_families(),
            ["No Such Face", "Nor This One"],
            "once each in theme order, without the generic mono"
        );

        let mut fonts = FontRegistry::new().unwrap();
        let face = Inter::new().unwrap().prepared().clone();
        fonts.register("No Such Face", 400, GenericFamily::Ui, face);
        host.set_fonts(Arc::new(fonts));
        assert!(host.missing_families().is_empty(), "not checked yet");
        let _registry = host.follow_fonts([&base, &window, &chart].into_iter());
        assert_eq!(
            host.missing_families(),
            ["Nor This One"],
            "No Such Face is now registered"
        );
        let _registry = host.follow_fonts([&base, &window].into_iter());
        assert!(host.missing_families().is_empty(), "the chart is gone");
    }

    #[cfg(feature = "system-fonts")]
    #[test]
    fn an_installed_family_is_not_missing() {
        let mut host = host(&empty_folder("installed-family"));
        let installed = achart_text::system::Catalog::discover();
        // Headless CI may have no fonts at all.
        let Some(name) = installed.faces().iter().find_map(|face| {
            let name = face.families().first()?;
            installed.find(name, 700)?.load().map(|_| name.clone())
        }) else {
            return;
        };
        let window = theme(&format!("{name}, ui"));
        let _registry = host.follow_fonts([&Theme::default(), &window].into_iter());
        assert!(host.missing_families().is_empty(), "{name}");
    }

    #[cfg(feature = "system-fonts")]
    #[test]
    fn installed_faces_supply_the_same_metrics_as_the_prepared_registry() {
        let mut host = host(&empty_folder("installed-font-metrics"));
        let base = Theme::default();
        let window = theme("Menlo, Consolas, DejaVu Sans Mono, ui");
        let registry = Arc::clone(host.follow_fonts([&base, &window].into_iter()).unwrap());
        let run = Run {
            content: "iiii",
            size: 20.0,
            font: FontToken::Ui.into(),
            weight: WeightToken::Text.into(),
        };
        let families = window.families(&run.font);
        let catalog = host.fonts.catalog.as_ref().unwrap();
        let expected = host
            .fonts
            .app
            .as_ref()
            .unwrap()
            .select_with_system(families, 700, catalog);
        let prepared = registry.select(families, 700);
        assert_eq!(prepared.missing_families(), expected.missing_families());
        assert_eq!(
            prepared.fonts().first().unwrap().id(),
            expected.fonts().first().unwrap().id()
        );
        let app = host.measurer().measure(&run);
        {
            let _window = host.enter_theme(&window);
            assert_eq!(host.measurer().measure(&run), expected.measure(&run, 1.0));
            // Headless CI can lack all three families.
            if expected.missing_families().len() < 3 {
                let built_in = Inter::semibold().unwrap().measure(&run, 1.0);
                assert_ne!(host.measurer().measure(&run), built_in);
            }
        }
        assert_eq!(host.measurer().measure(&run), app);
    }

    #[cfg(feature = "system-fonts")]
    #[test]
    fn chart_and_window_requests_share_a_catalog_and_drop_obsolete_matches() {
        let mut host = host(&empty_folder("system-font-requests"));
        let base = Theme::default();
        let window = theme("Window Face, ui");
        let chart = theme("Chart Face, mono");
        let themes = [&base, &window, &chart];
        let first = Arc::clone(host.follow_fonts(themes.into_iter()).unwrap());
        let catalog = host.fonts.catalog.as_ref().unwrap().faces().as_ptr();
        assert_eq!(
            host.fonts.requests,
            ["Window Face", "Chart Face"]
                .into_iter()
                .flat_map(|name| [500, 600, 700].map(|weight| (name.to_owned(), weight)))
                .collect()
        );
        assert!(host.follow_fonts(themes.into_iter()).is_none());
        assert!(Arc::ptr_eq(host.fonts().unwrap(), &first));
        let second = host.follow_fonts([&base, &window].into_iter()).unwrap();
        assert!(!Arc::ptr_eq(second, &first));
        assert_eq!(host.fonts.requests.len(), 3);
        assert_eq!(
            host.fonts.catalog.as_ref().unwrap().faces().as_ptr(),
            catalog
        );
        let _restored = host.follow_fonts([&base].into_iter());
        assert!(Arc::ptr_eq(
            host.fonts().unwrap(),
            host.fonts.app.as_ref().unwrap()
        ));
    }
}
