//! Which command a key press runs: the app's and the plugins' keybindings, with the user's
//! changes on top (ADR 0056).
//!
//! The app declares its own commands as a [`Commands`], the type a plugin's `achart.commands`
//! section decodes to (ADR 0052), and [`Bus::commands`] lists the plugins'. A [`Keymap`] built
//! from both and the user's [`KeyOverrides`] says which command each chord runs, and
//! [`Keymap::press`] runs the one a key press matches: a plugin's through [`Bus::invoke`], and
//! the app's by handing it back to the app.
//!
//! When two keybindings claim one chord, the user's override wins, then the app's keybinding,
//! then the plugin whose id comes first in byte order. [`Keymap::shadowed`] lists the
//! keybindings that lost, so a settings screen can show them.
//!
//! A chord may hold the platform's primary modifier, written `primary`: Command on macOS and
//! Control elsewhere. The keymap keeps the chord as declared and resolves it with its
//! [`PrimaryModifier`] when it decides which binding claims a chord and when it matches a key
//! press, so `primary+z` and `control+z` claim one chord off macOS and two on it.

mod chord_label;
mod chord_text;

use std::collections::BTreeSet;

use achart_draw::input::{Key, KeyEvent, KeyState, Modifiers, NamedKey};
use achart_host::{
    Bus, Chord, ChordKey, Commands, Invocation, InvokeError, InvokedBy, PluginCommands,
};

pub use chord_label::{Platform, chord_label};
pub use chord_text::{chord_from_text, chord_text};

/// Who offers a command: the app, or a plugin by its id.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Owner {
    /// The app on the host, whose commands it runs itself.
    App,
    /// A plugin, by its id, whose commands reach its nodes through the bus.
    Plugin(String),
}

/// A command of the app or of a plugin.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CommandRef {
    /// Who offers it.
    pub owner: Owner,
    /// The command's id, such as `mark`.
    pub command: String,
}

/// The user's changes to the keybindings: for each chord they changed, the command it runs, or
/// `None` if they took the chord away from whatever claimed it. A chord appears once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyOverrides {
    overrides: Vec<KeyOverride>,
}

/// One chord the user changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyOverride {
    /// The chord.
    pub chord: Chord,
    /// The command it runs, or `None` for nothing.
    pub command: Option<CommandRef>,
}

impl KeyOverrides {
    /// No changes.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The changes in `overrides`, whose chords the caller has checked appear once each.
    pub(crate) fn from_unique(overrides: Vec<KeyOverride>) -> Self {
        Self { overrides }
    }

    /// Makes `chord` run `command`, or nothing if it's `None`, in place of what it ran.
    ///
    /// Moving a command to a new chord takes two calls: one that binds the new chord, and one
    /// that unbinds the old, since the keybinding the command came with still runs it.
    pub fn set(&mut self, chord: Chord, command: Option<CommandRef>) {
        match self.overrides.iter_mut().find(|old| old.chord == chord) {
            Some(old) => old.command = command,
            None => self.overrides.push(KeyOverride { chord, command }),
        }
    }

    /// Drops the user's change to `chord`, so the keybindings that claim it decide again.
    /// Returns whether there was one.
    pub fn reset(&mut self, chord: &Chord) -> bool {
        let before = self.overrides.len();
        self.overrides.retain(|old| old.chord != *chord);
        self.overrides.len() != before
    }

    /// The user's change to `chord`, if they made one.
    #[must_use]
    pub fn get(&self, chord: &Chord) -> Option<&KeyOverride> {
        self.overrides.iter().find(|old| old.chord == *chord)
    }

    /// Every change, in the order they were first made.
    pub fn iter(&self) -> impl Iterator<Item = &KeyOverride> {
        self.overrides.iter()
    }

    /// Whether the user changed nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.overrides.is_empty()
    }
}

/// The modifier a chord's [`primary`](Chord::primary) stands for on a platform (#474).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrimaryModifier {
    /// Control, on Windows, Linux and the rest.
    Control,
    /// Meta, the Command key, on macOS.
    Meta,
}

impl PrimaryModifier {
    /// The primary modifier of the platform this runs on: Meta on macOS, Control elsewhere.
    #[must_use]
    pub const fn of_this_platform() -> Self {
        Platform::current().primary()
    }

    /// `chord` with its primary modifier held as this modifier, and no longer as `primary`:
    /// `primary+z` is `meta+z` with [`Meta`](Self::Meta). A chord without it comes back as it
    /// is.
    #[must_use]
    pub fn resolve(self, chord: &Chord) -> Chord {
        let mut modifiers = chord.modifiers;
        if chord.primary {
            match self {
                Self::Control => modifiers.control = true,
                Self::Meta => modifiers.meta = true,
            }
        }
        Chord {
            modifiers,
            primary: false,
            key: chord.key.clone(),
        }
    }
}

