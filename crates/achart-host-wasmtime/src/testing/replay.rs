//! Replays a single-node [`Recording`] against a compiled WASM module on wasmtime (#262,
//! ADR 0074).
//!
//! Runs with fuel only (no app, window, network, or wall-clock deadlines) and reports either the
//! matching DESIGN §7 output hash or the exact step and port where the module diverged.

use std::fs;
use std::io::Read;
use std::path::Path;

use achart_host::{
    MAX_RECORDING_BYTES, NodeReplayError, Recording, ReplayOptions, ReplayReport, Runtime,
    check_settings_for, read_manifest, read_settings_schema, replay_node,
};

use super::cached_runtime;

/// Reads at most `max_bytes + 1` bytes from `reader` so oversized inputs fail decoding cleanly
/// without allocating the entire stream into memory.
pub(super) fn read_bounded(reader: impl Read, max_bytes: usize) -> Result<Vec<u8>, std::io::Error> {
    let limit = u64::try_from(max_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let mut bytes = Vec::new();
    reader.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Replays `recording` against the compiled WASM plugin `wasm` using [`ReplayOptions::default`].
///
/// Validates the module's manifest, role, and settings schema (if declared), runs the module on
/// wasmtime limited by fuel only, and compares every step's DESIGN §7 output hashes against the
/// recording. Stops cleanly at any recorded store-read marker; use [`replay_with`] to supply
/// store contents.
///
/// # Errors
///
/// Returns [`NodeReplayError`] if the module fails validation or instantiation, hits a redacted
/// store-read marker without supplied store contents, makes an unexpected host call, traps or
/// runs out of fuel unexpectedly, or diverges from the recorded outputs at any step and port.
pub fn replay(recording: &Recording, wasm: &[u8]) -> Result<ReplayReport, NodeReplayError> {
    replay_with(recording, wasm, &ReplayOptions::default())
}

/// As [`replay`], using custom [`ReplayOptions`] (such as test-supplied store contents for
/// resolving redacted store reads).
///
/// # Errors
///
/// As [`replay`].
pub fn replay_with(
    recording: &Recording,
    wasm: &[u8],
    options: &ReplayOptions,
) -> Result<ReplayReport, NodeReplayError> {
    let manifest =
        read_manifest(wasm).map_err(|error| NodeReplayError::Module(error.to_string()))?;
    if !manifest.roles.contains(&recording.role) {
        return Err(NodeReplayError::Module(format!(
            "`{}` doesn't declare the `{:?}` role recorded by this file",
            manifest.id, recording.role
        )));
    }
    if let Some(schema) =
        read_settings_schema(wasm).map_err(|error| NodeReplayError::Module(error.to_string()))?
    {
        check_settings_for(&schema, &recording.description.settings, Some(&manifest.id))
            .map_err(|error| NodeReplayError::Module(error.message))?;
    }
    let runtime = cached_runtime().map_err(|error| NodeReplayError::Module(error.to_string()))?;
    let module = runtime
        .load(wasm)
        .map_err(|error| NodeReplayError::Module(error.to_string()))?;
    replay_node(&runtime, &module, recording, options)
}

/// Decodes a serialized [`Recording`] from `bytes` and replays it against `wasm` with `options`.
///
/// # Errors
///
/// Returns [`NodeReplayError::Recording`] if `bytes` fails to decode, or any error from
/// [`replay_with`].
pub fn replay_bytes(
    bytes: &[u8],
    wasm: &[u8],
    options: &ReplayOptions,
) -> Result<ReplayReport, NodeReplayError> {
    let recording =
        Recording::decode(bytes).map_err(|error| NodeReplayError::Recording(error.to_string()))?;
    replay_with(&recording, wasm, options)
}

/// Reads a serialized [`Recording`] file at `path`, decodes it, and replays it against `wasm`
/// with `options`.
///
/// # Errors
///
/// Returns [`NodeReplayError::Recording`] if the file can't be read or fails to decode, or any
/// error from [`replay_with`].
pub fn replay_file(
    path: impl AsRef<Path>,
    wasm: &[u8],
    options: &ReplayOptions,
) -> Result<ReplayReport, NodeReplayError> {
    let path = path.as_ref();
    let file = fs::File::open(path).map_err(|error| {
        NodeReplayError::Recording(format!("couldn't read {}: {error}", path.display()))
    })?;
    let bytes = read_bounded(file, MAX_RECORDING_BYTES).map_err(|error| {
        NodeReplayError::Recording(format!("couldn't read {}: {error}", path.display()))
    })?;
    replay_bytes(&bytes, wasm, options)
}
