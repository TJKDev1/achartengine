//! The theme as app settings, which the user switches at run time (ADR 0056, ADR 0060).
//!
//! The app puts [`APPEARANCE`] in its settings schema, so the theme, the overlays and the mode are
//! saved with the rest of its [`Preferences`](crate::Preferences) and shown on its settings page.
//! It reads them with [`Appearance::from_settings`], builds a [`ThemeStack`] from them and the
//! theme files, and returns the stack's theme from [`App::theme`](crate::App::theme) or
//! [`MultiWindowApp::theme`](crate::MultiWindowApp::theme), which every window draws with from its
//! next frame on. Draw commands carry tokens, so switching redraws without running a node.

mod list;
pub(crate) mod saved;
mod stack;

use achart_abi::Settings;
use achart_draw::theme::{BuiltIn, Mode};
use achart_host::settings_schema::{StaticChoice, StaticField, StaticGroup};

use crate::{Preferences, PreferencesError};

pub use self::list::{FolderProblem, ListedTheme, ThemeList, ThemeOrigin};
pub use self::stack::{
    BundledThemes, FileProblem, MAX_BASES, MAX_OVERLAYS, THEME_FILE, THEMES_FOLDER, ThemeFiles,
    ThemeOptions, ThemeProblem, ThemeSource, ThemeStack,
};

/// The name of the app setting that holds the theme's name: `default`, or the name of a theme
/// file in the [themes folder](THEMES_FOLDER).
pub const THEME_SETTING: &str = "theme";

/// The name of the app setting that holds the overlays' names, separated by spaces, the lowest
/// first: `color-blind`, or the names of theme files in the [themes folder](THEMES_FOLDER).
pub const OVERLAYS_SETTING: &str = "overlays";

/// The name of the app setting that holds the mode: `light`, `dark` or `system`.
pub const MODE_SETTING: &str = "mode";

/// The choices for [`MODE_SETTING`].
const MODE_CHOICES: [StaticChoice; 3] = [
    StaticChoice {
        value: "system",
        label: "System",
    },
    StaticChoice {
        value: "light",
        label: "Light",
    },
    StaticChoice {
        value: "dark",
        label: "Dark",
    },
];

/// The three appearance fields (theme, overlays and mode) with `default_theme` as the theme
/// field's default, for an app that puts its own bundled default theme in its settings schema
/// instead of [`APPEARANCE`]'s `default`.
#[must_use]
pub const fn appearance_fields(default_theme: &'static str) -> [StaticField; 3] {
    [
        StaticField::text(THEME_SETTING, "Theme", default_theme),
        StaticField::text(OVERLAYS_SETTING, "Overlays", ""),
        StaticField::choice(MODE_SETTING, "Mode", "system", &MODE_CHOICES),
    ]
}

const DEFAULT_APPEARANCE_FIELDS: [StaticField; 3] = appearance_fields(DEFAULT_THEME);

/// A settings group with the theme, the overlays and the mode, for the app's settings schema. The
/// default is the built-in theme in the system's mode, with no overlay.
///
/// The theme and the overlays are text, since they name theme files the user adds; an app shows
/// its own picker for them. An app with a bundled default theme can build its own [`StaticGroup`]
/// from [`appearance_fields`], or keep this group and let [`ThemeFiles::appearance`] and
/// [`ThemeStack::build`] resolve `default` to its bundled default.
pub const APPEARANCE: StaticGroup = StaticGroup::inputs("Appearance", &DEFAULT_APPEARANCE_FIELDS);

/// The name of the engine's built-in theme.
const DEFAULT_THEME: &str = "default";

/// The theme, overlays and mode the user picked, as [`APPEARANCE`] saves them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Appearance {
    /// `default`, or the name of a theme file.
    pub theme: String,
    /// The overlays, the lowest first: `color-blind`, or the names of theme files.
    pub overlays: Vec<String>,
    /// Light, dark, or the operating system's.
    pub mode: ModeSetting,
}

impl Default for Appearance {
    /// The built-in theme in the system's mode, with no overlay.
    fn default() -> Self {
        Self {
            theme: DEFAULT_THEME.to_owned(),
            overlays: Vec::new(),
            mode: ModeSetting::System,
        }
    }
}