impl Default for PrimaryModifier {
    /// [`of_this_platform`](Self::of_this_platform).
    fn default() -> Self {
        Self::of_this_platform()
    }
}

/// Which command each chord runs, built from the app's commands, the plugins' and the user's
/// changes. Build it again when a plugin is loaded or removed, or the user changes a chord.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keymap {
    bindings: Vec<Binding>,
    shadowed: Vec<Binding>,
    primary: PrimaryModifier,
}

/// A chord and the command it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    /// The chord.
    pub chord: Chord,
    /// The command.
    pub command: CommandRef,
    /// Whether the user or the command's keybinding bound it.
    pub bound_by: BoundBy,
}

/// Who bound a chord to a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoundBy {
    /// The user, with a [`KeyOverride`].
    User,
    /// The keybinding that the app or the plugin declared with the command.
    Declared,
}

impl Keymap {
    /// The keymap of the app's `app` commands, the plugins' `plugins`, as [`Bus::commands`]
    /// lists them, and the user's `overrides`.
    ///
    /// A chord the user changed runs the command they picked, or nothing if they picked none or
    /// the command is gone, as when its plugin was removed. Each other chord runs the app's
    /// keybinding for it if there is one, or else the keybinding of the plugin whose id comes
    /// first in byte order.
    ///
    /// A chord's `primary` stands for the primary modifier of the platform this runs on, as
    /// [`with_primary`](Self::with_primary) and [`PrimaryModifier::of_this_platform`] give.
    #[must_use]
    pub fn new(app: &Commands, plugins: &[PluginCommands], overrides: &KeyOverrides) -> Self {
        Self::with_primary(app, plugins, overrides, PrimaryModifier::of_this_platform())
    }

    /// The keymap [`new`](Self::new) builds, with `primary` as the modifier a chord's `primary`
    /// stands for. Two chords that are one chord with it, such as `primary+z` and `control+z`
    /// with [`PrimaryModifier::Control`], claim one chord.
    #[must_use]
    pub fn with_primary(
        app: &Commands,
        plugins: &[PluginCommands],
        overrides: &KeyOverrides,
        primary: PrimaryModifier,
    ) -> Self {
        let mut plugins: Vec<&PluginCommands> = plugins.iter().collect();
        plugins.sort_by(|a, b| a.plugin.cmp(&b.plugin));
        let offers = |command: &CommandRef| match &command.owner {
            Owner::App => app.command(&command.command).is_some(),
            Owner::Plugin(plugin) => plugins.iter().any(|offered| {
                offered.plugin == *plugin && offered.commands.command(&command.command).is_some()
            }),
        };

        let mut keymap = Self {
            bindings: Vec::new(),
            shadowed: Vec::new(),
            primary,
        };
        // The chords as text, since `Chord` isn't `Ord`, with `primary` resolved, so the
        // chords a key press can't tell apart have one text. A set keeps a keymap of many keys
        // from taking time in the square of their number.
        let claim = |chord: &Chord| chord_text(&primary.resolve(chord));
        let mut claimed = BTreeSet::new();
        // Two overrides can stand for one chord, `primary+z` and `control+z` off macOS. The
        // explicit one wins, being the more specific, whatever their order in the file, so
        // the explicit overrides claim first. The order of the bindings stays the overrides'.
        let won: BTreeSet<usize> = overrides
            .iter()
            .enumerate()
            .filter(|(_, change)| !change.chord.primary)
            .chain(
                overrides
                    .iter()
                    .enumerate()
                    .filter(|(_, change)| change.chord.primary),
            )
            .filter(|(_, change)| claimed.insert(claim(&change.chord)))
            .map(|(index, _)| index)
            .collect();
        for (index, change) in overrides.iter().enumerate() {
            if let Some(command) = change.command.as_ref().filter(|command| offers(command)) {
                let binding = Binding {
                    chord: change.chord.clone(),
                    command: command.clone(),
                    bound_by: BoundBy::User,
                };
                if won.contains(&index) {
                    keymap.bindings.push(binding);
                } else {
                    keymap.shadowed.push(binding);
                }
            }
        }
        let declared = declared(Owner::App, app).chain(plugins.iter().flat_map(|offered| {
            declared(Owner::Plugin(offered.plugin.clone()), &offered.commands)
        }));
        for binding in declared {
            if claimed.insert(claim(&binding.chord)) {
                keymap.bindings.push(binding);
            } else {
                keymap.shadowed.push(binding);
            }
        }
        keymap
    }

    /// Every chord that runs a command, as declared or bound, with `primary` unresolved: first
    /// those the user bound, in the order of their overrides, then the app's keybindings, then
    /// each plugin's in the order of their ids.
    #[must_use]
    pub fn bindings(&self) -> &[Binding] {
        &self.bindings
    }

