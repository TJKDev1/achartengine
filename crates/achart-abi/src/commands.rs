//! The commands a plugin offers the app, with their keybindings and context-menu entries
//! (ADR 0052, ADR 0075).
//!
//! A command is something the user runs, such as "mark the crosshair", by an id the plugin
//! picks and a title the app shows. A command may also carry aliases and keywords for the
//! command palette, flags saying whether undo takes it back, whether a plan may run it and
//! whether it is sensitive, a flag saying it turns something on or off (ADR 0078), and a
//! parameters schema when it takes arguments. A keybinding is
//! the chord the plugin suggests for one, and a menu entry puts one in a context menu. The app
//! lists them all, lets the user change the chords, and invokes a command, which reaches the
//! plugin's nodes as an [`Invocation`] through
//! [`HostRequest::HandleCommands`](crate::HostRequest::HandleCommands).
//!
//! The SDK writes a [`StaticCommands`] into the plugin's module at compile time, in the
//! [`SECTION`] custom section, with [`StaticCommands::encode`]. The host reads it back with
//! [`Commands::decode`] without running the plugin. A module without the section declares
//! nothing.
//!
//! # Layout
//!
//! The section holds one MessagePack value:
//!
//! | Value | Encoding |
//! |-------|----------|
//! | Commands | `[commands: [command, ...], keybindings: [keybinding, ...], menu: [entry, ...]]` |
//! | Command | `[id: str, title: str]` or `[id: str, title: str, meta]` |
//! | Meta | `[aliases: [str, ...], keywords: [str, ...], flags, parameters or nil]`; flags a sum of `1` undoable, `2` plannable, `4` sensitive and `8` toggle (a plugin's section may carry `1` and `2` only together and on a toggle), and `parameters` a [`SettingsSchema`] of at most 8 input fields and 4 KiB encoded, with no style groups |
//! | Keybinding | `[chord, command: str]` |
//! | Chord | `[modifiers, key]`; modifiers a sum of `1` Shift, `2` Control, `4` Alt, `8` Meta, `16` the primary modifier |
//! | Key | `[0, named]`, or `[1, character: str]`; named `0` Enter, `1` Escape, `2` Tab, `3` Space, `4` Backspace, `5` Delete, `6` left, `7` right, `8` up, `9` down, `10` Home, `11` End, `12` Page Up, `13` Page Down, `14` Shift, `15` Control, `16` Alt, `17` Meta, `18`..=`29` F1..=F12, `30` Menu |
//! | Menu entry | `[context, command: str]`; context `0` a chart's plot, `1` a node of the plugin |
//!
//! ABI 11 hosts omit Menu chords and their labels from the list sent to shells.
//! Plugins targeting older ABI 11 hosts should avoid suggesting Menu: those hosts
//! reject the whole commands section on tag 30.
//!
//! An invocation, the value of each result of a handle-commands call, is
//! `[command: str, point: [time, price: f64] or nil]` without arguments, or
//! `[command: str, point, arguments: bin]` with them, where `arguments` holds the encoded
//! [`Settings`] map.
//!
//! [`Commands::decode`] lists the rules the section must follow.

mod chord;
mod declared;

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use achart_core::Timestamp;

use crate::data::canonical;
use crate::manifest::valid_id;
use crate::read::Reader;
use crate::settings_schema::{SchemaLimits, SettingsSchema, StyleGroups, read_schema};
use crate::write::Writer;
use crate::{CallValue, DecodeError, Settings, SettingsCodec, TooLarge};

pub use chord::{Chord, ChordKey, primary_fits};
pub use declared::{
    StaticChord, StaticCommand, StaticCommands, StaticKey, StaticKeybinding, StaticMenuEntry,
};

/// The name of the custom section that holds the commands.
pub const SECTION: &str = "achart.commands";

/// How many commands, keybindings and menu entries a plugin may declare, each. The host reads
/// the section before the user approves the plugin, and checks each entry against the others
/// in its list, so a module can't make that check take long.
pub const MAX_COMMANDS: usize = 64;

/// The longest title of a command, in bytes. A title is a label in a menu or a list.
pub const MAX_TITLE_BYTES: usize = 64;

