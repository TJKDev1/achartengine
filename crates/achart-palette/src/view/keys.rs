//! A command's level. Only the host knows which command wins a chord.

use achart_draw::input::{Key, KeyEvent, KeyState, Modifiers, NamedKey};
use alloc::{boxed::Box, format, string::String, vec, vec::Vec};

use super::{Palette, PaletteEffect, PaletteLevel, QUERY_FIELD, tree};
use crate::{BuiltRows, CommandOwner, PaletteAction, PaletteRow, RowGroup, RowId, RowOrigin};

/// An edit requested on the open command level. The host checks it against its live keymap.
#[derive(Clone, Debug, PartialEq)]
pub enum KeyEdit {
    /// The next key pressed during capture.
    Bind(KeyEvent),
    /// Backspace during capture.
    Remove,
    /// Restore the declared shortcut.
    Reset,
    /// Confirm the conflict shown on the level.
    Take,
    /// Restore both sides of the last edit.
    Undo,
}

/// The host's answer to a key edit.
#[derive(Clone, Debug, PartialEq)]
pub enum KeyFeedback {
    /// Show a refusal without starting a new capture.
    Refused(String),
    /// Ask before taking another command's chord.
    Conflict {
        /// Edit to repeat on confirmation.
        edit: Box<KeyEdit>,
        /// Chord as shown on this platform.
        chord: String,
        /// Current owner's identity and title.
        other: (CommandOwner, String, String),
    },
    /// The new shortcut and message after saving or undoing.
    Saved {
        /// First active chord, if any.
        shortcut: Option<String>,
        /// Feedback to show on the level.
        message: String,
        /// Whether the edit can be undone.
        undo: bool,
    },
}

/// A command, its original Run action and the current capture or conflict.
#[derive(Clone, Debug, PartialEq)]
pub struct CommandLevel {
    pub(super) original: PaletteRow,
    owner: CommandOwner,
    command: String,
    locked: bool,
    pub(super) capture: bool,
    conflict: Option<(KeyEdit, CommandOwner, String, String)>,
    message: String,
    pub(super) undo: bool,
    choices: Vec<Choice>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Choice {
    Keys,
    Run,
    Reset,
    Plugin,
    Take,
    Keep,
    Undo,
}

impl Choice {
    fn row(self, original: &PaletteRow, title: String, hint: String) -> PaletteRow {
        let (id, action) = if self == Choice::Run {
            (original.id.clone(), original.action.clone())
        } else {
            (
                RowId::command_level(&format!("{self:?}")),
                PaletteAction::NoOp,
            )
        };
        PaletteRow {
            id,
            kind: crate::RowKind::Command,
            icon: crate::RowIcon::Command,
            origin: RowOrigin::App,
            group: RowGroup::Commands,
            title,
            hint,
            shortcut: None,
            toggled_on: None,
            quote: None,
            sensitive: self == Choice::Run && original.sensitive,
            can_be_default: true,
            action,
            value: None,
            why: None,
        }
    }
}

impl CommandLevel {
    /// The command whose shortcut is being edited.
    #[must_use]
    pub fn target(&self) -> (&CommandOwner, &str) {
        (&self.owner, &self.command)
    }

    /// The edit and owner shown for confirmation.
    #[must_use]
    pub fn pending(&self) -> Option<(&KeyEdit, &CommandOwner, &str)> {
        self.conflict
            .as_ref()
            .map(|(edit, owner, id, _)| (edit, owner, id.as_str()))
    }

    fn hint(&self) -> String {
        if self.locked {
            "App key".into()
        } else if !self.message.is_empty() {
            self.message.clone()
        } else if self.capture {
            "Press keys".into()
        } else {
            self.original
                .shortcut
                .clone()
                .unwrap_or_else(|| "Unbound".into())
        }
    }

    fn plugin(&self) -> Option<(String, &'static str)> {
        let RowOrigin::Plugin { name, bundled, .. } = &self.original.origin else {
            return None;
        };
        let action = if *bundled {
            "Bundled"
        } else {
            "Review permissions"
        };
        Some((name.clone(), action))
    }

    fn rows(&mut self) -> BuiltRows {
        let plugin = self.plugin();
        let hint = self.hint();
        self.choices.clear();
        let mut rows = Vec::new();
        let mut add = |choice, title: String, hint: String| {
            self.choices.push(choice);
            rows.push(choice.row(&self.original, title, hint));
        };
        add(Choice::Keys, "Keys".into(), hint);
        let selected = if let Some((_, _, _, other)) = &self.conflict {
            add(
                Choice::Take,
                format!("Use for {}", self.original.title),
                String::new(),
            );
            add(Choice::Keep, format!("Keep on {other}"), String::new());
            2
        } else {
            if !self.capture {
                add(Choice::Run, "Run".into(), String::new());
                if !self.locked {
                    add(Choice::Reset, "Reset keys".into(), String::new());
                }
                if let Some((name, action)) = plugin {
                    add(Choice::Plugin, name, action.into());
                }
                if self.undo {
                    add(Choice::Undo, "Undo".into(), String::new());
                }
            }
            0
        };
        BuiltRows {
            rows,
            default_enter: Some(selected),
            sent_to: Vec::new(),
        }
    }
}

impl Palette {
    /// App commands whose keys the host keeps, even when they have no shortcut.
    pub fn set_locked_commands(&mut self, commands: Vec<String>) {
        self.locked_commands = commands;
    }

