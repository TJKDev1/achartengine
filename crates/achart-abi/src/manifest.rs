//! A plugin's manifest: its id, version, roles and permissions, with an optional display name,
//! icon, author and summary, in a custom section of its module (ADR 0012).
//!
//! The SDK writes a [`StaticManifest`] into the module at compile time, with
//! [`StaticManifest::encode`], which runs in `const`. The host reads the section back with
//! [`Manifest::decode`] before it runs any of the plugin's code.

use alloc::string::String;
use alloc::vec::Vec;
use core::{fmt, mem};

use crate::DecodeError;
use crate::const_write::ConstWriter;
use crate::message::{ABI_VERSION, read_abi_version};
use crate::read::{Reader, malformed};

/// The name of the custom section that holds the manifest.
pub const SECTION: &str = "achart.manifest";

/// The longest id a plugin may have, in bytes.
pub const MAX_ID_LEN: usize = 64;

/// The longest display name a plugin may have, in UTF-8 bytes.
pub const MAX_NAME_LEN: usize = 64;

/// The longest author a plugin may name, in UTF-8 bytes.
pub const MAX_AUTHOR_LEN: usize = 64;

/// The longest summary a plugin may have, in UTF-8 bytes. ADR 0012 says why it is this long.
pub const MAX_SUMMARY_LEN: usize = 120;

/// How many fields every manifest has: the ABI version, id, version, roles and permissions.
const FIELDS: usize = 5;

/// How many optional fields may follow: the display name, icon, author and summary, in the order
/// the ABI gained them. A manifest ends with the last one it has, and those before it that it
/// lacks are nil.
const OPTIONAL_FIELDS: usize = 4;

/// The tags of [`Permission`]'s variants.
const NET: u64 = 0;
const STORAGE: u64 = 1;
const SECRETS: u64 = 2;
const ORDERS: u64 = 3;
const READ_GRAPH: u64 = 4;
const NOTIFY: u64 = 5;
const CLIPBOARD: u64 = 6;
const FILES_PICK: u64 = 7;
const BUS: u64 = 8;
const USER_HOSTS: u64 = 9;

/// A role a plugin exports (DESIGN §6.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Indicators and analytics: a graph node that computes outputs from inputs.
    Compute,
    /// Side effects out of the app, such as an alert: a graph node with inputs and no outputs,
    /// which speaks the compute messages (ADR 0029).
    Sink,
    /// A kind of drawing, such as a trendline: answers the tool messages, Create, Drag and
    /// Draw, and keeps nothing between them (ADR 0038, ADR 0048).
    Tool,
    /// A kind of series, such as candles: answers the series messages, Bind, Feed and Draw
    /// series, and keeps a copy of its inputs' rows between them (ADR 0065).
    Series,
    /// A UI surface in a window, such as a watchlist: a graph node that speaks the compute
    /// messages and, between steps, answers the panel messages, Theme, View, Input
    /// and App data (ADR 0063, ADR 0102).
    Panel,
    /// The app's whole interface: one instance outside the graph that arranges every window and
    /// answers the shell messages (ADR 0064). A plugin with it may ask for no permissions and
    /// declare no services.
    Shell,
}

impl Role {
    const fn tag(self) -> u64 {
        match self {
            Self::Compute => 0,
            Self::Sink => 1,
            Self::Tool => 2,
            Self::Series => 3,
            Self::Panel => 4,
            Self::Shell => 5,
        }
    }

    const fn from_tag(tag: u64) -> Option<Self> {
        match tag {
            0 => Some(Self::Compute),
            1 => Some(Self::Sink),
            2 => Some(Self::Tool),
            3 => Some(Self::Series),
            4 => Some(Self::Panel),
            5 => Some(Self::Shell),
            _ => None,
        }
    }
}

/// Which orders a plugin with the `orders` permission may submit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orders {
    /// Paper trading only.
    Paper,
    /// Live orders too, which the user confirms separately (DESIGN §8).
    Live,
}

