//! The commands a plugin offers the app, with their keybindings and context-menu entries
//! (ADR 0052).
//!
//! A command is something the user runs, such as "mark the crosshair", by an id the plugin
//! picks and a title the app shows. A keybinding is the chord the plugin suggests for one, and
//! a menu entry puts one in a context menu. The app lists them all, lets the user change the
//! chords, and invokes a command, which reaches the plugin's nodes as an [`Invocation`] through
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
//! | Command | `[id: str, title: str]` |
//! | Keybinding | `[chord, command: str]` |
//! | Chord | `[modifiers, key]`; modifiers a sum of `1` Shift, `2` Control, `4` Alt, `8` Meta, `16` the primary modifier |
//! | Key | `[0, named]`, or `[1, character: str]`; named `0` Enter, `1` Escape, `2` Tab, `3` Space, `4` Backspace, `5` Delete, `6` left, `7` right, `8` up, `9` down, `10` Home, `11` End, `12` Page Up, `13` Page Down, `14` Shift, `15` Control, `16` Alt, `17` Meta |
//! | Menu entry | `[context, command: str]`; context `0` a chart's plot, `1` a node of the plugin |
//!
//! An invocation, the value of each result of a handle-commands call, is
//! `[command: str, point: [time, price: f64] or nil]`.
//!
//! [`Commands::decode`] lists the rules the section must follow.

mod chord;
mod declared;

use alloc::string::String;
use alloc::vec::Vec;

use achart_core::Timestamp;

use crate::data::canonical;
use crate::manifest::valid_id;
use crate::read::Reader;
use crate::write::Writer;
use crate::{CallValue, DecodeError, TooLarge};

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

/// The commands a plugin declares, with their keybindings and menu entries, as the host reads
/// them from the module.
#[expect(
    clippy::struct_field_names,
    reason = "the section's lists are its commands, keybindings and menu entries"
)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Commands {
    /// The commands, each id once.
    pub commands: Vec<Command>,
    /// The chords the plugin suggests for its commands, each chord once.
    pub keybindings: Vec<Keybinding>,
    /// The context-menu entries, each context and command together once.
    pub menu: Vec<MenuEntry>,
}

/// A command a plugin offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    /// The command's id, which follows [`valid_id`]'s rule, such as `mark`.
    pub id: String,
    /// What the app shows for it, 1 to [`MAX_TITLE_BYTES`] bytes, such as "Mark the crosshair".
    pub title: String,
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

fn read_commands(reader: &mut Reader<'_>) -> Result<Vec<Command>, DecodeError> {
    const EXPECTED: &str = "commands: an array of at most 64 [id, title], each id once";
    const EXPECTED_ID: &str = "a command's id: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'";
    const EXPECTED_TITLE: &str = "a command's title: a str of 1 to 64 bytes";
    let len = read_len(reader, EXPECTED)?;
    let mut commands: Vec<Command> = reader.vec_for(len);
    for _ in 0..len {
        let at = reader.at();
        reader.fields(2, EXPECTED)?;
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
        commands.push(Command {
            id: id.into(),
            title: title.into(),
        });
    }
    Ok(commands)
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
    !title.is_empty() && title.len() <= MAX_TITLE_BYTES
}

fn malformed(expected: &'static str, at: usize) -> DecodeError {
    DecodeError::Malformed { expected, at }
}

/// The app running one of the plugin's commands, the value of each result of a
/// [`HostRequest::HandleCommands`](crate::HostRequest::HandleCommands) call.
#[derive(Clone, Debug, PartialEq)]
pub struct Invocation {
    /// The id of the command.
    pub command: String,
    /// Where on a chart the user ran it, from a chart's context menu, or `None` from a
    /// keybinding or anywhere else.
    pub point: Option<ChartPoint>,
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
        let mut writer = Writer::new();
        writer.array(2);
        writer.str(&self.command);
        match self.point {
            Some(point) => {
                writer.array(2);
                writer.int(point.time.0);
                writer.f64(point.price);
            }
            None => writer.nil(),
        }
        writer.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        reader.fields(2, "an invocation: an array of 2")?;
        let command = reader.str("a command's id: a str")?.into();
        let point = if reader.nil() {
            None
        } else {
            reader.fields(2, "a point: nil or an array of 2")?;
            let time = Timestamp(reader.int("a point's time: an integer")?);
            let price = canonical(reader.f64("a point's price: an f64")?);
            Some(ChartPoint { time, price })
        };
        reader.end()?;
        Ok(Self { command, point })
    }
}

#[cfg(test)]
mod tests;