    /// The keybindings that run nothing because a user's change, the app or a plugin earlier
    /// in byte order claimed their chord, in the order [`bindings`](Self::bindings) uses. A
    /// user's `primary` chord is here when the user also bound the chord it stands for.
    #[must_use]
    pub fn shadowed(&self) -> &[Binding] {
        &self.shadowed
    }

    /// The modifier a chord's `primary` stands for in this keymap, for showing its chords
    /// with [`chord_label`].
    #[must_use]
    pub fn primary(&self) -> PrimaryModifier {
        self.primary
    }

    /// The command that the key going down in `event` runs, if one does. A repeat or release
    /// runs nothing, so holding a key runs its command once.
    ///
    /// The modifiers must equal the chord's, with its `primary` resolved to the keymap's
    /// [`PrimaryModifier`]. A character matches the key the layout gives with
    /// no modifier held, [`KeyEvent::unmodified`] (ADR 0052): Shift+1 is `shift+1` on a US
    /// layout, where it types `!`, and `shift+&` on a French one, where it's the `&` key.
    #[must_use]
    pub fn command_for(&self, event: &KeyEvent) -> Option<&CommandRef> {
        if event.state != KeyState::Pressed {
            return None;
        }
        self.binding_for(event)
    }

    /// The command whose chord matches `event`, whether the key is going down, repeating or
    /// coming up.
    fn binding_for(&self, event: &KeyEvent) -> Option<&CommandRef> {
        self.bindings
            .iter()
            .find(|binding| matches(&self.primary.resolve(&binding.chord), event))
            .map(|binding| &binding.command)
    }

    /// The app's command that the key going down in `event` runs, if it is one of `reserved`:
    /// the commands of the chords the host keeps, such as save, the settings screen and the
    /// panic key. An app with a shell asks this before [`Windows::input`](crate::Windows::input)
    /// sees a key, so those chords work whatever the shell does and it never gets them
    /// (ADR 0064).
    #[must_use]
    pub fn reserved(&self, event: &KeyEvent, reserved: &[&str]) -> Option<&CommandRef> {
        self.command_for(event).filter(|command| {
            command.owner == Owner::App && reserved.contains(&command.command.as_str())
        })
    }

    /// Whether `event`, going down, repeating or coming up, matches a chord bound to one of the
    /// app's `reserved` commands. Checking this alongside [`reserved`](Self::reserved) keeps
    /// even repeats and releases of reserved chords from reaching a shell (ADR 0064).
    #[must_use]
    pub fn is_reserved(&self, event: &KeyEvent, reserved: &[&str]) -> bool {
        self.binding_for(event).is_some_and(|command| {
            command.owner == Owner::App && reserved.contains(&command.command.as_str())
        })
    }

    /// Runs the command that `event` matches, if any, and returns it. A plugin's command is
    /// queued on `bus` with [`Bus::invoke`], with no point on a chart, and reaches the
    /// plugin's nodes at the next delivery. The app's command is only returned, for the app to
    /// run.
    ///
    /// # Errors
    ///
    /// The [`InvokeError`] from [`Bus::invoke`] if the bus refused a plugin's command.
    pub fn press(&self, event: &KeyEvent, bus: &Bus) -> Result<Option<&CommandRef>, InvokeError> {
        let Some(command) = self.command_for(event) else {
            return Ok(None);
        };
        match &command.owner {
            Owner::App => {}
            Owner::Plugin(plugin) => {
                let invocation = Invocation {
                    command: command.command.clone(),
                    point: None,
                    arguments: None,
                };
                bus.invoke(plugin, &invocation, InvokedBy::User)?;
            }
        }
        Ok(Some(command))
    }
}

/// The keybindings `owner` declares in `commands`, in their order.
fn declared(owner: Owner, commands: &Commands) -> impl Iterator<Item = Binding> + '_ {
    commands.keybindings.iter().map(move |keybinding| Binding {
        chord: keybinding.chord.clone(),
        command: CommandRef {
            owner: owner.clone(),
            command: keybinding.command.clone(),
        },
        bound_by: BoundBy::Declared,
    })
}

/// A chord action the host reserves before any shell sees key input (ADR 0064).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ReservedAction {
    /// Save the workspace.
    Save,
    /// Open the host's settings screen.
    Settings,
    /// Trigger the app's panic key.
    Panic,
    /// Open the plain window with its Shells menu open.
    Shells,
    /// Inspect what has the window's keyboard (ADR 0093), as a right-click inspects a point.
    Inspect,
    /// Move the keyboard forward through the shown panels and charts.
    FocusNext,
    /// Move the keyboard backward through the shown panels and charts.
    FocusPrevious,
}

