//! Shortcut edits use the same commands and preferences as key dispatch (ADR 0056).

use achart_draw::input::{Key, KeyEvent, KeyState, Modifiers, NamedKey};
use achart_host::{Chord, ChordKey, Commands, PluginCommands};
use achart_palette::{CommandOwner, KeyEdit, KeyFeedback, PaletteLevel};

use super::PaletteLayer;
use crate::{
    CommandRef, KeyOverrides, Keymap, Owner, Platform, Preferences, PreferencesError,
    ReservedChords, chord_from_text, chord_label, chord_text,
};

/// The declarations and host reservations used to rebuild a window's keymap.
#[derive(Clone, Copy, Debug)]
pub struct PaletteKeys<'a> {
    /// The app's commands, including those omitted from search.
    pub app: &'a Commands,
    /// The bus's current commands.
    pub plugins: &'a [PluginCommands],
    /// Chords intercepted before dispatch.
    pub reserved: &'a ReservedChords,
    /// How to interpret and display the primary modifier.
    pub platform: Platform,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct KeyUndo {
    target: CommandRef,
    before: KeyOverrides,
    after: KeyOverrides,
    message: String,
}

impl PaletteLayer {
    /// Applies a [`PaletteEffect::Rebind`](achart_palette::PaletteEffect::Rebind) before the next
    /// input. Pass the returned keymap to dispatch and rebuild the palette sources with it.
    /// A refusal or conflict updates Keys and returns no map. Configure locked app commands
    /// with [`achart_palette::Palette::set_locked_commands`] before opening the palette.
    ///
    /// # Errors
    ///
    /// Returns the preferences error if the edit could not be saved. Dispatch and undo stay put.
    pub fn apply_rebind(
        &mut self,
        edit: &KeyEdit,
        keys: &PaletteKeys<'_>,
        preferences: &mut Preferences,
    ) -> Result<Option<Keymap>, PreferencesError> {
        let PaletteLevel::Command(level) = self.palette.level() else {
            return Ok(None);
        };
        let (owner, command) = level.target();
        if *owner == CommandOwner::App && self.palette.locked_command(command) {
            return Ok(None);
        }
        let target = command_ref(owner, command);
        let Some(title) = keys.title(&target) else {
            return Ok(None);
        };
        let before = preferences.keys().clone();
        let (edit, confirmed) = match edit {
            KeyEdit::Take => {
                let Some((pending, owner, id)) = level.pending() else {
                    return Ok(None);
                };
                (pending, Some(command_ref(owner, id)))
            }
            KeyEdit::Bind(_) | KeyEdit::Reset | KeyEdit::Remove | KeyEdit::Undo => (edit, None),
        };
        let result = if *edit == KeyEdit::Undo {
            let Some(undo) = self
                .key_undo
                .as_ref()
                .filter(|undo| undo.target == target && undo.after == before)
            else {
                return Ok(None);
            };
            Ok((undo.before.clone(), format!("Undone: {}", undo.message)))
        } else {
            keys.change(confirmed.as_ref(), &target, edit, &before)
                .map(|(after, label)| (after, format!("{label} on {title}")))
        };
        let (after, message) = match result {
            Ok(change) => change,
            Err(feedback) => {
                self.refuse_or_confirm(feedback);
                return Ok(None);
            }
        };
        if let Err(error) = preferences.set_keys(after.clone()) {
            self.palette
                .key_feedback(KeyFeedback::Refused("Could not save keys".into()));
            return Err(error);
        }
        let map = keys.map(&after);
        let undo = (*edit != KeyEdit::Undo).then(|| KeyUndo {
            target: target.clone(),
            before,
            after,
            message: message.clone(),
        });
        self.key_undo = undo;
        self.palette
            .key_feedback(keys.saved(&map, &target, message, self.key_undo.is_some()));
        Ok(Some(map))
    }

    fn refuse_or_confirm(&mut self, feedback: KeyFeedback) {
        if let KeyFeedback::Conflict {
            other: (CommandOwner::App, id, _),
            ..
        } = &feedback
            && self.palette.locked_command(id)
        {
            self.palette.key_feedback(app_key());
        } else {
            self.palette.key_feedback(feedback);
        }
    }
}