impl Appearance {
    /// The appearance `settings` hold, with the default for each setting they lack.
    ///
    /// Settings saved before ADR 0060 have only `theme`, set to `light`, `dark` or
    /// `color-blind`. They read as the theme `default` in that mode, and `color-blind` as
    /// `default` with the `color-blind` overlay under the others, in light mode. A mode of
    /// `light` or `dark` saved beside such a theme wins over the theme's, as the user picked it
    /// after; `system`, the default, can't be told from a mode never saved, so it gives way.
    /// [`write`](Self::write) replaces the old theme, so this happens once.
    #[must_use]
    pub fn from_settings(settings: &Settings) -> Self {
        let mut appearance = Self {
            theme: settings
                .str(THEME_SETTING)
                .unwrap_or(DEFAULT_THEME)
                .to_owned(),
            overlays: settings
                .str(OVERLAYS_SETTING)
                .unwrap_or_default()
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
            mode: settings
                .str(MODE_SETTING)
                .ok()
                .and_then(ModeSetting::from_name)
                .unwrap_or_default(),
        };
        let old = BuiltIn::from_name(&appearance.theme);
        if let Some(BuiltIn::Light | BuiltIn::Dark | BuiltIn::ColorBlind) = old {
            DEFAULT_THEME.clone_into(&mut appearance.theme);
        }
        let unpicked = appearance.mode == ModeSetting::System;
        match old {
            Some(BuiltIn::Light) if unpicked => appearance.mode = ModeSetting::Light,
            Some(BuiltIn::Dark) if unpicked => appearance.mode = ModeSetting::Dark,
            Some(BuiltIn::ColorBlind) => {
                if unpicked {
                    appearance.mode = ModeSetting::Light;
                }
                let color_blind = BuiltIn::ColorBlind.name();
                if !appearance.overlays.iter().any(|name| name == color_blind) {
                    appearance.overlays.insert(0, color_blind.to_owned());
                }
            }
            Some(BuiltIn::Light | BuiltIn::Dark | BuiltIn::Default) | None => {}
        }
        appearance
    }

    /// `settings` with the appearance in place of the one they held, to save with
    /// [`Preferences::set_app`](crate::Preferences::set_app).
    #[must_use]
    pub fn write(&self, settings: Settings) -> Settings {
        settings
            .with(THEME_SETTING, self.theme.as_str())
            .with(OVERLAYS_SETTING, self.overlays.join(" "))
            .with(MODE_SETTING, self.mode.name())
    }

    /// Takes the saved theme, overlays and mode out of `preferences` in one save, so the app's
    /// defaults apply again while every other preference and every user theme file stay as they
    /// are. Nothing is written if none of the three was saved.
    ///
    /// # Errors
    ///
    /// [`PreferencesError::Io`] if the preferences file can't be read or written or changed into
    /// one with damaged lines, [`PreferencesError::Version`] for an unsupported file version, or
    /// [`PreferencesError::TooLarge`] if the file on disk or the proposed save exceeds
    /// [`Preferences::MAX_BYTES`]. Nothing changes then.
    pub fn reset(preferences: &mut Preferences) -> Result<(), PreferencesError> {
        preferences.reset_app_values(&[THEME_SETTING, OVERLAYS_SETTING, MODE_SETTING])
    }
}

/// The mode the user picked: light, dark, or whichever the operating system shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ModeSetting {
    /// Light mode.
    Light,
    /// Dark mode.
    Dark,
    /// The operating system's mode, which follows it when it changes.
    #[default]
    System,
}

impl ModeSetting {
    /// Every mode setting.
    pub const ALL: [Self; 3] = [Self::Light, Self::Dark, Self::System];

    /// The setting's value: `light`, `dark` or `system`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::System => "system",
        }
    }

    /// The mode setting called `name`, if there is one.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.name() == name)
    }

    /// The mode to draw in when the operating system shows `system`.
    #[must_use]
    pub const fn mode(self, system: Mode) -> Mode {
        match self {
            Self::Light => Mode::Light,
            Self::Dark => Mode::Dark,
            Self::System => system,
        }
    }
}

#[cfg(test)]
mod tests;