/// How many aliases a command may carry (ADR 0075).
pub const MAX_ALIASES: usize = 4;

/// How many keywords a command may carry (ADR 0075).
pub const MAX_KEYWORDS: usize = 8;

/// The longest alias of a command, in bytes (ADR 0075).
pub const MAX_ALIAS_BYTES: usize = 32;

/// The longest keyword of a command, in bytes (ADR 0075).
pub const MAX_KEYWORD_BYTES: usize = 32;

/// How many input fields a command's parameters schema may hold across all groups (ADR 0075).
pub const MAX_PARAMETER_FIELDS: usize = 8;

/// The most bytes a command's parameters schema may encode to: 4 KiB (ADR 0075).
pub const MAX_PARAMETERS_BYTES: usize = 4096;

// Bit positions of `CommandFlags` on the wire (ADR 0075).
const UNDOABLE_BIT: u64 = 1;
const PLANNABLE_BIT: u64 = 2;
const SENSITIVE_BIT: u64 = 4;
// Flag 8, toggle (ADR 0078).
const TOGGLE_BIT: u64 = 8;
const ALL_FLAGS_MASK: u64 = 0b1111;

/// The commands a plugin declares, with their keybindings and menu entries, as the host reads
/// them from the module.
#[expect(
    clippy::struct_field_names,
    reason = "the section's lists are its commands, keybindings and menu entries"
)]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Commands {
    /// The commands, each id once.
    pub commands: Vec<Command>,
    /// The chords the plugin suggests for its commands, each chord once.
    pub keybindings: Vec<Keybinding>,
    /// The context-menu entries, each context and command together once.
    pub menu: Vec<MenuEntry>,
}

/// A command a plugin or the app offers.
#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    /// The command's id, which follows [`valid_id`]'s rule, such as `mark`.
    pub id: String,
    /// What the app shows for it, 1 to [`MAX_TITLE_BYTES`] bytes, such as "Mark the crosshair".
    pub title: String,
    /// Names the palette matches as a title, at most [`MAX_ALIASES`], each 1 to
    /// [`MAX_ALIAS_BYTES`] bytes.
    pub aliases: Vec<String>,
    /// Words the palette matches below titles and aliases, at most [`MAX_KEYWORDS`], each 1 to
    /// [`MAX_KEYWORD_BYTES`] bytes.
    pub keywords: Vec<String>,
    /// What the command may do and whether undo takes it back.
    pub flags: CommandFlags,
    /// The command's parameters, if it takes arguments: a settings schema of at most
    /// [`MAX_PARAMETER_FIELDS`] input fields and [`MAX_PARAMETERS_BYTES`] encoded, with no
    /// style groups.
    pub parameters: Option<SettingsSchema>,
}

impl Command {
    /// A command with no aliases, keywords, flags or parameters.
    #[must_use]
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            aliases: Vec::new(),
            keywords: Vec::new(),
            flags: CommandFlags::NONE,
            parameters: None,
        }
    }

    /// This command with `aliases`.
    #[must_use]
    pub fn with_aliases(mut self, aliases: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.aliases = aliases.into_iter().map(Into::into).collect();
        self
    }

    /// This command with `keywords`.
    #[must_use]
    pub fn with_keywords(mut self, keywords: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.keywords = keywords.into_iter().map(Into::into).collect();
        self
    }

    /// This command with `flags`.
    #[must_use]
    pub fn with_flags(mut self, flags: CommandFlags) -> Self {
        self.flags = flags;
        self
    }

    /// This command with `parameters`.
    #[must_use]
    pub fn with_parameters(mut self, parameters: SettingsSchema) -> Self {
        self.parameters = Some(parameters);
        self
    }
}

