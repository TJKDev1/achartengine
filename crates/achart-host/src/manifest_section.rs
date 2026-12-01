//! Reads a plugin's manifest from its module before anything runs (ADR 0012).

use achart_abi::Manifest;
use achart_abi::manifest::SECTION;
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
/// `achart.manifest` section or has two, or the manifest doesn't decode, for instance because
/// the plugin was built for another ABI version.
pub fn read_manifest(wasm: &[u8]) -> Result<Manifest, PluginError> {
    let invalid = |message: &str| PluginError::InvalidModule(message.into());
    let mut rest = wasm
        .strip_prefix(&HEADER)
        .ok_or_else(|| invalid("not a WebAssembly module"))?;
    let mut manifest = None;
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
    }
    let payload = manifest.ok_or_else(|| invalid("the module has no achart.manifest section"))?;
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
