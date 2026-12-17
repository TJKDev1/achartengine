//! The services a plugin provides to other plugins and the ones it needs from them, with
//! versions (ADR 0046).
//!
//! A service contract is a name, such as `symbols.search`, and a [`Version`]. Its requests and
//! answers are bytes in the layout the contract defines, usually MessagePack. A provider says
//! which version it implements, and a plugin that needs the service says which versions it
//! accepts, as a [`VersionRange`] with Cargo's rules. The host matches them when it loads
//! plugins, and sends each request to the provider it picked.
//!
//! The SDK writes a [`StaticServices`] into the plugin's module at compile time, in the
//! [`SECTION`] custom section, with [`StaticServices::encode`]. The host reads it back with
//! [`Services::decode`] without running the plugin. A module without the section provides and
//! needs nothing.
//!
//! # Layout
//!
//! The section holds one MessagePack value:
//!
//! | Value | Encoding |
//! |-------|----------|
//! | Services | `[provides: [provided, ...], needs: [needed, ...]]` |
//! | Provided | `[name: str, version: str]`, the version as `1.2.3` |
//! | Needed | `[name: str, range: str]`, the range as `^1.2` or `>=1.2, <1.5` |
//!
//! [`Services::decode`] lists the rules they must follow.

mod version;

use alloc::string::String;
use alloc::vec::Vec;

use crate::DecodeError;
use crate::const_write::{ConstWriter, same_str};
use crate::manifest::valid_id;
use crate::read::Reader;

pub use version::{Version, VersionRange, check_range};

/// The name of the custom section that holds the services.
pub const SECTION: &str = "achart.services";

/// How many services a plugin may list as provided, and as needed. The host reads the section
/// before the user approves the plugin, and checks each name against the others in its list,
/// so a module can't make that check take long.
pub const MAX_SERVICES: usize = 64;

/// What a valid service name is, as a decode error says it.
const EXPECTED_NAME: &str = "a service's name: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'";
/// The same rule, as the `const` check says it.
const NAME_RULE: &str = "a service's name must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'";

/// The services a plugin provides and needs, as the host reads them from the module.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Services {
    /// The services the plugin answers requests for, each once.
    pub provides: Vec<Provided>,
    /// The services the plugin sends requests to, each once and none it provides.
    pub needs: Vec<Needed>,
}

/// A service a plugin provides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Provided {
    /// The contract's name, which follows [`valid_id`]'s rule.
    pub name: String,
    /// The version of the contract the plugin implements.
    pub version: Version,
}

/// A service a plugin needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Needed {
    /// The contract's name, which follows [`valid_id`]'s rule.
    pub name: String,
    /// The versions of the contract the plugin can talk to.
    pub range: VersionRange,
}

impl Services {
    /// Decodes the contents of a plugin's [`SECTION`].
    ///
    /// The services follow these rules, which the SDK's `const` check applies too:
    ///
    /// - Each list has at most [`MAX_SERVICES`] services.
    /// - Each name follows [`valid_id`]'s rule, and appears at most once in each list.
    /// - A plugin doesn't need a service it provides.
    /// - Each version is three numbers, `1.2.3`, and each range follows [`VersionRange`].
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one value that follows the layout and the
    /// rules.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        reader.fields(2, "services: an array of 2")?;
        let provides = read_provided(&mut reader)?;
        let needs = read_needed(&mut reader, &provides)?;
        reader.end()?;
        Ok(Self { provides, needs })
    }

    /// Whether the plugin provides and needs no service.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.provides.is_empty() && self.needs.is_empty()
    }

    /// The version of `name` the plugin provides, if it does.
    #[must_use]
    pub fn provided(&self, name: &str) -> Option<Version> {
        self.provides
            .iter()
            .find(|provided| provided.name == name)
            .map(|provided| provided.version)
    }

    /// The versions of `name` the plugin needs, if it does.
    #[must_use]
    pub fn needed(&self, name: &str) -> Option<&VersionRange> {
        self.needs
            .iter()
            .find(|needed| needed.name == name)
            .map(|needed| &needed.range)
    }
}