/// Flags on a [`Command`] (ADR 0075, ADR 0078).
///
/// `plannable` needs `undoable` and excludes `sensitive` ([`fits`](Self::fits)). A plugin's
/// `achart.commands` section may carry `undoable` and `plannable` only together and on a
/// toggle ([`fits_plugin`](Self::fits_plugin)): undo can't take back what a plugin's node did,
/// but it can invoke a toggle again, which flips it back (#512).
#[expect(
    clippy::struct_excessive_bools,
    reason = "each field is one bit of the flags sum on the wire"
)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommandFlags {
    /// The command's whole effect is graph host edits and app edits, which undo takes back.
    pub undoable: bool,
    /// The command may be a step of a plan. Needs `undoable` and excludes `sensitive`.
    pub plannable: bool,
    /// The command sends an order, changes a grant, or enters or uses a key or a secret.
    /// Excludes `plannable`.
    pub sensitive: bool,
    /// The command turns something on or off, and its plugin reports whether it is on with
    /// [`HostRequest::CommandState`](crate::HostRequest::CommandState), so the app can mark it
    /// (ADR 0078).
    pub toggle: bool,
}

impl CommandFlags {
    /// No flags set.
    pub const NONE: Self = Self {
        undoable: false,
        plannable: false,
        sensitive: false,
        toggle: false,
    };

    /// Undoable alone (bit `1`). For the app's own commands only.
    pub const UNDOABLE: Self = Self {
        undoable: true,
        ..Self::NONE
    };

    /// Undoable and plannable (bits `1 + 2 = 3`). For the app's own commands only.
    pub const PLANNABLE: Self = Self {
        undoable: true,
        plannable: true,
        ..Self::NONE
    };

    /// A toggle that is undoable and plannable (bits `1 + 2 + 8 = 11`), the only way a plugin's
    /// command may be a step of a plan (#512).
    pub const PLANNABLE_TOGGLE: Self = Self {
        undoable: true,
        plannable: true,
        toggle: true,
        ..Self::NONE
    };

    /// Sensitive alone (bit `4`).
    pub const SENSITIVE: Self = Self {
        sensitive: true,
        ..Self::NONE
    };

    /// Toggle alone (bit `8`).
    pub const TOGGLE: Self = Self {
        toggle: true,
        ..Self::NONE
    };

    /// Whether the flags follow the general rules: `plannable` needs `undoable` and excludes
    /// `sensitive`.
    #[must_use]
    pub const fn fits(self) -> bool {
        !self.plannable || (self.undoable && !self.sensitive)
    }

    /// Whether a plugin's `achart.commands` section may carry these flags: neither `undoable`
    /// nor `plannable`, or both on a toggle.
    #[must_use]
    pub const fn fits_plugin(self) -> bool {
        match (self.undoable, self.plannable) {
            (false, false) => true,
            (true, true) => self.toggle,
            (true, false) | (false, true) => false,
        }
    }

    /// Whether no flag is set.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        !self.undoable && !self.plannable && !self.sensitive && !self.toggle
    }

    /// The flags as a sum of `1` undoable, `2` plannable, `4` sensitive and `8` toggle.
    #[must_use]
    pub const fn bits(self) -> u64 {
        UNDOABLE_BIT * self.undoable as u64
            + PLANNABLE_BIT * self.plannable as u64
            + SENSITIVE_BIT * self.sensitive as u64
            + TOGGLE_BIT * self.toggle as u64
    }

    /// The flags whose bits `bits` are, or `None` past the four bits (`0..=15`) or for a
    /// combination [`fits`](Self::fits) refuses (`2`, `6` and `7`, with or without `8`).
    #[must_use]
    pub const fn from_bits(bits: u64) -> Option<Self> {
        if bits & !ALL_FLAGS_MASK != 0 {
            return None;
        }
        let flags = Self {
            undoable: bits & UNDOABLE_BIT != 0,
            plannable: bits & PLANNABLE_BIT != 0,
            sensitive: bits & SENSITIVE_BIT != 0,
            toggle: bits & TOGGLE_BIT != 0,
        };
        if flags.fits() { Some(flags) } else { None }
    }
}

/// Whether the user can see and run a command. A plugin reports it for its own commands with
/// [`HostRequest::CommandAvailability`](crate::HostRequest::CommandAvailability), for example
/// while a command has nothing to act on (ADR 0078).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Availability {
    /// Listed and runnable, as every command is until its plugin says otherwise.
    #[default]
    Enabled,
    /// Listed but not runnable: a menu or the rail shows it greyed, and the palette leaves it
    /// out.
    Disabled,
    /// Neither listed nor runnable.
    Hidden,
}

impl Availability {
    /// Every availability, in the order of their tags, for code that covers each one.
    pub const ALL: [Self; 3] = [Self::Enabled, Self::Disabled, Self::Hidden];

