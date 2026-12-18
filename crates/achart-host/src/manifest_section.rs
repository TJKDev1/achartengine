//! Reads a plugin's manifest (ADR 0012), settings schema (ADR 0040), services (ADR 0046) and
//! commands (ADR 0052) from its module before anything runs.

use achart_abi::manifest::{Role, SECTION};
use achart_abi::settings_schema::StyleGroups;
use achart_abi::{
    Commands, Manifest, Services, SettingsSchema, commands, services, settings_schema,
};
use alloc::format;
use alloc::string::ToString;
use alloc::vec::Vec;

use crate::PluginError;

/// The 8 bytes a core WebAssembly module starts with: `\0asm` and version 1.
const HEADER: [u8; 8] = *b"\0asm\x01\0\0\0";

/// The id of a custom section.
const CUSTOM: u8 = 0;

/// Reads the manifest from the module `wasm`, without compiling or running it.
///
/// # Errors
///
/// [`PluginError::InvalidModule`] if `wasm` isn't a WebAssembly module, has no
/// `achart.manifest` section or has two, or the manifest doesn't decode, for instance because the
/// plugin was built for another ABI version.
pub fn read_manifest(wasm: &[u8]) -> Result<Manifest, PluginError> {
    decode_manifest(read_sections(wasm)?.manifest)
}

/// Reads the settings schema from the module `wasm`, without compiling or running it, or
/// `None` if the plugin declares none. A host then can't check the node's settings before
/// Init, and an app can't show a form for them.
///
/// The schema's layout belongs to the ABI version, so this reads the manifest too and refuses
/// a plugin [`read_manifest`] refuses.
///
/// # Errors
///
/// As [`read_manifest`], and [`PluginError::InvalidModule`] if the module has two
/// `achart.settings` sections or the schema doesn't decode.
pub fn read_settings_schema(wasm: &[u8]) -> Result<Option<SettingsSchema>, PluginError> {
    let sections = read_sections(wasm)?;
    let manifest = decode_manifest(sections.manifest)?;
    sections
        .settings
        .payload(settings_schema::SECTION)?
        .map(|payload| {
            // Every role so far may have style groups; #300 refuses them for a panel.
            SettingsSchema::decode_for(payload, StyleGroups::Allowed, Some(&manifest.id)).map_err(
                |error| PluginError::InvalidModule(format!("invalid settings schema: {error}")),
            )
        })
        .transpose()
}

/// Reads the services the plugin provides to other plugins and needs from them, from the module
/// `wasm`, without compiling or running it. A plugin that declares none provides and needs
/// nothing (ADR 0046).
///
/// The services' layout belongs to the ABI version, so this reads the manifest too and refuses
/// a plugin [`read_manifest`] refuses.
///
/// # Errors
///
/// As [`read_manifest`], and [`PluginError::InvalidModule`] if the module has two
/// `achart.services` sections, the services don't decode, or the plugin has the shell role and
/// provides or needs a service. [`read_manifest`] refuses a shell that asks for a permission.
pub fn read_services(wasm: &[u8]) -> Result<Services, PluginError> {
    let sections = read_sections(wasm)?;
    let manifest = decode_manifest(sections.manifest)?;
    let Some(payload) = sections.services.payload(services::SECTION)? else {
        return Ok(Services::default());
    };
    let services = Services::decode(payload)
        .map_err(|error| PluginError::InvalidModule(format!("invalid services: {error}")))?;
    if manifest.roles.contains(&Role::Shell) && !services.is_empty() {
        return Err(PluginError::InvalidModule(
            "a shell may provide and need no services (ADR 0064)".into(),
        ));
    }
    Ok(services)
}

/// Reads the commands the plugin offers the app, with their keybindings and menu entries, from
/// the module `wasm`, without compiling or running it. A plugin that declares none offers
/// nothing (ADR 0052).
///
/// The commands' layout belongs to the ABI version, so this reads the manifest too and refuses
/// a plugin [`read_manifest`] refuses.
///
/// # Errors
///
/// As [`read_manifest`], and [`PluginError::InvalidModule`] if the module has two
/// `achart.commands` sections or the commands don't decode.
pub fn read_commands(wasm: &[u8]) -> Result<Commands, PluginError> {
    let sections = read_sections(wasm)?;
    decode_manifest(sections.manifest)?;
    let Some(payload) = sections.commands.payload(commands::SECTION)? else {
        return Ok(Commands::default());
    };
    Commands::decode(payload)
        .map_err(|error| PluginError::InvalidModule(format!("invalid commands: {error}")))
}

/// The module `wasm` with its custom sections called `name` replaced by one holding `payload`,
/// added after the other sections, which keep their order. A test runs a plugin's code under
/// another manifest this way, as in `with_section(&wasm, manifest::SECTION, &bytes)`, for
/// example the next version of a plugin that asks for more on upgrade. The module gets the
/// section even if it had none called `name`.
///
/// # Errors
///
/// [`PluginError::InvalidModule`] if `wasm` isn't a WebAssembly module, a section's size is cut
/// off, or a section or a custom section's name runs past its end.
pub fn with_section(wasm: &[u8], name: &str, payload: &[u8]) -> Result<Vec<u8>, PluginError> {
    let mut rest = strip_header(wasm)?;
    let mut module = HEADER.to_vec();
    while let Some((section, after)) = split_section(rest)? {
        rest = after;
        if section.id == CUSTOM && custom_name(section.contents)?.0 == name.as_bytes() {
            continue;
        }
        module.extend_from_slice(section.bytes);
    }
    let mut contents = Vec::new();
    write_leb128(&mut contents, name.len());
    contents.extend_from_slice(name.as_bytes());
    contents.extend_from_slice(payload);
    module.push(CUSTOM);
    write_leb128(&mut module, contents.len());
    module.extend(contents);
    Ok(module)
}