fn read_provided(reader: &mut Reader<'_>) -> Result<Vec<Provided>, DecodeError> {
    const EXPECTED: &str = "provides: an array of at most 64 [name, version], each name once";
    const EXPECTED_VERSION: &str = "a version: a str such as 1.2.3";
    let at = reader.at();
    let len = reader.array(EXPECTED)?;
    if len > MAX_SERVICES {
        return Err(malformed(EXPECTED, at));
    }
    let mut provides: Vec<Provided> = reader.vec_for(len);
    for _ in 0..len {
        let at = reader.at();
        reader.fields(2, EXPECTED)?;
        let name = read_name(reader)?;
        if provides.iter().any(|provided| provided.name == name) {
            return Err(malformed(EXPECTED, at));
        }
        let at = reader.at();
        let version = Version::parse(reader.str(EXPECTED_VERSION)?)
            .ok_or_else(|| malformed(EXPECTED_VERSION, at))?;
        provides.push(Provided { name, version });
    }
    Ok(provides)
}

fn read_needed(reader: &mut Reader<'_>, provides: &[Provided]) -> Result<Vec<Needed>, DecodeError> {
    const EXPECTED: &str = "needs: an array of at most 64 [name, range], each name once and none \
                            the plugin provides";
    const EXPECTED_RANGE: &str = "a range: a str such as ^1.2";
    let at = reader.at();
    let len = reader.array(EXPECTED)?;
    if len > MAX_SERVICES {
        return Err(malformed(EXPECTED, at));
    }
    let mut needs: Vec<Needed> = reader.vec_for(len);
    for _ in 0..len {
        let at = reader.at();
        reader.fields(2, EXPECTED)?;
        let name = read_name(reader)?;
        let listed = needs.iter().any(|needed| needed.name == name)
            || provides.iter().any(|provided| provided.name == name);
        if listed {
            return Err(malformed(EXPECTED, at));
        }
        let at = reader.at();
        let range = VersionRange::parse(reader.str(EXPECTED_RANGE)?)
            .map_err(|_message| malformed(EXPECTED_RANGE, at))?;
        needs.push(Needed { name, range });
    }
    Ok(needs)
}

fn read_name(reader: &mut Reader<'_>) -> Result<String, DecodeError> {
    let at = reader.at();
    let name = reader.str(EXPECTED_NAME)?;
    if !valid_id(name) {
        return Err(malformed(EXPECTED_NAME, at));
    }
    Ok(name.into())
}

fn malformed(expected: &'static str, at: usize) -> DecodeError {
    DecodeError::Malformed { expected, at }
}

/// [`Services`] as a plugin declares them, which [`StaticServices::encode`] turns into the
/// bytes of the plugin's [`SECTION`] at compile time.
///
/// ```
/// use achart_abi::services::{StaticNeeded, StaticProvided, StaticServices};
///
/// const SERVICES: StaticServices = StaticServices {
///     provides: &[StaticProvided { name: "symbols.search", version: "1.2.0" }],
///     needs: &[StaticNeeded { name: "calendar", range: "^0.3" }],
/// };
/// assert_eq!(SERVICES.check(), Ok(()));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticServices {
    /// [`Services::provides`].
    pub provides: &'static [StaticProvided],
    /// [`Services::needs`].
    pub needs: &'static [StaticNeeded],
}

/// A [`Provided`] as a plugin declares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticProvided {
    /// [`Provided::name`].
    pub name: &'static str,
    /// [`Provided::version`], such as `"1.2.0"`.
    pub version: &'static str,
}

/// A [`Needed`] as a plugin declares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticNeeded {
    /// [`Needed::name`].
    pub name: &'static str,
    /// [`Needed::range`], such as `"^1.2"`.
    pub range: &'static str,
}