/// A permission a plugin asks for (DESIGN §8), as the host reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Permission {
    /// Outbound network to these hosts only.
    Net(Vec<String>),
    /// A private key-value store and file area.
    Storage,
    /// Requests the host signs or authenticates with these secrets, which the plugin never
    /// sees (ADR 0026). Each name follows [`valid_id`]'s rule.
    Secrets(Vec<String>),
    /// Submitting orders to a broker node.
    Orders(Orders),
    /// Observing other nodes' outputs beyond the plugin's wired inputs.
    ReadGraph,
    /// OS notifications and sounds.
    Notify,
    /// The clipboard.
    Clipboard,
    /// A file the user picks through a dialog.
    FilesPick,
    /// Publishing and subscribing to these topics of the bus (ADR 0029). Each topic follows
    /// [`valid_id`]'s rule.
    Bus {
        /// The topics the plugin may publish on.
        publish: Vec<String>,
        /// The topics the plugin may subscribe to.
        subscribe: Vec<String>,
    },
    /// Outbound network to the hosts the user names when they approve the plugin, granted as
    /// [`Permission::Net`] hosts (ADR 0029). A webhook sink asks for it, since its host is the
    /// user's choice.
    UserHosts,
}

/// What a manifest is, as a decode error says it.
const EXPECTED_MANIFEST: &str = "a manifest: an array of 5 to 9";
/// What a valid id is, as a decode error says it.
const EXPECTED_ID: &str = "an id: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'";
/// What a valid display name is, as a decode error says it.
const EXPECTED_NAME: &str = "a display name: 1 to 64 bytes, no leading or trailing whitespace, \
     control or invisible characters, or bare joiners or variation selectors";
/// What a valid author is, as a decode error says it.
const EXPECTED_AUTHOR: &str = "an author: 1 to 64 bytes, by the rules of a display name";
/// What a valid summary is, as a decode error says it.
const EXPECTED_SUMMARY: &str = "a summary: 1 to 120 bytes, by the rules of a display name";
/// What a valid icon name is, as a decode error says it.
const EXPECTED_ICON: &str = "an icon's name: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'";
/// What a shell's permissions are, as a decode error says it.
const EXPECTED_SHELL_PERMISSIONS: &str = "a shell's permissions: none";
/// What a valid version is, as a decode error says it.
const EXPECTED_VERSION: &str = "a version: a str that isn't empty";

/// A plugin's manifest, as the host reads it from the module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    /// The plugin's id, such as `achart.sma`.
    pub id: String,
    /// The plugin's version, from its crate.
    pub version: String,
    /// The roles the plugin exports, each once.
    pub roles: Vec<Role>,
    /// The permissions the plugin asks for, at most one of each kind.
    pub permissions: Vec<Permission>,
    /// The plugin's short human-readable display name, such as `"Kraken"`, if declared.
    pub name: Option<String>,
    /// The name of the `achart-ui` icon that stands for the plugin, such as `trend-line`, if
    /// declared. It follows [`valid_id`]'s rule. The host doesn't check that the icon exists
    /// (ADR 0012).
    pub icon: Option<String>,
    /// Who made the plugin, such as `"Kite Labs"`, if declared. This is the plugin's own claim,
    /// which nothing checks, and whatever shows it says so (ADR 0012).
    pub author: Option<String>,
    /// What the plugin does, in one line, if declared. Like [`author`](Self::author), it is the
    /// plugin's own claim.
    pub summary: Option<String>,
}

impl Manifest {
    /// A manifest with nothing in it, to fill in the rest of a literal from:
    /// `Manifest { id, version, roles, permissions, ..Manifest::BLANK }`. On its own it breaks
    /// the rules [`decode`](Self::decode) applies.
    pub const BLANK: Self = Self {
        id: String::new(),
        version: String::new(),
        roles: Vec::new(),
        permissions: Vec::new(),
        name: None,
        icon: None,
        author: None,
        summary: None,
    };