/// The payloads of the custom sections the host reads.
struct Sections<'a> {
    manifest: &'a [u8],
    settings: Optional<'a>,
    services: Optional<'a>,
    commands: Optional<'a>,
}

/// A section a module may leave out.
#[derive(Default)]
struct Optional<'a> {
    /// The first one, if there is one.
    first: Option<&'a [u8]>,
    /// Whether there is a second, which only reading the section refuses, so a host that reads
    /// just the manifest isn't affected by it.
    twice: bool,
}

impl<'a> Optional<'a> {
    fn add(&mut self, payload: &'a [u8]) {
        self.twice |= self.first.is_some();
        self.first.get_or_insert(payload);
    }

    /// The section's payload, if the module has one, or an error naming the section `name` if
    /// it has two.
    fn payload(self, name: &str) -> Result<Option<&'a [u8]>, PluginError> {
        if self.twice {
            return Err(PluginError::InvalidModule(format!(
                "the module has two {name} sections"
            )));
        }
        Ok(self.first)
    }
}

/// Finds the manifest, the settings schema, the services and the commands among the module's
/// sections.
fn read_sections(wasm: &[u8]) -> Result<Sections<'_>, PluginError> {
    let mut rest = strip_header(wasm)?;
    let mut manifest = None;
    let mut settings = Optional::default();
    let mut services = Optional::default();
    let mut commands = Optional::default();
    while let Some((section, after)) = split_section(rest)? {
        rest = after;
        if section.id != CUSTOM {
            continue;
        }
        let (name, payload) = custom_name(section.contents)?;
        if name == SECTION.as_bytes() && manifest.replace(payload).is_some() {
            return Err(invalid("the module has two achart.manifest sections"));
        }
        if name == settings_schema::SECTION.as_bytes() {
            settings.add(payload);
        }
        if name == services::SECTION.as_bytes() {
            services.add(payload);
        }
        if name == commands::SECTION.as_bytes() {
            commands.add(payload);
        }
    }
    let manifest = manifest.ok_or_else(|| invalid("the module has no achart.manifest section"))?;
    Ok(Sections {
        manifest,
        settings,
        services,
        commands,
    })
}

/// A section of a module.
struct Section<'a> {
    id: u8,
    /// The whole section: its id, its size and its contents.
    bytes: &'a [u8],
    contents: &'a [u8],
}

/// The module's sections, after the header.
fn strip_header(wasm: &[u8]) -> Result<&[u8], PluginError> {
    wasm.strip_prefix(&HEADER)
        .ok_or_else(|| invalid("not a WebAssembly module"))
}

/// Splits the section at the start of `sections` off the ones after it, or `None` if no
/// section is left.
fn split_section(sections: &[u8]) -> Result<Option<(Section<'_>, &[u8])>, PluginError> {
    let Some((&id, after_id)) = sections.split_first() else {
        return Ok(None);
    };
    let (size, after_size) = read_u32(after_id)
        .ok_or_else(|| invalid("a section's size is cut off or doesn't fit in 32 bits"))?;
    let past_end = || invalid("a section runs past the end of the module");
    let size = usize::try_from(size).map_err(|_too_large| past_end())?;
    let (contents, after) = after_size.split_at_checked(size).ok_or_else(past_end)?;
    let (bytes, _after) = sections
        .split_at_checked(sections.len() - after.len())
        .ok_or_else(past_end)?;
    Ok(Some((
        Section {
            id,
            bytes,
            contents,
        },
        after,
    )))
}

/// Splits a custom section's contents into its name and its payload.
fn custom_name(contents: &[u8]) -> Result<(&[u8], &[u8]), PluginError> {
    read_name(contents).ok_or_else(|| invalid("a custom section's name runs past the section"))
}

fn invalid(message: &str) -> PluginError {
    PluginError::InvalidModule(message.into())
}

fn decode_manifest(payload: &[u8]) -> Result<Manifest, PluginError> {
    Manifest::decode(payload).map_err(|error| PluginError::InvalidModule(error.to_string()))
}

/// Splits a custom section into its name and the bytes after it.
fn read_name(contents: &[u8]) -> Option<(&[u8], &[u8])> {
    let (len, rest) = read_u32(contents)?;
    rest.split_at_checked(usize::try_from(len).ok()?)
}

/// Reads an unsigned LEB128 `u32`, which takes at most 5 bytes, and returns it with the bytes
/// after it.
fn read_u32(bytes: &[u8]) -> Option<(u32, &[u8])> {
    let mut value: u32 = 0;
    for (index, (shift, &byte)) in (0_u32..32).step_by(7).zip(bytes).enumerate() {
        let bits = u32::from(byte & 0x7f);
        // The fifth byte holds the top 4 bits; anything above them doesn't fit.
        if shift == 28 && bits > 0x0f {
            return None;
        }
        value |= bits << shift;
        if byte & 0x80 == 0 {
            return Some((value, bytes.get(index + 1..)?));
        }
    }
    None
}

/// Appends `value` to `bytes` in unsigned LEB128.
///
/// A `usize` takes at most ten groups of seven bits. The loop is bounded by that so a broken
/// condition can't spin forever.
fn write_leb128(bytes: &mut Vec<u8>, mut value: usize) {
    for _ in 0..10 {
        let [low, ..] = (value & 0x7f).to_le_bytes();
        value >>= 7;
        if value == 0 {
            bytes.push(low);
            return;
        }
        bytes.push(low + 0x80);
    }
}

#[cfg(test)]
mod tests;