impl StaticServices {
    /// Checks the services against the rules [`Services::decode`] applies.
    ///
    /// # Errors
    ///
    /// A message naming the first rule the services break.
    pub const fn check(&self) -> Result<(), &'static str> {
        if self.provides.len() > MAX_SERVICES || self.needs.len() > MAX_SERVICES {
            return Err("a plugin may list at most 64 services it provides, and 64 it needs");
        }
        // The two loops differ in the list they scan, but a `const fn` can't take a closure to
        // share one, as in `StaticManifest::check`.
        let mut provides = self.provides;
        while let [provided, rest @ ..] = provides {
            if !valid_id(provided.name) {
                return Err(NAME_RULE);
            }
            if Version::parse(provided.version).is_none() {
                return Err("a provided service's version must be three numbers, such as 1.2.0");
            }
            if provides_name(rest, provided.name) {
                return Err("each provided service may be listed once");
            }
            provides = rest;
        }
        let mut needs = self.needs;
        while let [needed, rest @ ..] = needs {
            if !valid_id(needed.name) {
                return Err(NAME_RULE);
            }
            if let Err(message) = check_range(needed.range) {
                return Err(message);
            }
            if needs_name(rest, needed.name) {
                return Err("each needed service may be listed once");
            }
            if provides_name(self.provides, needed.name) {
                return Err("a plugin can't need a service it provides");
            }
            needs = rest;
        }
        Ok(())
    }

    /// The version of `name` the plugin lists as provided, or `None` if it doesn't, in
    /// `const`.
    #[must_use]
    pub const fn provided_version(&self, name: &str) -> Option<&'static str> {
        let mut rest = self.provides;
        while let [provided, tail @ ..] = rest {
            if same_str(provided.name, name) {
                return Some(provided.version);
            }
            rest = tail;
        }
        None
    }

    /// The length of the encoded services in bytes, the `N` that [`StaticServices::encode`]
    /// needs.
    #[must_use]
    pub const fn encoded_len(&self) -> usize {
        self.write::<0>().len
    }

    /// Encodes the services, in `const`.
    ///
    /// # Errors
    ///
    /// A message saying why: the services fail [`StaticServices::check`], a str or list is
    /// longer than `u32::MAX`, or `N` isn't [`StaticServices::encoded_len`].
    pub const fn encode<const N: usize>(&self) -> Result<[u8; N], &'static str> {
        if let Err(message) = self.check() {
            return Err(message);
        }
        let writer = self.write::<N>();
        if writer.too_large {
            return Err("the services have a str or list longer than u32::MAX");
        }
        if writer.len != N {
            return Err("N isn't the services' encoded length");
        }
        Ok(writer.bytes)
    }

    /// The services as the host reads them, for a plugin's native tests. `None` if they fail
    /// [`StaticServices::check`].
    #[must_use]
    pub fn to_services(self) -> Option<Services> {
        let provides = self
            .provides
            .iter()
            .map(|provided| {
                Some(Provided {
                    name: provided.name.into(),
                    version: Version::parse(provided.version)?,
                })
            })
            .collect::<Option<_>>()?;
        let needs = self
            .needs
            .iter()
            .map(|needed| {
                Some(Needed {
                    name: needed.name.into(),
                    range: VersionRange::parse(needed.range).ok()?,
                })
            })
            .collect::<Option<_>>()?;
        self.check().ok()?;
        Some(Services { provides, needs })
    }

    const fn write<const N: usize>(&self) -> ConstWriter<N> {
        let mut writer = ConstWriter::new();
        writer.array(2);
        writer.array(self.provides.len());
        let mut provides = self.provides;
        while let [provided, rest @ ..] = provides {
            writer.array(2);
            writer.str(provided.name);
            writer.str(provided.version);
            provides = rest;
        }
        writer.array(self.needs.len());
        let mut needs = self.needs;
        while let [needed, rest @ ..] = needs {
            writer.array(2);
            writer.str(needed.name);
            writer.str(needed.range);
            needs = rest;
        }
        writer
    }
}

/// Whether `provides` lists `name`. It and `needs_name` differ only in the type they scan, and
/// a `const fn` can't call a trait method to read the name of either.
const fn provides_name(provides: &[StaticProvided], name: &str) -> bool {
    let mut rest = provides;
    while let [provided, tail @ ..] = rest {
        if same_str(provided.name, name) {
            return true;
        }
        rest = tail;
    }
    false
}

/// Whether `needs` lists `name`.
const fn needs_name(needs: &[StaticNeeded], name: &str) -> bool {
    let mut rest = needs;
    while let [needed, tail @ ..] = rest {
        if same_str(needed.name, name) {
            return true;
        }
        rest = tail;
    }
    false
}

/// Whether a caret range on `ours` takes `version`, and the other way round: the same major
/// version, and below 1.0 the same minor.
pub(crate) const fn compatible(version: &str, ours: &str) -> bool {
    let (Some(provided), Some(ours)) = (Version::parse(version), Version::parse(ours)) else {
        return false;
    };
    provided.major == ours.major && (ours.major > 0 || provided.minor == ours.minor)
}

#[cfg(test)]
mod tests;
