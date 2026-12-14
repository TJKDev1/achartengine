//! The commands as a plugin declares them, which the SDK encodes in `const`.
//!
//! A `const fn` can't use iterators, `?` or `==` on strs, so the checks walk slices with
//! `while let [first, rest @ ..]` and return errors by hand.

use achart_draw::input::{Modifiers, NamedKey};

use super::chord::{chord_bits, named_key_tag, primary_fits, valid_character};
use super::{
    Chord, ChordKey, Command, Commands, Keybinding, MAX_COMMANDS, MenuContext, MenuEntry,
    valid_title,
};
use crate::const_write::{ConstWriter, same_str};
use crate::manifest::valid_id;

/// [`Commands`] as a plugin declares them, which [`StaticCommands::encode`] turns into the
/// bytes of the plugin's [`SECTION`](super::SECTION) at compile time.
///
/// ```
/// use achart_abi::commands::{
///     MenuContext, StaticChord, StaticCommand, StaticCommands, StaticKey, StaticKeybinding,
///     StaticMenuEntry,
/// };
/// use achart_draw::input::Modifiers;
///
/// const COMMANDS: StaticCommands = StaticCommands {
///     commands: &[StaticCommand { id: "mark", title: "Mark the crosshair" }],
///     keybindings: &[StaticKeybinding {
///         chord: StaticChord {
///             modifiers: Modifiers::NONE,
///             primary: true,
///             key: StaticKey::Character("m"),
///         },
///         command: "mark",
///     }],
///     menu: &[StaticMenuEntry { context: MenuContext::Chart, command: "mark" }],
/// };
/// assert_eq!(COMMANDS.check(), Ok(()));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticCommands {
    /// [`Commands::commands`].
    pub commands: &'static [StaticCommand],
    /// [`Commands::keybindings`].
    pub keybindings: &'static [StaticKeybinding],
    /// [`Commands::menu`].
    pub menu: &'static [StaticMenuEntry],
}

/// A [`Command`] as a plugin declares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticCommand {
    /// [`Command::id`].
    pub id: &'static str,
    /// [`Command::title`].
    pub title: &'static str,
}

/// A [`Keybinding`] as a plugin declares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticKeybinding {
    /// [`Keybinding::chord`].
    pub chord: StaticChord,
    /// [`Keybinding::command`].
    pub command: &'static str,
}

/// A [`Chord`] as a plugin declares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticChord {
    /// [`Chord::modifiers`].
    pub modifiers: Modifiers,
    /// [`Chord::primary`].
    pub primary: bool,
    /// [`Chord::key`].
    pub key: StaticKey,
}

/// A [`ChordKey`] as a plugin declares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StaticKey {
    /// [`ChordKey::Named`].
    Named(NamedKey),
    /// [`ChordKey::Character`], such as `"k"`.
    Character(&'static str),
}

/// A [`MenuEntry`] as a plugin declares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticMenuEntry {
    /// [`MenuEntry::context`].
    pub context: MenuContext,
    /// [`MenuEntry::command`].
    pub command: &'static str,
}

