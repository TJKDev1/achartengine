//! A plugin's manifest: its id, version, roles and permissions, in a custom section of its
//! module (ADR 0012).
//!
//! The SDK writes a [`StaticManifest`] into the module at compile time, with
//! [`StaticManifest::encode`], which runs in `const`. The host reads the section back with
//! [`Manifest::decode`] before it runs any of the plugin's code.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::message::{ABI_VERSION, read_abi_version};
use crate::read::Reader;
use crate::{DecodeError, TooLarge};

/// The name of the custom section that holds the manifest.
pub const SECTION: &str = "achart.manifest";

/// The longest id a plugin may have, in bytes.
pub const MAX_ID_LEN: usize = 64;

/// The tags of [`Permission`]'s variants.
const NET: u64 = 0;
const STORAGE: u64 = 1;
const SECRETS: u64 = 2;
const ORDERS: u64 = 3;
const READ_GRAPH: u64 = 4;
const NOTIFY: u64 = 5;
const CLIPBOARD: u64 = 6;
const FILES_PICK: u64 = 7;

/// A role a plugin exports (DESIGN §6.1). The other roles get variants when their messages
/// exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Indicators and analytics: a graph node that computes outputs from inputs.
    Compute,
}

impl Role {
    const fn tag(self) -> u64 {
        match self {
            Self::Compute => 0,
        }
    }

    const fn from_tag(tag: u64) -> Option<Self> {
        match tag {
            0 => Some(Self::Compute),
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
    /// Requests the host signs with these secrets, which the plugin never sees.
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
}

impl Permission {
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
        }
    }
}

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
}

impl Manifest {
    /// Decodes the contents of a plugin's [`SECTION`].
    ///
    /// # Errors
    ///
    /// [`ManifestError::AbiVersion`] if the plugin was built for another [`ABI_VERSION`], and
    /// [`ManifestError::Decode`] if `bytes` isn't exactly one manifest that follows ADR 0012.
    pub fn decode(bytes: &[u8]) -> Result<Self, ManifestError> {
        let mut reader = Reader::new(bytes);
        // The field count is checked after the ABI version, because another version's manifest
        // may have a different number of fields.
        let fields = reader.array(MANIFEST)?;
        let abi_version = read_abi_version(&mut reader)?;
        if abi_version != ABI_VERSION {
            return Err(ManifestError::AbiVersion(abi_version));
        }
        if fields != 5 {
            return Err(malformed(MANIFEST, 0).into());
        }
        let at = reader.at();
        let id = reader.str("an id: a str")?;
        if !valid_id(id) {
            return Err(malformed(ID, at).into());
        }
        let at = reader.at();
        let version = reader.str("a version: a str")?;
        if version.is_empty() {
            return Err(malformed(VERSION, at).into());
        }
        let manifest = Self {
            id: id.into(),
            version: version.into(),
            roles: read_roles(&mut reader)?,
            permissions: read_permissions(&mut reader)?,
        };
        reader.end()?;
        Ok(manifest)
    }
}

/// What a manifest is, as an error says it.
const MANIFEST: &str = "a manifest: an array of 5";

/// What a valid id is, as an error says it.
const ID: &str = "an id: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'";
/// What a valid version is, as an error says it.
const VERSION: &str = "a version: a str that isn't empty";

fn malformed(expected: &'static str, at: usize) -> DecodeError {
    DecodeError::Malformed { expected, at }
}

fn read_roles(reader: &mut Reader<'_>) -> Result<Vec<Role>, DecodeError> {
    const EXPECTED: &str = "roles: an array of at least one role, each once";
    let at = reader.at();
    let len = reader.array(EXPECTED)?;
    let mut roles: Vec<Role> = reader.vec_for(len);
    for _ in 0..len {
        let at = reader.at();
        let tag = reader.uint("a role: 0")?;
        let role = Role::from_tag(tag).ok_or_else(|| malformed("a role: 0", at))?;
        if roles.contains(&role) {
            return Err(malformed(EXPECTED, at));
        }
        roles.push(role);
    }
    if roles.is_empty() {
        return Err(malformed(EXPECTED, at));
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
        if permissions.iter().any(|p| p.tag() == permission.tag()) {
            return Err(malformed(EXPECTED, at));
        }
        permissions.push(permission);
    }
    Ok(permissions)
}

fn read_permission(reader: &mut Reader<'_>) -> Result<Permission, DecodeError> {
    const EXPECTED: &str = "a permission: tag 0 to 7, with its fields";
    let at = reader.at();
    let fields = reader.array(EXPECTED)?;
    let tag = reader.uint(EXPECTED)?;
    let permission = match (tag, fields) {
        (NET, 2) => Permission::Net(read_strs(reader, "hosts: an array of strs")?),
        (STORAGE, 1) => Permission::Storage,
        (SECRETS, 2) => Permission::Secrets(read_strs(reader, "secret names: an array of strs")?),
        (ORDERS, 2) => Permission::Orders(if reader.bool("whether orders may be live: a bool")? {
            Orders::Live
        } else {
            Orders::Paper
        }),
        (READ_GRAPH, 1) => Permission::ReadGraph,
        (NOTIFY, 1) => Permission::Notify,
        (CLIPBOARD, 1) => Permission::Clipboard,
        (FILES_PICK, 1) => Permission::FilesPick,
        _ => return Err(malformed(EXPECTED, at)),
    };
    Ok(permission)
}

