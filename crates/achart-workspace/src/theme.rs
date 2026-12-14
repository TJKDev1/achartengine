//! A window's or a chart's theme layer as a settings layer of the graph (ADR 0060, ADR 0066).

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use achart_abi::{Setting, Settings, SettingsCodec, TooLarge};
use achart_core::{LayerScope, SettingsLayer, WindowId};
use achart_view::ChartId;

use crate::SavedTheme;

/// The plugin id in a theme layer's key. No plugin can take it: `achart.` ids are the engine's.
pub const THEME_PLUGIN: &str = "achart.theme";

/// The settings version a theme layer's values are written for. A layer of another version is
/// from another engine: [`SavedTheme::from_layer`] doesn't read it, and a host keeps it as it
/// is.
pub const THEME_LAYER_VERSION: u32 = 1;

/// The most bytes a theme layer's values take: 64 KiB, the limit a host's resolver reads every
/// settings layer up to (`achart_host::MAX_LAYER_BYTES`). A host refuses to set a larger one, a
/// read refuses a `theme` member that would make one, and [`SavedTheme::from_layer`] doesn't
/// read one.
pub const MAX_THEME_LAYER_BYTES: usize = 64 * 1024;

/// What a theme layer is for: a window or a chart of the graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ThemeScope {
    /// A window, whose layer lies under its charts'.
    Window(WindowId),
    /// A chart.
    Chart(ChartId),
}

impl ThemeScope {
    /// The key the graph keeps the layer under, as ADR 0062 makes keys: netstrings of the plugin
    /// [`THEME_PLUGIN`], the scope's kind, its id in decimal and the variant `all`. Window 3's
    /// is `12:achart.theme,6:window,1:3,3:all,`.
    #[must_use]
    pub fn key(self) -> Vec<u8> {
        let (kind, id) = self.kind_and_id();
        let mut key = Vec::new();
        for part in [THEME_PLUGIN, kind, &id.to_string(), "all"] {
            key.extend_from_slice(part.len().to_string().as_bytes());
            key.push(b':');
            key.extend_from_slice(part.as_bytes());
            key.push(b',');
        }
        key
    }

    /// The scope the graph keeps the layer under, so removing the window or the chart takes it.
    #[must_use]
    pub const fn layer_scope(self) -> LayerScope {
        match self {
            Self::Window(window) => LayerScope::Window(window),
            Self::Chart(chart) => LayerScope::Chart(chart),
        }
    }

    /// The scope's kind, `window` or `chart`, and its id.
    const fn kind_and_id(self) -> (&'static str, u64) {
        match self {
            Self::Window(window) => ("window", window.0),
            Self::Chart(chart) => ("chart", chart.0),
        }
    }
}

/// `window 3` or `chart 3`.
impl fmt::Display for ThemeScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (kind, id) = self.kind_and_id();
        write!(f, "{kind} {id}")
    }
}

/// The parts of a theme layer, each a prefix of the names in its values.
const PARTS: [&str; 3] = ["values", "light", "dark"];

impl SavedTheme {
    /// The settings layer that holds this theme for `scope`, at [`THEME_LAYER_VERSION`]. Its
    /// values are one string for each token: `values/<name>` for both modes, and
    /// `light/<name>` and `dark/<name>` for one, such as `dark/color.up`. The part ends at the
    /// first `/`, so a plugin token's name, which holds `/`, reads back whole.
    ///
    /// # Errors
    ///
    /// [`TooLarge`] if a name or a value takes more than `u32::MAX` bytes.
    pub fn layer(&self, scope: ThemeScope) -> Result<SettingsLayer, TooLarge> {
        let mut settings = Settings::new();
        for (part, values) in PARTS.into_iter().zip(self.parts()) {
            for (name, value) in values {
                settings = settings.with(format!("{part}/{name}"), value.as_str());
            }
        }
        Ok(SettingsLayer {
            scope: scope.layer_scope(),
            version: THEME_LAYER_VERSION,
            values: settings.encode()?,
        })
    }

    /// The theme `layer` holds for `scope`, as [`layer`](Self::layer) writes it, or `None` if
    /// it isn't one this engine reads: its scope isn't `scope`'s, its version isn't
    /// [`THEME_LAYER_VERSION`], its values take more than [`MAX_THEME_LAYER_BYTES`] or don't
    /// decode, or one of them isn't a string or has a part other than `values`, `light` or
    /// `dark`, as from a newer engine. A host keeps such a layer as it is.
    #[must_use]
    pub fn from_layer(layer: &SettingsLayer, scope: ThemeScope) -> Option<Self> {
        if layer.scope != scope.layer_scope()
            || layer.version != THEME_LAYER_VERSION
            || layer.values.len() > MAX_THEME_LAYER_BYTES
        {
            return None;
        }
        let settings = Settings::decode(&layer.values).ok()?;
        let mut theme = Self::new();
        for (name, value) in settings.iter() {
            let (part, token) = name.split_once('/')?;
            let Setting::Str(value) = value else {
                return None;
            };
            let values = match part {
                "values" => &mut theme.values,
                "light" => &mut theme.light,
                "dark" => &mut theme.dark,
                _ => return None,
            };
            values.insert(token.into(), value.clone());
        }
        Some(theme)
    }

    /// The parts in the order of [`PARTS`].
    fn parts(&self) -> [&BTreeMap<String, String>; 3] {
        [&self.values, &self.light, &self.dark]
    }
}
