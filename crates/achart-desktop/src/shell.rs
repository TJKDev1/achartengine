//! The shell as an app setting, which the user switches at run time (ADR 0056, ADR 0064).
//!
//! The app puts [`SHELL`] (or a group built with [`shell_field`]) in its settings schema so the
//! chosen shell plugin id, or empty for `"None"`, saves with the rest of its
//! [`Preferences`](crate::Preferences). It reads the choice with [`ShellChoice::from_settings`],
//! swaps shells on [`Host`](crate::Host) with [`Host::swap_shell`](crate::Host::swap_shell), and
//! persists changes reported by [`ShellEffect::ShellChanged`](crate::ShellEffect::ShellChanged).

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use achart_abi::Settings;
use achart_draw::theme::Theme;
use achart_host::settings_schema::{SettingsSchema, StaticField, StaticGroup};
use achart_host::{Commands, ShellActions};

use crate::keymap::Keymap;
use crate::{Preferences, PreferencesError};

/// The name of the app setting that holds the chosen shell's plugin id, or `""` for `"None"`.
pub const SHELL_SETTING: &str = "shell";

/// The shell setting field with `default_shell` as its default (`""` for `"None"`), for an app
/// whose bundled default is a shell plugin rather than `"None"`.
#[must_use]
pub const fn shell_field(default_shell: &'static str) -> StaticField {
    StaticField::text(SHELL_SETTING, "Shell", default_shell)
}

const DEFAULT_SHELL_FIELDS: [StaticField; 1] = [shell_field("")];

/// A settings group holding [`SHELL_SETTING`] with `"None"` (`""`) as the default, for the app's
/// settings schema (ADR 0056, ADR 0064).
///
/// The field is text since it names an installed shell plugin id, or `""` for `"None"`. An app
/// shows its own shell picker (or the host's plain-window `Shells` menu) rather than a raw text
/// box.
pub const SHELL: StaticGroup = StaticGroup::inputs("Shell", &DEFAULT_SHELL_FIELDS);

/// Which shell the user picked: `"None"` (plain window with host bar) or a shell plugin's id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ShellChoice {
    /// No shell runs; every window shows the plain window with its host bar and no failure notice.
    #[default]
    None,
    /// The shell plugin with this id runs and arranges every window.
    Plugin(String),
}

impl ShellChoice {
    /// The shell choice `settings` hold, or [`ShellChoice::None`] if unset or empty.
    #[must_use]
    pub fn from_settings(settings: &Settings) -> Self {
        settings
            .str(SHELL_SETTING)
            .map_or(Self::None, Self::from_value)
    }

    /// Parses a setting value: blank or whitespace is [`ShellChoice::None`], any other text is a
    /// plugin id.
    #[must_use]
    pub fn from_value(value: &str) -> Self {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            Self::None
        } else {
            Self::Plugin(trimmed.to_owned())
        }
    }

    /// The setting value written to [`Settings`]: `""` for [`None`](Self::None), or the plugin id.
    #[must_use]
    pub fn value(&self) -> &str {
        match self {
            Self::None => "",
            Self::Plugin(id) => id.as_str(),
        }
    }

    /// The chosen plugin id, or `None` for [`ShellChoice::None`].
    #[must_use]
    pub fn as_plugin(&self) -> Option<&str> {
        match self {
            Self::None => None,
            Self::Plugin(id) => Some(id.as_str()),
        }
    }

    /// `settings` with this choice written under [`SHELL_SETTING`].
    #[must_use]
    pub fn write(&self, settings: Settings) -> Settings {
        settings.with(SHELL_SETTING, self.value())
    }

    /// Saves this choice into `preferences` under `schema`, leaving every other setting untouched.
    ///
    /// # Errors
    ///
    /// As [`Preferences::set_app_value`].
    pub fn save(
        &self,
        preferences: &mut Preferences,
        schema: &SettingsSchema,
    ) -> Result<(), PreferencesError> {
        preferences.set_app_value(schema, SHELL_SETTING, self.value())
    }

    /// Takes the saved shell setting out of `preferences`, so the app's default applies again.
    ///
    /// # Errors
    ///
    /// [`PreferencesError::Io`] if the preferences file can't be written.
    pub fn reset(preferences: &mut Preferences) -> Result<(), PreferencesError> {
        preferences.reset_app_value(SHELL_SETTING)
    }
}

/// What the host sends a shell as it starts, restarts or swaps in (ADR 0064).
pub struct ShellContext<'a> {
    /// The app's theme, sent right after Start.
    pub theme: &'a Theme,
    /// The app's own commands, filtered by [`reserved`](Self::reserved) for Installed.
    pub app: &'a Commands,
    /// The keymap whose chords Installed lists for each command.
    pub keymap: &'a Keymap,
    /// The app's reserved command ids, left out of Installed so the shell can't run them.
    pub reserved: &'a [&'a str],
    /// Custom actions for the shell's host calls, or `None` to route them through
    /// [`Windows`](crate::Windows).
    pub actions: Option<Rc<RefCell<dyn ShellActions>>>,
}

impl<'a> ShellContext<'a> {
    /// Context for starting or swapping a shell whose host calls act on
    /// [`Windows`](crate::Windows).
    #[must_use]
    pub const fn new(
        theme: &'a Theme,
        app: &'a Commands,
        keymap: &'a Keymap,
        reserved: &'a [&'a str],
    ) -> Self {
        Self {
            theme,
            app,
            keymap,
            reserved,
            actions: None,
        }
    }

    /// Routes the shell's host calls to custom `actions` instead of [`Windows`](crate::Windows).
    #[must_use]
    pub fn with_actions(mut self, actions: Rc<RefCell<dyn ShellActions>>) -> Self {
        self.actions = Some(actions);
        self
    }
}

impl fmt::Debug for ShellContext<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShellContext")
            .field("reserved", &self.reserved)
            .field("has_actions", &self.actions.is_some())
            .finish_non_exhaustive()
    }
}