    /// The plugin's display name, falling back to its [`id`](Self::id) when it declares none.
    #[must_use]
    pub fn display_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }

    /// Decodes the contents of a plugin's [`SECTION`].
    ///
    /// # Errors
    ///
    /// [`ManifestError::AbiVersion`] if the plugin was built for another [`ABI_VERSION`],
    /// [`ManifestError::UnknownRole`] if it exports a role this host has no number for, and
    /// [`ManifestError::Decode`] if `bytes` isn't exactly one manifest that follows ADR 0012,
    /// such as a shell's that asks for a permission (ADR 0064).
    pub fn decode(bytes: &[u8]) -> Result<Self, ManifestError> {
        let mut reader = Reader::new(bytes);
        // The field count is checked after the ABI version, because another version's manifest
        // may have a different number of fields.
        let fields = reader.array(EXPECTED_MANIFEST)?;
        let abi_version = read_abi_version(&mut reader)?;
        if abi_version != ABI_VERSION {
            return Err(ManifestError::AbiVersion(abi_version));
        }
        let optional = fields
            .checked_sub(FIELDS)
            .filter(|&optional| optional <= OPTIONAL_FIELDS)
            .ok_or_else(|| malformed(EXPECTED_MANIFEST, 0))?;
        let at = reader.at();
        let id = reader.str("an id: a str")?;
        if !valid_id(id) {
            return Err(malformed(EXPECTED_ID, at).into());
        }
        let at = reader.at();
        let version = reader.str("a version: a str")?;
        if version.is_empty() {
            return Err(malformed(EXPECTED_VERSION, at).into());
        }
        let roles = read_roles(&mut reader)?;
        let at = reader.at();
        let permissions = read_permissions(&mut reader)?;
        if roles.contains(&Role::Shell) && !permissions.is_empty() {
            return Err(malformed(EXPECTED_SHELL_PERMISSIONS, at).into());
        }
        let mut optional = OptionalFields {
            reader: &mut reader,
            left: optional,
        };
        let name = optional.next(EXPECTED_NAME, valid_name)?;
        let icon = optional.next(EXPECTED_ICON, valid_id)?;
        let author = optional.next(EXPECTED_AUTHOR, valid_author)?;
        let summary = optional.next(EXPECTED_SUMMARY, valid_summary)?;
        let manifest = Self {
            id: id.into(),
            version: version.into(),
            roles,
            permissions,
            name,
            icon,
            author,
            summary,
        };
        reader.end()?;
        Ok(manifest)
    }
}

/// The optional strs at the end of a manifest, read in order.
struct OptionalFields<'r, 'b> {
    reader: &'r mut Reader<'b>,
    /// How many of them the manifest still has.
    left: usize,
}

impl OptionalFields<'_, '_> {
    /// The next field, which must pass `valid`, or `None` if the manifest has ended or has nil
    /// there. The last field a manifest has can't be nil, since the encoder writes the shortest
    /// form.
    fn next(
        &mut self,
        expected: &'static str,
        valid: fn(&str) -> bool,
    ) -> Result<Option<String>, DecodeError> {
        let Some(after) = self.left.checked_sub(1) else {
            return Ok(None);
        };
        self.left = after;
        if after > 0 && self.reader.nil() {
            return Ok(None);
        }
        let at = self.reader.at();
        let text = self.reader.str(expected)?;
        if !valid(text) {
            return Err(malformed(expected, at));
        }
        Ok(Some(text.into()))
    }
}

/// Reads the roles. A role this host has no number for is [`ManifestError::UnknownRole`]
/// rather than a decode error, since new roles come in minor versions (DESIGN §6.5).
fn read_roles(reader: &mut Reader<'_>) -> Result<Vec<Role>, ManifestError> {
    const EXPECTED: &str = "roles: an array of at least one role, each once";
    const EXPECTED_ROLE: &str = "a role: an integer";
    let at = reader.at();
    let len = reader.array(EXPECTED)?;
    let mut roles: Vec<Role> = reader.vec_for(len);
    for _ in 0..len {
        let at = reader.at();
        let tag = reader.uint(EXPECTED_ROLE)?;
        let role = Role::from_tag(tag).ok_or(ManifestError::UnknownRole(tag))?;
        if roles.contains(&role) {
            return Err(malformed(EXPECTED, at).into());
        }
        roles.push(role);
    }
    if roles.is_empty() {
        return Err(malformed(EXPECTED, at).into());
    }
    Ok(roles)
}