/// The default host-reserved chord that opens the plain window with its Shells menu open:
/// `Ctrl+Shift+F12` (ADR 0064).
#[must_use]
pub const fn default_shell_chord() -> Chord {
    Chord {
        modifiers: Modifiers {
            shift: true,
            control: true,
            alt: false,
            meta: false,
        },
        primary: false,
        key: ChordKey::Named(NamedKey::F12),
    }
}

/// The default host-reserved chord that inspects what has the keyboard: `Shift+F10`, as a
/// right-click inspects a point (achart-app `docs/SETTINGS.md` §7, ADR 0093).
#[must_use]
pub const fn default_inspect_chord() -> Chord {
    Chord {
        modifiers: Modifiers {
            shift: true,
            control: false,
            alt: false,
            meta: false,
        },
        primary: false,
        key: ChordKey::Named(NamedKey::F10),
    }
}

/// The chords the host keeps to itself before any shell receives key input (ADR 0064).
///
/// [`shells`](Self::shells) defaults to `Ctrl+Shift+F12` ([`default_shell_chord`]) and
/// [`inspect`](Self::inspect) to `Shift+F10` ([`default_inspect_chord`]); the app may pick other
/// chords for them and configure its save, settings-screen and panic-key chords.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReservedChords {
    /// The save chord, if reserved here.
    pub save: Option<Chord>,
    /// The settings-screen chord, if reserved here.
    pub settings: Option<Chord>,
    /// The panic-key chord, if reserved here.
    pub panic: Option<Chord>,
    /// The chord that opens the plain window with its Shells menu open.
    pub shells: Chord,
    /// The chord that inspects what has the keyboard. The default also reserves Menu.
    /// Setting a different chord or `None` releases both default shortcuts.
    pub inspect: Option<Chord>,
    /// Move focus forward (F6). Save, settings, panic, Shells and Inspect take precedence.
    pub focus_next: Chord,
    /// Move focus backward (Shift+F6). All the other reserved chords take precedence.
    pub focus_previous: Chord,
}

impl Default for ReservedChords {
    fn default() -> Self {
        Self {
            save: None,
            settings: None,
            panic: None,
            shells: default_shell_chord(),
            inspect: Some(default_inspect_chord()),
            focus_next: Chord {
                modifiers: Modifiers::NONE,
                primary: false,
                key: ChordKey::Named(NamedKey::F6),
            },
            focus_previous: Chord {
                modifiers: Modifiers::SHIFT,
                primary: false,
                key: ChordKey::Named(NamedKey::F6),
            },
        }
    }
}

impl ReservedChords {
    /// The reserved action whose chord `event` matches, whether pressed, repeated or released.
    /// Checking this keeps even repeats and releases of reserved chords from reaching a shell
    /// (ADR 0064).
    #[must_use]
    pub fn matches(&self, event: &KeyEvent, primary: PrimaryModifier) -> Option<ReservedAction> {
        let menu = (self.inspect.as_ref() == Some(&default_inspect_chord())).then_some(Chord {
            modifiers: Modifiers::NONE,
            primary: false,
            key: ChordKey::Named(NamedKey::ContextMenu),
        });
        let pairs = [
            (self.save.as_ref(), ReservedAction::Save),
            (self.settings.as_ref(), ReservedAction::Settings),
            (self.panic.as_ref(), ReservedAction::Panic),
            (Some(&self.shells), ReservedAction::Shells),
            (self.inspect.as_ref(), ReservedAction::Inspect),
            (menu.as_ref(), ReservedAction::Inspect),
            (Some(&self.focus_next), ReservedAction::FocusNext),
            (Some(&self.focus_previous), ReservedAction::FocusPrevious),
        ];
        pairs.into_iter().find_map(|(chord, action)| {
            let chord = chord?;
            matches(&primary.resolve(chord), event).then_some(action)
        })
    }

    /// The reserved action triggered by the key going down in `event`, if any. Repeats and
    /// releases return `None`.
    #[must_use]
    pub fn action_for(&self, event: &KeyEvent, primary: PrimaryModifier) -> Option<ReservedAction> {
        if event.state != KeyState::Pressed {
            return None;
        }
        self.matches(event, primary)
    }
}

/// Whether `event` presses `chord`.
fn matches(chord: &Chord, event: &KeyEvent) -> bool {
    if chord.modifiers != event.modifiers {
        return false;
    }
    match (&chord.key, &event.unmodified) {
        (ChordKey::Named(declared), Key::Named(pressed)) => declared == pressed,
        // Case is ignored because a platform that doesn't report the unmodified key gives the
        // typed one, `K` when Shift or Caps Lock is on.
        (ChordKey::Character(declared), Key::Character(unmodified)) => {
            declared.to_lowercase() == unmodified.to_lowercase()
        }
        (ChordKey::Named(_), Key::Character(_) | Key::Other)
        | (ChordKey::Character(_), Key::Named(_) | Key::Other) => false,
    }
}

#[cfg(test)]
mod tests;