    /// Whether the app keeps this command's bindings.
    #[must_use]
    pub fn locked_command(&self, id: &str) -> bool {
        self.locked_commands.iter().any(|locked| locked == id)
    }

    /// Whether a key press belongs to capture before the host looks up any command.
    #[must_use]
    pub fn capturing_keys(&self) -> bool {
        matches!(&self.state.level, PaletteLevel::Command(level) if level.capture)
    }

    pub(super) fn enter_keys(&mut self, row: PaletteRow, owner: CommandOwner, command: String) {
        self.state.level_return = Some((
            self.state.selected_id.take(),
            self.state.user_moved_selection,
        ));
        self.state.level = PaletteLevel::Command(Box::new(CommandLevel {
            locked: owner == CommandOwner::App && self.locked_command(&command),
            owner,
            command,
            original: row,
            capture: false,
            conflict: None,
            message: String::new(),
            undo: false,
            choices: Vec::new(),
        }));
        self.show_keys();
    }

    fn show_keys(&mut self) {
        let PaletteLevel::Command(level) = &mut self.state.level else {
            return;
        };
        self.state.rows = level.rows();
        self.state.groups = tree::build_groups(&self.state.rows.rows, self.state.scope);
        // Run keeps the command's action for Recent, but never opens Keys again.
        for item in self
            .state
            .groups
            .iter_mut()
            .flat_map(|group| &mut group.items)
        {
            item.parts.chevron = false;
        }
        self.state.selected_id = self
            .state
            .rows
            .default_enter
            .and_then(|i| self.state.rows.get(i))
            .map(|row| row.id.clone());
        self.ui.set_focus(Some(QUERY_FIELD));
    }

    /// Replaces the previous warning or conflict on the open command level.
    pub fn key_feedback(&mut self, feedback: KeyFeedback) {
        let PaletteLevel::Command(level) = &mut self.state.level else {
            return;
        };
        level.conflict = None;
        level.capture = level.capture && matches!(feedback, KeyFeedback::Refused(_));
        match feedback {
            KeyFeedback::Refused(message) => {
                level.message = message;
            }
            KeyFeedback::Conflict {
                edit,
                chord,
                other: (owner, id, title),
            } => {
                level.message = format!("{chord} · {title}");
                level.conflict = Some((*edit, owner, id, title));
            }
            KeyFeedback::Saved {
                shortcut,
                message,
                undo,
            } => {
                level.original.shortcut = shortcut;
                level.message = message;
                level.undo = undo;
            }
        }
        self.show_keys();
    }

    pub(super) fn cancel_keys(&mut self) -> bool {
        let PaletteLevel::Command(level) = &mut self.state.level else {
            return false;
        };
        if !level.capture && level.conflict.is_none() {
            return false;
        }
        level.capture = false;
        level.conflict = None;
        level.message.clear();
        self.show_keys();
        true
    }

    pub(super) fn capture_key(&mut self, event: &KeyEvent) -> Vec<PaletteEffect> {
        if event.state != KeyState::Pressed {
            return Vec::new();
        }
        let edit = match event.unmodified {
            Key::Named(NamedKey::Escape) => {
                self.cancel_keys();
                return Vec::new();
            }
            Key::Named(NamedKey::Backspace) if event.modifiers == Modifiers::NONE => {
                KeyEdit::Remove
            }
            Key::Named(NamedKey::Control | NamedKey::Shift | NamedKey::Alt | NamedKey::Meta)
            | Key::Other => return Vec::new(),
            Key::Named(_) | Key::Character(_) => KeyEdit::Bind(event.clone()),
        };
        vec![PaletteEffect::Rebind(edit)]
    }

    pub(super) fn choose_key_row(&mut self, index: usize) -> Option<Vec<PaletteEffect>> {
        let PaletteLevel::Command(level) = &mut self.state.level else {
            return None;
        };
        let choice = level.choices.get(index)?;
        let edit = match choice {
            Choice::Run => return None,
            Choice::Keys if level.locked => return Some(Vec::new()),
            Choice::Keys | Choice::Keep => {
                level.capture = *choice == Choice::Keys;
                level.conflict = None;
                level.message.clear();
                self.show_keys();
                return Some(Vec::new());
            }
            Choice::Plugin => {
                let RowOrigin::Plugin {
                    id: plugin,
                    bundled: false,
                    ..
                } = &level.original.origin
                else {
                    return Some(Vec::new());
                };
                let mut effects = vec![PaletteEffect::Activate(PaletteAction::ReviewPlugin {
                    plugin: plugin.clone(),
                })];
                effects.extend(self.close());
                return Some(effects);
            }
            Choice::Take => KeyEdit::Take,
            Choice::Reset => KeyEdit::Reset,
            Choice::Undo => KeyEdit::Undo,
        };
        Some(vec![PaletteEffect::Rebind(edit)])
    }
}