fn read_permissions(reader: &mut Reader<'_>) -> Result<Vec<Permission>, DecodeError> {
    const EXPECTED: &str = "permissions: an array with at most one of each kind";
    let len = reader.array(EXPECTED)?;
    let mut permissions: Vec<Permission> = reader.vec_for(len);
    for _ in 0..len {
        let at = reader.at();
        let permission = read_permission(reader)?;
        let kind = mem::discriminant(&permission);
        if permissions
            .iter()
            .any(|other| mem::discriminant(other) == kind)
        {
            return Err(malformed(EXPECTED, at));
        }
        permissions.push(permission);
    }
    Ok(permissions)
}

fn read_permission(reader: &mut Reader<'_>) -> Result<Permission, DecodeError> {
    const EXPECTED: &str = "a permission: tag 0 to 9, with its fields";
    let at = reader.at();
    let fields = reader.array(EXPECTED)?;
    let tag = reader.uint(EXPECTED)?;
    Ok(match (tag, fields) {
        (NET, 2) => Permission::Net(read_strs(reader, "hosts: an array of strs")?),
        (STORAGE, 1) => Permission::Storage,
        (SECRETS, 2) => Permission::Secrets(read_secret_names(reader)?),
        (ORDERS, 2) => Permission::Orders(read_orders(reader)?),
        (READ_GRAPH, 1) => Permission::ReadGraph,
        (NOTIFY, 1) => Permission::Notify,
        (CLIPBOARD, 1) => Permission::Clipboard,
        (FILES_PICK, 1) => Permission::FilesPick,
        (BUS, 3) => Permission::Bus {
            publish: read_topics(reader)?,
            subscribe: read_topics(reader)?,
        },
        (USER_HOSTS, 1) => Permission::UserHosts,
        _ => return Err(malformed(EXPECTED, at)),
    })
}

fn read_orders(reader: &mut Reader<'_>) -> Result<Orders, DecodeError> {
    let live = reader.bool("whether orders may be live: a bool")?;
    Ok(if live { Orders::Live } else { Orders::Paper })
}

/// Reads the names of a `secrets` permission, each of which must pass [`valid_id`].
fn read_secret_names(reader: &mut Reader<'_>) -> Result<Vec<String>, DecodeError> {
    read_ids(
        reader,
        "secret names: an array of strs",
        "a secret's name: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
    )
}

/// Reads one of a `bus` permission's lists of topics, each of which must pass [`valid_id`].
fn read_topics(reader: &mut Reader<'_>) -> Result<Vec<String>, DecodeError> {
    read_ids(
        reader,
        "topics: an array of strs",
        "a topic: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
    )
}

/// Reads an array of strs, each of which must pass [`valid_id`].
fn read_ids(
    reader: &mut Reader<'_>,
    expected_array: &'static str,
    expected: &'static str,
) -> Result<Vec<String>, DecodeError> {
    let len = reader.array(expected_array)?;
    let mut names = reader.vec_for(len);
    for _ in 0..len {
        let at = reader.at();
        let name = reader.str(expected)?;
        if !valid_id(name) {
            return Err(malformed(expected, at));
        }
        names.push(name.into());
    }
    Ok(names)
}

fn read_strs(reader: &mut Reader<'_>, expected: &'static str) -> Result<Vec<String>, DecodeError> {
    let len = reader.array(expected)?;
    let mut strs = reader.vec_for(len);
    for _ in 0..len {
        strs.push(reader.str(expected)?.into());
    }
    Ok(strs)
}

/// Whether each of `names` passes [`valid_id`].
const fn all_valid_ids(names: &[&str]) -> bool {
    let mut rest = names;
    while let [name, tail @ ..] = rest {
        if !valid_id(name) {
            return false;
        }
        rest = tail;
    }
    true
}