    /// The availability's tag on the wire: `0` enabled, `1` disabled, `2` hidden.
    #[must_use]
    pub const fn tag(self) -> u64 {
        match self {
            Self::Enabled => 0,
            Self::Disabled => 1,
            Self::Hidden => 2,
        }
    }

    /// The availability whose tag is `tag`, or `None` past `2`.
    #[must_use]
    pub const fn from_tag(tag: u64) -> Option<Self> {
        match tag {
            0 => Some(Self::Enabled),
            1 => Some(Self::Disabled),
            2 => Some(Self::Hidden),
            _ => None,
        }
    }

    /// Whether the user can run the command: only an enabled one.
    #[must_use]
    pub const fn can_run(self) -> bool {
        matches!(self, Self::Enabled)
    }

    /// Reads an availability's tag.
    pub(crate) fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        const EXPECTED: &str = "an availability: 0 enabled, 1 disabled or 2 hidden";
        let at = reader.at();
        Self::from_tag(reader.uint(EXPECTED)?).ok_or(crate::read::malformed(EXPECTED, at))
    }
}

impl fmt::Display for Availability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Enabled => "enabled",
            Self::Disabled => "disabled",
            Self::Hidden => "hidden",
        })
    }
}

/// The chord a plugin suggests for one of its commands. The user may change it, and the app
/// decides which command runs when two plugins suggest one chord.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keybinding {
    /// The keys.
    pub chord: Chord,
    /// The id of the command it runs.
    pub command: String,
}

/// A command in a context menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuEntry {
    /// Which menu it goes in.
    pub context: MenuContext,
    /// The id of the command it runs.
    pub command: String,
}

/// Which context menu an entry goes in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuContext {
    /// The menu of a chart's plot. The invocation carries the point the user clicked, and
    /// reaches every node of the plugin that handles commands.
    Chart,
    /// The menu of one of the plugin's nodes, such as its series on a chart. The invocation
    /// reaches that node only.
    Node,
}

impl MenuContext {
    /// The context's number in the section.
    pub(crate) const fn tag(self) -> u64 {
        match self {
            Self::Chart => 0,
            Self::Node => 1,
        }
    }

    pub(crate) fn from_tag(tag: u64) -> Option<Self> {
        [Self::Chart, Self::Node]
            .into_iter()
            .find(|context| context.tag() == tag)
    }
}

impl Commands {
    /// Decodes the contents of a plugin's [`SECTION`].
    ///
    /// The commands follow these rules, which the SDK's `const` check applies too:
    ///
    /// - Each list has at most [`MAX_COMMANDS`] entries.
    /// - Each command's id follows [`valid_id`]'s rule and appears once, and its title is 1 to
    ///   [`MAX_TITLE_BYTES`] bytes.
    /// - A command may omit metadata (`[id, title]`) or carry `[aliases, keywords, flags,
    ///   parameters or nil]`:
    ///   - At most [`MAX_ALIASES`] aliases of 1 to [`MAX_ALIAS_BYTES`] bytes each.
    ///   - At most [`MAX_KEYWORDS`] keywords of 1 to [`MAX_KEYWORD_BYTES`] bytes each.
    ///   - Flags are a sum of `4` (sensitive) and `8` (toggle), or `11`: undoable (`1`) and
    ///     plannable (`2`) only together and on a toggle, and no unknown bit.
    ///   - Parameters, when present, are a [`SettingsSchema`] of at most
    ///     [`MAX_PARAMETER_FIELDS`] input fields and [`MAX_PARAMETERS_BYTES`] encoded, with no
    ///     style groups.
    /// - Each keybinding and menu entry names a command in the list.
    /// - A chord appears once, and a character key is one character, not an upper-case ASCII
    ///   letter, since Shift is a modifier, nor a space or control character, which are named
    ///   keys or type nothing.
    /// - A chord with the primary modifier holds neither Control nor Meta ([`primary_fits`]).
    /// - A context and a command appear together once.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one value that follows the layout and the
    /// rules.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        reader.fields(3, "commands: an array of 3")?;
        let commands = read_commands(&mut reader)?;
        let keybindings = read_keybindings(&mut reader, &commands)?;
        let menu = read_menu(&mut reader, &commands)?;
        reader.end()?;
        Ok(Self {
            commands,
            keybindings,
            menu,
        })
    }

    /// Whether the command `id` is one the plugin declares as a toggle (ADR 0078).
    #[must_use]
    pub fn is_toggle(&self, id: &str) -> bool {
        self.command(id).is_some_and(|command| command.flags.toggle)
    }

    /// Whether the plugin declares no command.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// The command with id `id`, if the plugin declares it.
    #[must_use]
    pub fn command(&self, id: &str) -> Option<&Command> {
        self.commands.iter().find(|command| command.id == id)
    }
}

