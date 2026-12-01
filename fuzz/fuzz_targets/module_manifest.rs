//! `read_manifest` on any bytes: the host walks a plugin's module to find its manifest before
//! compiling it.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|wasm: &[u8]| {
    let _manifest = achart_host::read_manifest(wasm);
});