impl PaletteKeys<'_> {
    fn saved(&self, map: &Keymap, target: &CommandRef, message: String, undo: bool) -> KeyFeedback {
        let shortcut = map
            .bindings()
            .iter()
            .find(|b| &b.command == target)
            .map(|b| chord_label(&b.chord, self.platform));
        KeyFeedback::Saved {
            shortcut,
            message,
            undo,
        }
    }

    fn map(&self, changes: &KeyOverrides) -> Keymap {
        Keymap::with_primary(self.app, self.plugins, changes, self.platform.primary())
    }

    fn title(&self, target: &CommandRef) -> Option<&str> {
        let commands = match &target.owner {
            Owner::App => self.app,
            Owner::Plugin(id) => &self.plugins.iter().find(|p| p.plugin == *id)?.commands,
        };
        Some(&commands.command(&target.command)?.title)
    }

    fn change(
        &self,
        confirmed: Option<&CommandRef>,
        target: &CommandRef,
        edit: &KeyEdit,
        before: &KeyOverrides,
    ) -> Result<(KeyOverrides, String), KeyFeedback> {
        let map = self.map(before);
        let primary = map.primary();
        let mut after = before.clone();
        let mut label = String::from("Removed keys");
        for old in map.bindings().iter().filter(|b| b.command == *target) {
            self.check_host(&old.chord)?;
            if *edit == KeyEdit::Reset {
                after.reset(&old.chord);
            } else {
                after.set(old.chord.clone(), None);
            }
        }
        match edit {
            KeyEdit::Bind(event) => {
                if self.reserved.matches(event, primary).is_some() {
                    return Err(app_key());
                }
                let chord = primary.portable(&capture(event)?);
                self.check_owner((&map, confirmed), target, edit, &chord)?;
                label = chord_label(&chord, self.platform);
                after.reset(&primary.resolve(&chord));
                after.set(chord, Some(target.clone()));
            }
            KeyEdit::Reset => {
                label = "Reset keys".into();
                let defaults = self.map(&KeyOverrides::new());
                for binding in defaults.bindings().iter().filter(|b| b.command == *target) {
                    self.check_host(&binding.chord)?;
                    self.check_owner((&map, confirmed), target, edit, &binding.chord)?;
                    after.reset(&primary.resolve(&binding.chord));
                    after.reset(&primary.portable(&binding.chord));
                    after.reset(&binding.chord);
                }
            }
            KeyEdit::Remove | KeyEdit::Undo | KeyEdit::Take => {}
        }
        Ok((after, label))
    }

    fn check_host(&self, chord: &Chord) -> Result<(), KeyFeedback> {
        let primary = self.platform.primary();
        if self
            .reserved
            .matches(&press(&primary.resolve(chord)), primary)
            .is_some()
        {
            return Err(app_key());
        }
        Ok(())
    }

    fn check_owner(
        &self,
        (map, confirmed): (&Keymap, Option<&CommandRef>),
        target: &CommandRef,
        edit: &KeyEdit,
        chord: &Chord,
    ) -> Result<(), KeyFeedback> {
        let event = press(&map.primary().resolve(chord));
        let Some(other) = map.command_for(&event).filter(|other| *other != target) else {
            return Ok(());
        };
        let owner = match &other.owner {
            Owner::App => CommandOwner::App,
            Owner::Plugin(id) => CommandOwner::Plugin(id.clone()),
        };
        if confirmed == Some(other) {
            return Ok(());
        }
        Err(KeyFeedback::Conflict {
            edit: Box::new(edit.clone()),
            chord: chord_label(chord, self.platform),
            other: (
                owner,
                other.command.clone(),
                self.title(other).unwrap_or(&other.command).into(),
            ),
        })
    }
}

fn app_key() -> KeyFeedback {
    KeyFeedback::Refused("App key".into())
}

fn press(chord: &Chord) -> KeyEvent {
    let key = match &chord.key {
        ChordKey::Named(key) => Key::Named(*key),
        ChordKey::Character(text) => Key::Character(text.clone()),
    };
    KeyEvent {
        key: key.clone(),
        unmodified: key,
        modifiers: chord.modifiers,
        state: KeyState::Pressed,
    }
}

fn capture(event: &KeyEvent) -> Result<Chord, KeyFeedback> {
    let reserved = || KeyFeedback::Refused("Reserved".into());
    let modifiers = event.modifiers;
    let key = match &event.unmodified {
        Key::Named(
            NamedKey::Enter
            | NamedKey::Escape
            | NamedKey::Tab
            | NamedKey::Control
            | NamedKey::Shift
            | NamedKey::Alt
            | NamedKey::Meta,
        )
        | Key::Other => return Err(reserved()),
        Key::Named(named) => ChordKey::Named(*named),
        Key::Character(text) => {
            if modifiers == Modifiers::NONE && text.chars().any(char::is_alphanumeric) {
                return Err(reserved());
            }
            ChordKey::Character(text.to_lowercase())
        }
    };
    let chord = Chord {
        key,
        modifiers,
        primary: false,
    };
    chord_from_text(&chord_text(&chord))
        .filter(|parsed| *parsed == chord)
        .ok_or_else(reserved)
}

fn command_ref(owner: &CommandOwner, command: &str) -> CommandRef {
    CommandRef {
        owner: match owner {
            CommandOwner::App => Owner::App,
            CommandOwner::Plugin(plugin) => Owner::Plugin(plugin.clone()),
        },
        command: command.into(),
    }
}