/// Metadata decoded from a command's optional third field.
#[derive(Default)]
struct CommandMeta {
    aliases: Vec<String>,
    keywords: Vec<String>,
    flags: CommandFlags,
    parameters: Option<SettingsSchema>,
}

/// Limits and messages for reading a list of aliases or keywords, a command's or a settings
/// field's (ADR 0077).
pub(crate) struct TermLimits {
    pub(crate) max_count: usize,
    pub(crate) max_bytes: usize,
    pub(crate) expected_list: &'static str,
    pub(crate) expected_item: &'static str,
}

const ALIAS_LIMITS: TermLimits = TermLimits {
    max_count: MAX_ALIASES,
    max_bytes: MAX_ALIAS_BYTES,
    expected_list: "a command's aliases: an array of at most 4",
    expected_item: "a command's alias: a str of 1 to 32 bytes",
};

const KEYWORD_LIMITS: TermLimits = TermLimits {
    max_count: MAX_KEYWORDS,
    max_bytes: MAX_KEYWORD_BYTES,
    expected_list: "a command's keywords: an array of at most 8",
    expected_item: "a command's keyword: a str of 1 to 32 bytes",
};

const PARAMETER_LIMITS: SchemaLimits<'static> = SchemaLimits {
    style_groups: StyleGroups::Refused,
    refused_style: "a command parameter group: inputs, with no style groups",
    max_fields: MAX_PARAMETER_FIELDS,
    too_many_fields: "a command's parameters: at most 8 fields",
    plugin: None,
};

fn read_commands(reader: &mut Reader<'_>) -> Result<Vec<Command>, DecodeError> {
    const EXPECTED: &str = "commands: an array of at most 64 [id, title] or [id, title, meta], \
                            each id once";
    const EXPECTED_ID: &str = "a command's id: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'";
    const EXPECTED_TITLE: &str = "a command's title: a str of 1 to 64 bytes";
    let len = read_len(reader, EXPECTED)?;
    let mut commands: Vec<Command> = reader.vec_for(len);
    for _ in 0..len {
        let at = reader.at();
        let fields = reader.array(EXPECTED)?;
        if fields != 2 && fields != 3 {
            return Err(malformed(EXPECTED, at));
        }
        let id_at = reader.at();
        let id = reader.str(EXPECTED_ID)?;
        if !valid_id(id) {
            return Err(malformed(EXPECTED_ID, id_at));
        }
        if commands.iter().any(|command| command.id == id) {
            return Err(malformed(EXPECTED, at));
        }
        let title_at = reader.at();
        let title = reader.str(EXPECTED_TITLE)?;
        if !valid_title(title) {
            return Err(malformed(EXPECTED_TITLE, title_at));
        }
        let meta = if fields == 3 {
            read_meta(reader)?
        } else {
            CommandMeta::default()
        };
        commands.push(Command {
            id: id.into(),
            title: title.into(),
            aliases: meta.aliases,
            keywords: meta.keywords,
            flags: meta.flags,
            parameters: meta.parameters,
        });
    }
    Ok(commands)
}

fn read_meta(reader: &mut Reader<'_>) -> Result<CommandMeta, DecodeError> {
    reader.fields(
        4,
        "command metadata: [aliases, keywords, flags, parameters or nil]",
    )?;
    let aliases = read_terms(reader, &ALIAS_LIMITS)?;
    let keywords = read_terms(reader, &KEYWORD_LIMITS)?;
    let flags = read_flags(reader)?;
    let parameters = read_parameters(reader)?;
    Ok(CommandMeta {
        aliases,
        keywords,
        flags,
        parameters,
    })
}