impl StaticCommands {
    /// Checks the commands against the rules [`Commands::decode`] applies.
    ///
    /// # Errors
    ///
    /// A message naming the first rule the commands break.
    pub const fn check(&self) -> Result<(), &'static str> {
        if self.commands.len() > MAX_COMMANDS
            || self.keybindings.len() > MAX_COMMANDS
            || self.menu.len() > MAX_COMMANDS
        {
            return Err(
                "a plugin may declare at most 64 commands, 64 keybindings and 64 menu \
                        entries",
            );
        }
        if let Err(message) = self.check_commands() {
            return Err(message);
        }
        if let Err(message) = self.check_keybindings() {
            return Err(message);
        }
        self.check_menu()
    }

    const fn check_commands(&self) -> Result<(), &'static str> {
        let mut commands = self.commands;
        while let [command, rest @ ..] = commands {
            if !valid_id(command.id) {
                return Err("a command's id must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'");
            }
            if !valid_title(command.title) {
                return Err("a command's title must be 1 to 64 bytes");
            }
            if declares(rest, command.id) {
                return Err("each command may be declared once");
            }
            commands = rest;
        }
        Ok(())
    }

    const fn check_keybindings(&self) -> Result<(), &'static str> {
        let mut keybindings = self.keybindings;
        while let [keybinding, rest @ ..] = keybindings {
            if !declares(self.commands, keybinding.command) {
                return Err("a keybinding must run a command the plugin declares");
            }
            if let StaticKey::Character(character) = keybinding.chord.key
                && !valid_character(character)
            {
                return Err(
                    "a keybinding's character must be one character, a letter lower-case \
                     and no space or control character: Shift is a modifier, and Space a \
                     named key",
                );
            }
            if !primary_fits(keybinding.chord.modifiers, keybinding.chord.primary) {
                return Err(
                    "a keybinding with the primary modifier holds neither Control nor Meta, \
                     one of which it stands for",
                );
            }
            if binds(rest, keybinding.chord) {
                return Err("each chord may be bound once");
            }
            keybindings = rest;
        }
        Ok(())
    }

    const fn check_menu(&self) -> Result<(), &'static str> {
        let mut menu = self.menu;
        while let [entry, rest @ ..] = menu {
            if !declares(self.commands, entry.command) {
                return Err("a menu entry must run a command the plugin declares");
            }
            if lists(rest, *entry) {
                return Err("each command may be in each context menu once");
            }
            menu = rest;
        }
        Ok(())
    }

    /// The length of the encoded commands in bytes, the `N` that [`StaticCommands::encode`]
    /// needs.
    #[must_use]
    pub const fn encoded_len(&self) -> usize {
        self.write::<0>().len
    }

    /// Encodes the commands, in `const`.
    ///
    /// # Errors
    ///
    /// A message saying why: the commands fail [`StaticCommands::check`], or `N` isn't
    /// [`StaticCommands::encoded_len`].
    pub const fn encode<const N: usize>(&self) -> Result<[u8; N], &'static str> {
        if let Err(message) = self.check() {
            return Err(message);
        }
        let writer = self.write::<N>();
        // `check` bounds every str and list far below `u32::MAX`, so `too_large` stays false.
        if writer.len != N {
            return Err("N isn't the commands' encoded length");
        }
        Ok(writer.bytes)
    }

    /// The commands as the host reads them, for a plugin's native tests. `None` if they fail
    /// [`StaticCommands::check`].
    #[must_use]
    pub fn to_commands(self) -> Option<Commands> {
        self.check().ok()?;
        Some(Commands {
            commands: self
                .commands
                .iter()
                .map(|command| Command {
                    id: command.id.into(),
                    title: command.title.into(),
                })
                .collect(),
            keybindings: self
                .keybindings
                .iter()
                .map(|keybinding| Keybinding {
                    chord: Chord {
                        modifiers: keybinding.chord.modifiers,
                        primary: keybinding.chord.primary,
                        key: match keybinding.chord.key {
                            StaticKey::Named(key) => ChordKey::Named(key),
                            StaticKey::Character(character) => {
                                ChordKey::Character(character.into())
                            }
                        },
                    },
                    command: keybinding.command.into(),
                })
                .collect(),
            menu: self
                .menu
                .iter()
                .map(|entry| MenuEntry {
                    context: entry.context,
                    command: entry.command.into(),
                })
                .collect(),
        })
    }

    pub(super) const fn write<const N: usize>(&self) -> ConstWriter<N> {
        let mut writer = ConstWriter::new();
        writer.array(3);
        writer.array(self.commands.len());
        let mut commands = self.commands;
        while let [command, rest @ ..] = commands {
            writer.array(2);
            writer.str(command.id);
            writer.str(command.title);
            commands = rest;
        }
        writer.array(self.keybindings.len());
        let mut keybindings = self.keybindings;
        while let [keybinding, rest @ ..] = keybindings {
            writer.array(2);
            write_chord(&mut writer, keybinding.chord);
            writer.str(keybinding.command);
            keybindings = rest;
        }
        writer.array(self.menu.len());
        let mut menu = self.menu;
        while let [entry, rest @ ..] = menu {
            writer.array(2);
            writer.uint(entry.context.tag());
            writer.str(entry.command);
            menu = rest;
        }
        writer
    }
}

const fn write_chord<const N: usize>(writer: &mut ConstWriter<N>, chord: StaticChord) {
    writer.array(2);
    writer.uint(chord_bits(chord.modifiers, chord.primary));
    writer.array(2);
    match chord.key {
        StaticKey::Named(key) => {
            writer.uint(0);
            writer.uint(named_key_tag(key));
        }
        StaticKey::Character(character) => {
            writer.uint(1);
            writer.str(character);
        }
    }
}

/// Whether `commands` declares `id`.
const fn declares(commands: &[StaticCommand], id: &str) -> bool {
    let mut rest = commands;
    while let [command, tail @ ..] = rest {
        if same_str(command.id, id) {
            return true;
        }
        rest = tail;
    }
    false
}

/// Whether `keybindings` binds `chord`.
const fn binds(keybindings: &[StaticKeybinding], chord: StaticChord) -> bool {
    let mut rest = keybindings;
    while let [keybinding, tail @ ..] = rest {
        if same_chord(keybinding.chord, chord) {
            return true;
        }
        rest = tail;
    }
    false
}

/// Whether `menu` lists `entry`'s command in its context.
const fn lists(menu: &[StaticMenuEntry], entry: StaticMenuEntry) -> bool {
    let mut rest = menu;
    while let [listed, tail @ ..] = rest {
        if listed.context.tag() == entry.context.tag() && same_str(listed.command, entry.command) {
            return true;
        }
        rest = tail;
    }
    false
}

/// `a == b`, which a `const fn` can't write for chords.
const fn same_chord(a: StaticChord, b: StaticChord) -> bool {
    let same_key = match (a.key, b.key) {
        (StaticKey::Named(a), StaticKey::Named(b)) => named_key_tag(a) == named_key_tag(b),
        (StaticKey::Character(a), StaticKey::Character(b)) => same_str(a, b),
        (StaticKey::Named(_), StaticKey::Character(_))
        | (StaticKey::Character(_), StaticKey::Named(_)) => false,
    };
    same_key && chord_bits(a.modifiers, a.primary) == chord_bits(b.modifiers, b.primary)
}
