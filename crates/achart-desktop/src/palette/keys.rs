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

struct Change {
    after: KeyOverrides,
    label: String,
    conflict: Option<(Chord, CommandRef)>,
}

type Confirmation = (Chord, CommandRef);

fn resolve_edit<'a>(
    level: &'a achart_palette::CommandLevel,
    edit: &'a KeyEdit,
    chord: Option<Chord>,
) -> Option<(&'a KeyEdit, Option<Confirmation>)> {
    match edit {
        KeyEdit::Take => {
            let (pending, owner, id) = level.pending()?;
            Some((pending, chord.map(|key| (key, command_ref(owner, id)))))
        }
        KeyEdit::Bind(_) | KeyEdit::Reset | KeyEdit::Remove | KeyEdit::Undo => Some((edit, None)),
    }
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
        let Some((edit, confirmed)) = resolve_edit(level, edit, self.key_conflict.take()) else {
            return Ok(None);
        };
        let (after, message) = if *edit == KeyEdit::Undo {
            let Some(undo) = self.key_undo.as_ref().filter(|undo| undo.target == target) else {
                return Ok(None);
            };
            if undo.after != before {
                self.keys_changed(keys, &target, &before);
                return Ok(None);
            }
            (undo.before.clone(), format!("Undone: {}", undo.message))
        } else {
            let change = match keys.change(&target, edit, &before) {
                Ok(change) => change,
                Err(feedback) => {
                    self.palette.key_feedback(feedback);
                    return Ok(None);
                }
            };
            if let Some((chord, other)) = change.conflict {
                if other.owner == Owner::App && self.palette.locked_command(&other.command) {
                    self.palette.key_feedback(app_key());
                    return Ok(None);
                }
                if confirmed.is_none_or(|(key, owner)| key != chord || owner != other) {
                    self.palette
                        .key_feedback(keys.conflict(edit, &chord, &other));
                    self.key_conflict = Some(chord);
                    return Ok(None);
                }
            }
            (change.after, format!("{} on {title}", change.label))
        };
        let undoable = *edit != KeyEdit::Undo;
        self.save_keys(
            keys,
            preferences,
            KeyUndo {
                target,
                before,
                after,
                message,
            },
            undoable,
        )
    }

    fn save_keys(
        &mut self,
        keys: &PaletteKeys<'_>,
        preferences: &mut Preferences,
        change: KeyUndo,
        undoable: bool,
    ) -> Result<Option<Keymap>, PreferencesError> {
        match preferences.set_keys_if_unchanged(&change.before, change.after.clone()) {
            Ok(true) => {}
            Ok(false) => {
                self.keys_changed(keys, &change.target, preferences.keys());
                return Ok(None);
            }
            Err(error) => {
                self.palette
                    .key_feedback(KeyFeedback::Refused("Could not save keys".into()));
                return Err(error);
            }
        }
        let map = keys.map(&change.after);
        self.palette.key_feedback(keys.saved(
            &map,
            &change.target,
            change.message.clone(),
            undoable,
        ));
        self.key_undo = undoable.then_some(change);
        Ok(Some(map))
    }

    fn keys_changed(
        &mut self,
        keys: &PaletteKeys<'_>,
        target: &CommandRef,
        current: &KeyOverrides,
    ) {
        self.key_undo = None;
        self.palette.key_feedback(keys.saved(
            &keys.map(current),
            target,
            "Keys changed. Try again".into(),
            false,
        ));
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
        target: &CommandRef,
        edit: &KeyEdit,
        before: &KeyOverrides,
    ) -> Result<Change, KeyFeedback> {
        let map = self.map(before);
        let primary = map.primary();
        let mut conflict = None;
        let mut check_owner = |chord: &Chord| {
            let resolved = primary.resolve(chord);
            if let Some(other) = map
                .command_for(&press(&resolved))
                .filter(|other| *other != target)
            {
                if conflict.is_some() {
                    return Err(KeyFeedback::Refused("Several shortcuts are taken".into()));
                }
                conflict = Some((resolved, other.clone()));
            }
            Ok(())
        };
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
                check_owner(&chord)?;
                label = chord_label(&chord, self.platform);
                after.reset(&primary.resolve(&chord));
                after.set(chord, Some(target.clone()));
            }
            KeyEdit::Reset => {
                label = "Reset keys".into();
                let defaults = self.map(&KeyOverrides::new());
                for binding in defaults.bindings().iter().filter(|b| b.command == *target) {
                    self.check_host(&binding.chord)?;
                    check_owner(&binding.chord)?;
                    after.reset(&primary.resolve(&binding.chord));
                    after.reset(&primary.portable(&binding.chord));
                    after.reset(&binding.chord);
                }
            }
            KeyEdit::Remove | KeyEdit::Undo | KeyEdit::Take => {}
        }
        Ok(Change {
            after,
            label,
            conflict,
        })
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

    fn conflict(&self, edit: &KeyEdit, chord: &Chord, other: &CommandRef) -> KeyFeedback {
        let owner = match &other.owner {
            Owner::App => CommandOwner::App,
            Owner::Plugin(id) => CommandOwner::Plugin(id.clone()),
        };
        KeyFeedback::Conflict {
            edit: Box::new(edit.clone()),
            chord: chord_label(chord, self.platform),
            other: (
                owner,
                other.command.clone(),
                self.title(other).unwrap_or(&other.command).into(),
            ),
        }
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