pub(crate) fn read_terms(
    reader: &mut Reader<'_>,
    limits: &TermLimits,
) -> Result<Vec<String>, DecodeError> {
    let at = reader.at();
    let len = reader.array(limits.expected_list)?;
    if len > limits.max_count {
        return Err(malformed(limits.expected_list, at));
    }
    let mut terms: Vec<String> = reader.vec_for(len);
    for _ in 0..len {
        let item_at = reader.at();
        let term = reader.str(limits.expected_item)?;
        if !valid_len(term, limits.max_bytes) {
            return Err(malformed(limits.expected_item, item_at));
        }
        terms.push(term.into());
    }
    Ok(terms)
}

fn read_flags(reader: &mut Reader<'_>) -> Result<CommandFlags, DecodeError> {
    const EXPECTED: &str = "a command's flags: a sum of 4 (sensitive) and 8 (toggle), or 11 \
                            (undoable, plannable and toggle)";
    let at = reader.at();
    let bits = reader.uint(EXPECTED)?;
    CommandFlags::from_bits(bits)
        .filter(|flags| flags.fits_plugin())
        .ok_or_else(|| malformed(EXPECTED, at))
}

fn read_parameters(reader: &mut Reader<'_>) -> Result<Option<SettingsSchema>, DecodeError> {
    if reader.nil() {
        return Ok(None);
    }
    let start = reader.at();
    let schema = read_schema(reader, PARAMETER_LIMITS)?;
    if reader.at() - start > MAX_PARAMETERS_BYTES {
        return Err(malformed(
            "a command's parameters: at most 4096 bytes encoded",
            start,
        ));
    }
    Ok(Some(schema))
}

fn read_keybindings(
    reader: &mut Reader<'_>,
    commands: &[Command],
) -> Result<Vec<Keybinding>, DecodeError> {
    const EXPECTED: &str = "keybindings: an array of at most 64 [chord, command], each chord \
                            once and each command declared";
    let len = read_len(reader, EXPECTED)?;
    let mut keybindings: Vec<Keybinding> = reader.vec_for(len);
    for _ in 0..len {
        let at = reader.at();
        reader.fields(2, EXPECTED)?;
        let chord = Chord::read(reader)?;
        let command = reader.str(EXPECTED)?;
        let declared = commands.iter().any(|declared| declared.id == command);
        if !declared || keybindings.iter().any(|binding| binding.chord == chord) {
            return Err(malformed(EXPECTED, at));
        }
        keybindings.push(Keybinding {
            chord,
            command: command.into(),
        });
    }
    Ok(keybindings)
}

fn read_menu(reader: &mut Reader<'_>, commands: &[Command]) -> Result<Vec<MenuEntry>, DecodeError> {
    const EXPECTED: &str = "menu entries: an array of at most 64 [context, command], each pair \
                            once and each command declared";
    const EXPECTED_CONTEXT: &str = "a menu's context: 0 a chart or 1 a node";
    let len = read_len(reader, EXPECTED)?;
    let mut menu: Vec<MenuEntry> = reader.vec_for(len);
    for _ in 0..len {
        let at = reader.at();
        reader.fields(2, EXPECTED)?;
        let context_at = reader.at();
        let context = MenuContext::from_tag(reader.uint(EXPECTED_CONTEXT)?)
            .ok_or_else(|| malformed(EXPECTED_CONTEXT, context_at))?;
        let command = reader.str(EXPECTED)?;
        let declared = commands.iter().any(|declared| declared.id == command);
        let repeated = menu
            .iter()
            .any(|entry| entry.context == context && entry.command == command);
        if !declared || repeated {
            return Err(malformed(EXPECTED, at));
        }
        menu.push(MenuEntry {
            context,
            command: command.into(),
        });
    }
    Ok(menu)
}

/// The length of a list of at most [`MAX_COMMANDS`] entries.
fn read_len(reader: &mut Reader<'_>, expected: &'static str) -> Result<usize, DecodeError> {
    let at = reader.at();
    let len = reader.array(expected)?;
    if len > MAX_COMMANDS {
        return Err(malformed(expected, at));
    }
    Ok(len)
}

