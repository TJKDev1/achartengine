//! `Manifest::decode` on any bytes: the contents of a plugin's `achart.manifest` section
//! (ADR 0012). Only the SDK's `const` encoder writes manifests, so there is no round trip.

#![no_main]

use achart_abi::Manifest;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    let _decoded = Manifest::decode(bytes);
});