/// Whether `id` is 1 to [`MAX_ID_LEN`] bytes of lowercase ASCII letters, digits, `.`, `-` and
/// `_` (ADR 0012).
#[must_use]
pub const fn valid_id(id: &str) -> bool {
    if id.is_empty() || id.len() > MAX_ID_LEN {
        return false;
    }
    let mut rest = id.as_bytes();
    while let [byte, tail @ ..] = rest {
        if !matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_') {
            return false;
        }
        rest = tail;
    }
    true
}

/// Whether `name` is a valid plugin display name: 1 to [`MAX_NAME_LEN`] UTF-8 bytes, in one line,
/// with no leading or trailing whitespace and no character that can't be seen. Joiners and
/// variation selectors may only follow a visible character. ADR 0012 lists the characters.
#[must_use]
pub const fn valid_name(name: &str) -> bool {
    valid_line(name, MAX_NAME_LEN)
}

/// Whether `author` is a valid author: 1 to [`MAX_AUTHOR_LEN`] UTF-8 bytes, with the characters
/// that [`valid_name`] allows (ADR 0012).
#[must_use]
pub const fn valid_author(author: &str) -> bool {
    valid_line(author, MAX_AUTHOR_LEN)
}

/// Whether `summary` is a valid summary: 1 to [`MAX_SUMMARY_LEN`] UTF-8 bytes, with the characters
/// that [`valid_name`] allows, so it is one line of text (ADR 0012).
#[must_use]
pub const fn valid_summary(summary: &str) -> bool {
    valid_line(summary, MAX_SUMMARY_LEN)
}

/// Whether `text` is 1 to `max_len` UTF-8 bytes that follow the rules of [`valid_name`].
const fn valid_line(text: &str, max_len: usize) -> bool {
    if text.is_empty() || text.len() > max_len {
        return false;
    }
    let mut rest = text.as_bytes();
    // Whether the text so far ends in a visible character and what belongs to it.
    let mut visible = false;
    let mut first = true;
    while let Some((ch, tail)) = split_char(rest) {
        match look(ch) {
            Look::Refused => return false,
            Look::Follower if !visible => return false,
            Look::Space if first => return false,
            Look::Space => visible = false,
            Look::Follower | Look::Visible => visible = true,
        }
        first = false;
        rest = tail;
    }
    visible
}

/// The first character of `bytes`, which are the UTF-8 of a `str`, and the bytes after it.
const fn split_char(bytes: &[u8]) -> Option<(char, &[u8])> {
    let (code, rest) = match bytes {
        [a @ 0x00..=0x7f, rest @ ..] => (*a as u32, rest),
        [a @ 0x80..=0xdf, b, rest @ ..] => (tail_bits(*a as u32 & 0x1f, *b), rest),
        [a @ 0xe0..=0xef, b, c, rest @ ..] => {
            (tail_bits(tail_bits(*a as u32 & 0x0f, *b), *c), rest)
        }
        [a, b, c, d, rest @ ..] => (
            tail_bits(tail_bits(tail_bits(*a as u32 & 0x07, *b), *c), *d),
            rest,
        ),
        _ => return None,
    };
    match char::from_u32(code) {
        Some(ch) => Some((ch, rest)),
        None => None,
    }
}

/// `code` with the six bits of the continuation byte `byte` after it.
const fn tail_bits(code: u32, byte: u8) -> u32 {
    (code << 6) + (byte as u32 & 0x3f)
}

/// How a character looks in a line of text, for [`valid_line`].
enum Look {
    /// It isn't allowed: a control, a line break, or a character that can't be seen.
    Refused,
    /// It changes the character before it, so it may only follow a visible one.
    Follower,
    /// Whitespace within a line.
    Space,
    /// Anything else.
    Visible,
}