/// Whether `title` is 1 to [`MAX_TITLE_BYTES`] bytes.
const fn valid_title(title: &str) -> bool {
    valid_len(title, MAX_TITLE_BYTES)
}

/// Whether `terms` has at most `max_count` entries of 1 to `max_bytes` bytes each.
pub(crate) const fn terms_fit(terms: &[&str], max_count: usize, max_bytes: usize) -> bool {
    if terms.len() > max_count {
        return false;
    }
    let mut rest = terms;
    while let [term, tail @ ..] = rest {
        if !valid_len(term, max_bytes) {
            return false;
        }
        rest = tail;
    }
    true
}

/// Whether `value` is 1 to `max` bytes.
const fn valid_len(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max
}

fn malformed(expected: &'static str, at: usize) -> DecodeError {
    DecodeError::Malformed { expected, at }
}

/// The app running one of the plugin's commands, the value of each result of a
/// [`HostRequest::HandleCommands`](crate::HostRequest::HandleCommands) call.
///
/// Without arguments it encodes as `[command: str, point]`. With arguments it encodes as
/// `[command: str, point, arguments: bin]`, where the `bin` holds the encoded [`Settings`]
/// map. Only a command that declares parameters receives arguments (ADR 0075).
#[derive(Clone, Debug, PartialEq)]
pub struct Invocation {
    /// The id of the command.
    pub command: String,
    /// Where on a chart the user ran it, from a chart's context menu, or `None` from a
    /// keybinding or anywhere else.
    pub point: Option<ChartPoint>,
    /// The command's arguments, or `None` when none were passed, such as from a keybinding,
    /// in which case the plugin uses its parameters schema's defaults.
    pub arguments: Option<Settings>,
}

/// A point on a chart, in the chart's own units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChartPoint {
    /// The time under the point.
    pub time: Timestamp,
    /// The price, or whatever the plot's vertical axis shows, under the point.
    pub price: f64,
}

impl CallValue for Invocation {
    fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let arguments = self
            .arguments
            .as_ref()
            .map(SettingsCodec::encode)
            .transpose()?;
        let mut writer = Writer::new();
        writer.array(if arguments.is_some() { 3 } else { 2 });
        writer.str(&self.command);
        match self.point {
            Some(point) => {
                writer.array(2);
                writer.int(point.time.0);
                writer.f64(point.price);
            }
            None => writer.nil(),
        }
        if let Some(bytes) = arguments {
            writer.bin_len(bytes.len());
            writer.raw(&bytes);
        }
        writer.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        const EXPECTED: &str = "an invocation: an array of 2 or 3";
        let mut reader = Reader::new(bytes);
        let fields = reader.array(EXPECTED)?;
        if fields != 2 && fields != 3 {
            return Err(malformed(EXPECTED, 0));
        }
        let command = reader.str("a command's id: a str")?.into();
        let point = if reader.nil() {
            None
        } else {
            reader.fields(2, "a point: nil or an array of 2")?;
            let time = Timestamp(reader.int("a point's time: an integer")?);
            let price = canonical(reader.f64("a point's price: an f64")?);
            Some(ChartPoint { time, price })
        };
        let arguments = if fields == 3 {
            let raw = reader.bin("command arguments: a bin")?;
            let payload_start = reader.at() - raw.len();
            let settings = Settings::decode(raw)
                .map_err(|error| shift_arguments_error(error, payload_start))?;
            Some(settings)
        } else {
            None
        };
        reader.end()?;
        Ok(Self {
            command,
            point,
            arguments,
        })
    }
}

/// Shifts a [`DecodeError`] from decoding `arguments: bin` into the outer invocation's offsets.
fn shift_arguments_error(error: DecodeError, payload_start: usize) -> DecodeError {
    match error {
        DecodeError::Malformed { expected, at } => DecodeError::Malformed {
            expected,
            at: payload_start + at,
        },
        DecodeError::TrailingBytes { at } => DecodeError::Malformed {
            expected: "command arguments: one settings map",
            at: payload_start + at,
        },
        DecodeError::InvalidDataset(error) => DecodeError::InvalidDataset(error),
    }
}

#[cfg(test)]
mod tests;
