//! Reads a plugin's manifest (ADR 0012), settings schema (ADR 0040), services (ADR 0046) and
//! commands (ADR 0052) from its module before anything runs.

use achart_abi::manifest::SECTION;
use achart_abi::{
    Commands, Manifest, Services, SettingsSchema, commands, services, settings_schema,
};
use alloc::format;
use alloc::string::ToString;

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
    decode_manifest(sections.manifest)?;
    sections
        .settings
        .payload(settings_schema::SECTION)?
        .map(|payload| {
            SettingsSchema::decode(payload).map_err(|error| {
                PluginError::InvalidModule(format!("invalid settings schema: {error}"))
            })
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
/// `achart.services` sections or the services don't decode.
pub fn read_services(wasm: &[u8]) -> Result<Services, PluginError> {
    let sections = read_sections(wasm)?;
    decode_manifest(sections.manifest)?;
    let Some(payload) = sections.services.payload(services::SECTION)? else {
        return Ok(Services::default());
    };
    Services::decode(payload)
        .map_err(|error| PluginError::InvalidModule(format!("invalid services: {error}")))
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
    let invalid = |message: &str| PluginError::InvalidModule(message.into());
    let mut rest = wasm
        .strip_prefix(&HEADER)
        .ok_or_else(|| invalid("not a WebAssembly module"))?;
    let mut manifest = None;
    let mut settings = Optional::default();
    let mut services = Optional::default();
    let mut commands = Optional::default();
    while let Some((&id, after_id)) = rest.split_first() {
        let (size, after_size) = read_u32(after_id)
            .ok_or_else(|| invalid("a section's size is cut off or doesn't fit in 32 bits"))?;
        let (contents, after) = usize::try_from(size)
            .ok()
            .and_then(|size| after_size.split_at_checked(size))
            .ok_or_else(|| invalid("a section runs past the end of the module"))?;
        rest = after;
        if id != CUSTOM {
            continue;
        }
        let (name, payload) = read_name(contents)
            .ok_or_else(|| invalid("a custom section's name runs past the section"))?;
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

#[cfg(test)]
mod tests;