/// How `ch` looks.
///
/// The characters that can't be seen are Unicode's `Default_Ignorable_Code_Point`, which `core`
/// has no function for, and the few others that ADR 0012 names.
const fn look(ch: char) -> Look {
    match ch {
        // Of the default ignorable ones, the joiners and the variation selectors.
        '\u{180b}'..='\u{180d}'
        | '\u{180f}'
        | '\u{200c}'..='\u{200d}'
        | '\u{fe00}'..='\u{fe0f}'
        | '\u{e0100}'..='\u{e01ef}' => Look::Follower,
        // Controls, and the line and paragraph separators.
        '\0'..='\u{1f}' | '\u{7f}'..='\u{9f}' | '\u{2028}'..='\u{2029}'
        // The other default ignorable ones, among them those not assigned yet.
        | '\u{ad}'
        | '\u{34f}'
        | '\u{61c}'
        | '\u{115f}'..='\u{1160}'
        | '\u{17b4}'..='\u{17b5}'
        | '\u{180e}'
        | '\u{200b}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}'
        | '\u{3164}'
        | '\u{feff}'
        | '\u{ffa0}'
        | '\u{fff0}'..='\u{fff8}'
        | '\u{1bca0}'..='\u{1bca3}'
        | '\u{1d173}'..='\u{1d17a}'
        | '\u{e0000}'..='\u{e0fff}'
        // Interlinear annotation marks, the empty Braille pattern and the null notehead.
        | '\u{fff9}'..='\u{fffb}'
        | '\u{2800}'
        | '\u{1d159}' => Look::Refused,
        // Unicode's White_Space, apart from the controls and separators above.
        ' ' | '\u{a0}'
        | '\u{1680}'
        | '\u{2000}'..='\u{200a}'
        | '\u{202f}'
        | '\u{205f}'
        | '\u{3000}' => Look::Space,
        _ => Look::Visible,
    }
}

/// Why a plugin's manifest couldn't be read.
///
/// It is `#[non_exhaustive]`, so a later host can add a reason without breaking a match.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ManifestError {
    /// The ABI version the plugin was built for, which isn't [`ABI_VERSION`].
    AbiVersion(u32),
    /// The plugin exports a role by this number, which this host doesn't know. A host with a
    /// later minor version of the ABI may (DESIGN §6.5).
    UnknownRole(u64),
    /// The manifest isn't one that ADR 0012 describes.
    Decode(DecodeError),
}

impl From<DecodeError> for ManifestError {
    fn from(error: DecodeError) -> Self {
        Self::Decode(error)
    }
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AbiVersion(version) => write!(
                f,
                "the plugin was built for ABI version {version}, but the host speaks {ABI_VERSION}"
            ),
            Self::UnknownRole(tag) => write!(
                f,
                "the plugin exports role {tag}, which this host doesn't know; it needs a newer host"
            ),
            Self::Decode(error) => write!(f, "invalid manifest: {error}"),
        }
    }
}

impl core::error::Error for ManifestError {}

/// A permission as a plugin declares it in its source, with lists a `const` can hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StaticPermission {
    /// [`Permission::Net`].
    Net(&'static [&'static str]),
    /// [`Permission::Storage`].
    Storage,
    /// [`Permission::Secrets`].
    Secrets(&'static [&'static str]),
    /// [`Permission::Orders`].
    Orders(Orders),
    /// [`Permission::ReadGraph`].
    ReadGraph,
    /// [`Permission::Notify`].
    Notify,
    /// [`Permission::Clipboard`].
    Clipboard,
    /// [`Permission::FilesPick`].
    FilesPick,
    /// [`Permission::Bus`].
    Bus {
        /// The topics the plugin may publish on.
        publish: &'static [&'static str],
        /// The topics the plugin may subscribe to.
        subscribe: &'static [&'static str],
    },
    /// [`Permission::UserHosts`].
    UserHosts,
}

impl StaticPermission {
    /// The tag of the permission's kind.
    const fn tag(&self) -> u64 {
        match self {
            Self::Net(_) => NET,
            Self::Storage => STORAGE,
            Self::Secrets(_) => SECRETS,
            Self::Orders(_) => ORDERS,
            Self::ReadGraph => READ_GRAPH,
            Self::Notify => NOTIFY,
            Self::Clipboard => CLIPBOARD,
            Self::FilesPick => FILES_PICK,
            Self::Bus { .. } => BUS,
            Self::UserHosts => USER_HOSTS,
        }
    }
}

