//! `copy_out` of a region a plugin returned: the first 8 bytes are the packed `u64` its export
//! returned, and the rest is its memory.
//!
//! A region that claims more than the memory holds must fail before the host allocates for it.
//! libFuzzer fails any single allocation above `-malloc_limit_mb`, 2048 MB by default, so a host
//! that allocated what a region claims would crash the run once a region claims more than that.

#![no_main]

use achart_host::{Plugin, PluginError, Region, copy_out};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    let Some((packed, memory)) = bytes.split_first_chunk::<8>() else {
        return;
    };
    let region = Region::unpack(u64::from_le_bytes(*packed));
    let mut plugin = MemoryPlugin { memory };
    match copy_out(&mut plugin, region) {
        Ok(copied) => {
            let start = region.ptr as usize;
            let expected = memory.get(start..start + region.len as usize);
            assert_eq!(
                Some(&copied[..]),
                expected,
                "copy_out returns the region's bytes"
            );
        }
        Err(PluginError::OutOfBounds { .. }) => {
            let start = region.ptr as usize;
            let inside = start
                .checked_add(region.len as usize)
                .and_then(|end| memory.get(start..end));
            assert!(
                region.len > 0 && inside.is_none(),
                "only a non-empty region past the end of memory is out of bounds"
            );
        }
        Err(
            error @ (PluginError::InvalidModule(_)
            | PluginError::NoSuchExport(_)
            | PluginError::Abi(_)
            | PluginError::OutOfFuel
            | PluginError::DeadlineExceeded
            | PluginError::OutOfMemory
            | PluginError::Trap(_)),
        ) => panic!("only an out-of-bounds region may fail, got {error}"),
    }
});

/// A plugin that is only memory, and whose `free` does nothing.
struct MemoryPlugin<'a> {
    memory: &'a [u8],
}

impl Plugin for MemoryPlugin<'_> {
    fn call(&mut self, name: &str, _args: &[u64]) -> Result<Vec<u64>, PluginError> {
        match name {
            "free" => Ok(Vec::new()),
            _ => Err(PluginError::NoSuchExport(name.into())),
        }
    }

    fn read(&mut self, ptr: u32, buffer: &mut [u8]) -> Result<(), PluginError> {
        let start = ptr as usize;
        let source = start
            .checked_add(buffer.len())
            .and_then(|end| self.memory.get(start..end))
            .ok_or(PluginError::OutOfBounds {
                ptr,
                len: buffer.len(),
            })?;
        buffer.copy_from_slice(source);
        Ok(())
    }

    fn write(&mut self, ptr: u32, bytes: &[u8]) -> Result<(), PluginError> {
        Err(PluginError::OutOfBounds {
            ptr,
            len: bytes.len(),
        })
    }

    fn set_fuel(&mut self, _fuel: u64) -> Result<(), PluginError> {
        Ok(())
    }

    fn fuel(&self) -> Result<u64, PluginError> {
        Ok(u64::MAX)
    }
}
