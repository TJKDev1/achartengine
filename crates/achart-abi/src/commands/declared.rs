//! The commands as a plugin declares them, which the SDK encodes in `const`.
//!
//! A `const fn` can't use iterators, `?` or `==` on strs, so the checks walk slices with
//! `while let [first, rest @ ..]` and return errors by hand.

use achart_draw::input::{Modifiers, NamedKey};

use super::chord::{chord_bits, named_key_tag, primary_fits, valid_character};
use super::{
    Chord, ChordKey, Command, CommandFlags, Commands, Keybinding, MAX_ALIAS_BYTES, MAX_ALIASES,
    MAX_COMMANDS, MAX_KEYWORD_BYTES, MAX_KEYWORDS, MAX_PARAMETER_FIELDS, MAX_PARAMETERS_BYTES,
    MenuContext, MenuEntry, valid_len, valid_title,
};
use crate::const_write::{ConstWriter, same_str};
use crate::manifest::valid_id;
use crate::settings_schema::{
    StaticSettingsSchema, ToSchema, check_static, field_count, has_style_group, static_len,
    write_static_into,
};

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
///     commands: &[StaticCommand::new("mark", "Mark the crosshair").with_aliases(&["m"])],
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
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StaticCommands {
    /// [`Commands::commands`].
    pub commands: &'static [StaticCommand],
    /// [`Commands::keybindings`].
    pub keybindings: &'static [StaticKeybinding],
    /// [`Commands::menu`].
    pub menu: &'static [StaticMenuEntry],
}

/// A [`Command`] as a plugin declares it.
///
/// Build one with [`StaticCommand::new`] and its `with_*` methods, or write its fields out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StaticCommand {
    /// [`Command::id`].
    pub id: &'static str,
    /// [`Command::title`].
    pub title: &'static str,
    /// [`Command::aliases`].
    pub aliases: &'static [&'static str],
    /// [`Command::keywords`].
    pub keywords: &'static [&'static str],
    /// [`Command::flags`].
    pub flags: CommandFlags,
    /// [`Command::parameters`].
    pub parameters: Option<StaticSettingsSchema>,
}

impl StaticCommand {
    /// A command with no aliases, keywords, flags or parameters.
    #[must_use]
    pub const fn new(id: &'static str, title: &'static str) -> Self {
        Self {
            id,
            title,
            aliases: &[],
            keywords: &[],
            flags: CommandFlags::NONE,
            parameters: None,
        }
    }

    /// This command with `aliases`.
    #[must_use]
    pub const fn with_aliases(mut self, aliases: &'static [&'static str]) -> Self {
        self.aliases = aliases;
        self
    }

    /// This command with `keywords`.
    #[must_use]
    pub const fn with_keywords(mut self, keywords: &'static [&'static str]) -> Self {
        self.keywords = keywords;
        self
    }

    /// This command with `flags`.
    #[must_use]
    pub const fn with_flags(mut self, flags: CommandFlags) -> Self {
        self.flags = flags;
        self
    }

    /// This command with `parameters`.
    #[must_use]
    pub const fn with_parameters(mut self, parameters: StaticSettingsSchema) -> Self {
        self.parameters = Some(parameters);
        self
    }

    /// Whether the command carries any metadata, so the encoder writes the 3-field form
    /// `[id, title, meta]` instead of `[id, title]`.
    const fn has_metadata(&self) -> bool {
        !self.aliases.is_empty()
            || !self.keywords.is_empty()
            || !self.flags.is_empty()
            || self.parameters.is_some()
    }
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
            if let Err(message) = check_meta(command) {
                return Err(message);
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
        // `check` bounds every str, list and parameters schema far below `u32::MAX`, so
        // `too_large` stays false.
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
                    aliases: command.aliases.iter().map(|&alias| alias.into()).collect(),
                    keywords: command
                        .keywords
                        .iter()
                        .map(|&keyword| keyword.into())
                        .collect(),
                    flags: command.flags,
                    parameters: command.parameters.map(ToSchema::to_schema),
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
            if command.has_metadata() {
                writer.array(3);
                writer.str(command.id);
                writer.str(command.title);
                write_meta(&mut writer, command);
            } else {
                writer.array(2);
                writer.str(command.id);
                writer.str(command.title);
            }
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

const fn check_meta(command: &StaticCommand) -> Result<(), &'static str> {
    if let Err(message) = check_aliases(command.aliases) {
        return Err(message);
    }
    if let Err(message) = check_keywords(command.keywords) {
        return Err(message);
    }
    if !command.flags.fits() {
        return Err("a plannable command must be undoable and not sensitive");
    }
    if !command.flags.fits_plugin() {
        return Err("a plugin's command may be undoable and plannable only together, on a toggle");
    }
    if let Some(parameters) = &command.parameters
        && let Err(message) = check_parameters(parameters)
    {
        return Err(message);
    }
    Ok(())
}

const fn check_aliases(aliases: &[&str]) -> Result<(), &'static str> {
    if aliases.len() > MAX_ALIASES {
        return Err("a command may have at most 4 aliases");
    }
    let mut rest = aliases;
    while let [alias, tail @ ..] = rest {
        if !valid_len(alias, MAX_ALIAS_BYTES) {
            return Err("a command's alias must be 1 to 32 bytes");
        }
        rest = tail;
    }
    Ok(())
}

const fn check_keywords(keywords: &[&str]) -> Result<(), &'static str> {
    if keywords.len() > MAX_KEYWORDS {
        return Err("a command may have at most 8 keywords");
    }
    let mut rest = keywords;
    while let [keyword, tail @ ..] = rest {
        if !valid_len(keyword, MAX_KEYWORD_BYTES) {
            return Err("a command's keyword must be 1 to 32 bytes");
        }
        rest = tail;
    }
    Ok(())
}

const fn check_parameters(parameters: &StaticSettingsSchema) -> Result<(), &'static str> {
    if field_count(parameters.groups) > MAX_PARAMETER_FIELDS {
        return Err("a command's parameters may have at most 8 fields");
    }
    if has_style_group(parameters.groups) {
        return Err("a command's parameters may have no style groups");
    }
    if let Err(message) = check_static(parameters) {
        return Err(message);
    }
    if static_len(parameters) > MAX_PARAMETERS_BYTES {
        return Err("a command's parameters may encode to at most 4096 bytes");
    }
    Ok(())
}

const fn write_meta<const N: usize>(writer: &mut ConstWriter<N>, command: &StaticCommand) {
    writer.array(4);
    write_strs(writer, command.aliases);
    write_strs(writer, command.keywords);
    writer.uint(command.flags.bits());
    match &command.parameters {
        Some(parameters) => write_static_into(writer, parameters),
        None => writer.nil(),
    }
}

const fn write_strs<const N: usize>(writer: &mut ConstWriter<N>, values: &[&str]) {
    writer.array(values.len());
    let mut rest = values;
    while let [value, tail @ ..] = rest {
        writer.str(value);
        rest = tail;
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