/// A manifest as a plugin declares it, which [`StaticManifest::encode`] turns into the bytes of
/// the plugin's [`SECTION`] at compile time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticManifest {
    /// [`Manifest::id`].
    pub id: &'static str,
    /// [`Manifest::version`].
    pub version: &'static str,
    /// [`Manifest::roles`].
    pub roles: &'static [Role],
    /// [`Manifest::permissions`].
    pub permissions: &'static [StaticPermission],
    /// [`Manifest::name`].
    pub name: Option<&'static str>,
    /// [`Manifest::icon`].
    pub icon: Option<&'static str>,
    /// [`Manifest::author`].
    pub author: Option<&'static str>,
    /// [`Manifest::summary`].
    pub summary: Option<&'static str>,
}

impl StaticManifest {
    /// A manifest with nothing in it, as [`Manifest::BLANK`]. It fails [`check`](Self::check).
    pub const BLANK: Self = Self {
        id: "",
        version: "",
        roles: &[],
        permissions: &[],
        name: None,
        icon: None,
        author: None,
        summary: None,
    };

    /// This manifest with `name` as its display name.
    #[must_use]
    pub const fn with_name(mut self, name: &'static str) -> Self {
        self.name = Some(name);
        self
    }

    /// This manifest with `icon` as the name of its icon.
    #[must_use]
    pub const fn with_icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }

    /// This manifest with `author` as who made the plugin.
    #[must_use]
    pub const fn with_author(mut self, author: &'static str) -> Self {
        self.author = Some(author);
        self
    }

    /// This manifest with `summary` as what the plugin does.
    #[must_use]
    pub const fn with_summary(mut self, summary: &'static str) -> Self {
        self.summary = Some(summary);
        self
    }

    /// Checks the manifest against the rules [`Manifest::decode`] applies.
    ///
    /// # Errors
    ///
    /// A message naming the first rule the manifest breaks.
    pub const fn check(&self) -> Result<(), &'static str> {
        if !valid_id(self.id) {
            return Err("the id must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'");
        }
        if let Some(name) = self.name
            && !valid_name(name)
        {
            return Err(
                "the display name must be 1 to 64 bytes with no leading or trailing whitespace, \
                 control or invisible characters, or bare joiners or variation selectors",
            );
        }
        if let Some(icon) = self.icon
            && !valid_id(icon)
        {
            return Err("the icon's name must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'");
        }
        if let Some(author) = self.author
            && !valid_author(author)
        {
            return Err("the author must be 1 to 64 bytes, by the rules of a display name");
        }
        if let Some(summary) = self.summary
            && !valid_summary(summary)
        {
            return Err("the summary must be 1 to 120 bytes, by the rules of a display name");
        }
        if self.version.is_empty() {
            return Err("the version must not be empty");
        }
        if self.roles.is_empty() {
            return Err("a plugin must export at least one role");
        }
        if let Err(message) = check_roles(self.roles) {
            return Err(message);
        }
        if !self.permissions.is_empty() && self.has_role(Role::Shell) {
            return Err("a shell may ask for no permissions");
        }
        check_permissions(self.permissions)
    }

    /// Whether the manifest lists `role`.
    const fn has_role(&self, role: Role) -> bool {
        let mut roles = self.roles;
        while let [listed, rest @ ..] = roles {
            if listed.tag() == role.tag() {
                return true;
            }
            roles = rest;
        }
        false
    }

    /// The length of the encoded manifest in bytes, the `N` that [`StaticManifest::encode`]
    /// needs.
    #[must_use]
    pub const fn encoded_len(&self) -> usize {
        self.write::<0>().len
    }

    /// Encodes the manifest, in `const`.
    ///
    /// # Errors
    ///
    /// A message saying why: the manifest fails [`StaticManifest::check`], a str or list is
    /// longer than `u32::MAX`, or `N` isn't [`StaticManifest::encoded_len`].
    pub const fn encode<const N: usize>(&self) -> Result<[u8; N], &'static str> {
        if let Err(message) = self.check() {
            return Err(message);
        }
        let writer = self.write::<N>();
        if writer.too_large {
            return Err("the manifest has a str or list longer than u32::MAX");
        }
        if writer.len != N {
            return Err("N isn't the manifest's encoded length");
        }
        Ok(writer.bytes)
    }

    const fn write<const N: usize>(&self) -> ConstWriter<N> {
        let mut writer = ConstWriter::new();
        let optional: [Option<&str>; OPTIONAL_FIELDS] =
            [self.name, self.icon, self.author, self.summary];
        let mut optional = optional.as_slice();
        while let [before @ .., None] = optional {
            optional = before;
        }
        writer.array(FIELDS + optional.len());
        writer.uint(ABI_VERSION as u64);
        writer.str(self.id);
        writer.str(self.version);
        writer.array(self.roles.len());
        let mut roles = self.roles;
        while let [role, rest @ ..] = roles {
            writer.uint(role.tag());
            roles = rest;
        }
        writer.array(self.permissions.len());
        let mut permissions = self.permissions;
        while let [permission, rest @ ..] = permissions {
            write_permission(&mut writer, permission);
            permissions = rest;
        }
        while let [field, rest @ ..] = optional {
            match field {
                Some(text) => writer.str(text),
                None => writer.nil(),
            }
            optional = rest;
        }
        writer
    }
}