fn read_strs(reader: &mut Reader<'_>, expected: &'static str) -> Result<Vec<String>, DecodeError> {
    let len = reader.array(expected)?;
    let mut strs = reader.vec_for(len);
    for _ in 0..len {
        strs.push(reader.str(expected)?.into());
    }
    Ok(strs)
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

/// Why a plugin's manifest couldn't be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestError {
    /// The plugin was built for this ABI version, and the host speaks [`ABI_VERSION`].
    AbiVersion(u32),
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
}

impl StaticPermission {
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
}

impl StaticManifest {
    /// Checks the manifest against the rules [`Manifest::decode`] applies.
    ///
    /// # Errors
    ///
    /// What is wrong with it.
    pub const fn check(&self) -> Result<(), &'static str> {
        if !valid_id(self.id) {
            return Err("the id must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'");
        }
        if self.version.is_empty() {
            return Err("the version must not be empty");
        }
        if self.roles.is_empty() {
            return Err("a plugin must export at least one role");
        }
        let mut roles = self.roles;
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
        let mut permissions = self.permissions;
        while let [permission, rest @ ..] = permissions {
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
    /// [`TooLarge`] if the manifest fails [`StaticManifest::check`], a str or list is longer
    /// than `u32::MAX`, or `N` isn't [`StaticManifest::encoded_len`].
    pub const fn encode<const N: usize>(&self) -> Result<[u8; N], TooLarge> {
        if self.check().is_err() {
            return Err(TooLarge);
        }
        let writer = self.write::<N>();
        if writer.too_large || writer.len != N {
            return Err(TooLarge);
        }
        Ok(writer.bytes)
    }

    const fn write<const N: usize>(&self) -> ConstWriter<N> {
        let mut writer = ConstWriter::new();
        writer.array(5);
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
        writer
    }
}

const fn write_permission<const N: usize>(
    writer: &mut ConstWriter<N>,
    permission: &StaticPermission,
) {
    match permission {
        StaticPermission::Net(strs) | StaticPermission::Secrets(strs) => {
            writer.array(2);
            writer.uint(permission.tag());
            writer.array(strs.len());
            let mut strs = *strs;
            while let [str, rest @ ..] = strs {
                writer.str(str);
                strs = rest;
            }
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
        | StaticPermission::FilesPick => {
            writer.array(1);
            writer.uint(permission.tag());
        }
    }
}

/// Writes MessagePack into an array of `N` bytes in `const`, where `rmp`'s writer can't run.
///
/// It counts every byte, and stores the ones that fit, so a writer with `N` = 0 measures how
/// long the message is.
struct ConstWriter<const N: usize> {
    bytes: [u8; N],
    len: usize,
    too_large: bool,
}

impl<const N: usize> ConstWriter<N> {
    const fn new() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
            too_large: false,
        }
    }

    const fn byte(&mut self, byte: u8) {
        if let Some((_, [slot, ..])) = self.bytes.split_at_mut_checked(self.len) {
            *slot = byte;
        }
        self.len += 1;
    }

    const fn raw(&mut self, bytes: &[u8]) {
        let mut rest = bytes;
        while let [byte, tail @ ..] = rest {
            self.byte(*byte);
            rest = tail;
        }
    }

    const fn uint(&mut self, value: u64) {
        if value < 0x80 {
            self.byte(low_byte(value));
        } else if value <= 0xff {
            self.byte(0xcc);
            self.last_bytes(value, 1);
        } else if value <= 0xffff {
            self.byte(0xcd);
            self.last_bytes(value, 2);
        } else if value <= 0xffff_ffff {
            self.byte(0xce);
            self.last_bytes(value, 4);
        } else {
            self.byte(0xcf);
            self.last_bytes(value, 8);
        }
    }

    const fn bool(&mut self, value: bool) {
        self.byte(if value { 0xc3 } else { 0xc2 });
    }

    const fn str(&mut self, value: &str) {
        let len = value.len() as u64;
        if len < 32 {
            self.byte(0xa0 + low_byte(len));
        } else if len <= 0xff {
            self.byte(0xd9);
            self.last_bytes(len, 1);
        } else if len <= 0xffff {
            self.byte(0xda);
            self.last_bytes(len, 2);
        } else if len <= 0xffff_ffff {
            self.byte(0xdb);
            self.last_bytes(len, 4);
        } else {
            self.too_large = true;
        }
        self.raw(value.as_bytes());
    }

    const fn array(&mut self, len: usize) {
        let len = len as u64;
        if len < 16 {
            self.byte(0x90 + low_byte(len));
        } else if len <= 0xffff {
            self.byte(0xdc);
            self.last_bytes(len, 2);
        } else if len <= 0xffff_ffff {
            self.byte(0xdd);
            self.last_bytes(len, 4);
        } else {
            self.too_large = true;
        }
    }

    /// Writes the last `count` bytes of `value` in big-endian order, as MessagePack's integers
    /// and lengths are.
    const fn last_bytes(&mut self, value: u64, count: usize) {
        let bytes = value.to_be_bytes();
        if let Some((_, last)) = bytes.split_at_checked(bytes.len().saturating_sub(count)) {
            self.raw(last);
        }
    }
}

/// The lowest byte of `value`, for the short forms that keep a value in the marker's byte.
const fn low_byte(value: u64) -> u8 {
    let [.., low] = value.to_be_bytes();
    low
}

#[cfg(test)]
mod tests;