const fn check_roles(mut roles: &[Role]) -> Result<(), &'static str> {
    while let [role, rest @ ..] = roles {
        let mut others = rest;
        while let [other, tail @ ..] = others {
            if role.tag() == other.tag() {
                return Err("each role may be listed once");
            }
            others = tail;
        }
        roles = rest;
    }
    Ok(())
}

const fn check_permissions(mut permissions: &[StaticPermission]) -> Result<(), &'static str> {
    while let [permission, rest @ ..] = permissions {
        if let StaticPermission::Secrets(names) = permission
            && !all_valid_ids(names)
        {
            return Err("each secret's name must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'");
        }
        if let StaticPermission::Bus { publish, subscribe } = permission
            && !(all_valid_ids(publish) && all_valid_ids(subscribe))
        {
            return Err("each topic must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'");
        }
        let mut others = rest;
        while let [other, tail @ ..] = others {
            if permission.tag() == other.tag() {
                return Err("each kind of permission may be listed once");
            }
            others = tail;
        }
        permissions = rest;
    }
    Ok(())
}

const fn write_permission<const N: usize>(
    writer: &mut ConstWriter<N>,
    permission: &StaticPermission,
) {
    match permission {
        StaticPermission::Net(strs) | StaticPermission::Secrets(strs) => {
            writer.array(2);
            writer.uint(permission.tag());
            write_strs(writer, strs);
        }
        StaticPermission::Bus { publish, subscribe } => {
            writer.array(3);
            writer.uint(permission.tag());
            write_strs(writer, publish);
            write_strs(writer, subscribe);
        }
        StaticPermission::Orders(orders) => {
            writer.array(2);
            writer.uint(permission.tag());
            writer.bool(matches!(orders, Orders::Live));
        }
        StaticPermission::Storage
        | StaticPermission::ReadGraph
        | StaticPermission::Notify
        | StaticPermission::Clipboard
        | StaticPermission::FilesPick
        | StaticPermission::UserHosts => {
            writer.array(1);
            writer.uint(permission.tag());
        }
    }
}

/// Writes `strs` as an array of strs.
const fn write_strs<const N: usize>(writer: &mut ConstWriter<N>, strs: &[&str]) {
    writer.array(strs.len());
    let mut rest = strs;
    while let [str, tail @ ..] = rest {
        writer.str(str);
        rest = tail;
    }
}

#[cfg(test)]
mod tests;
