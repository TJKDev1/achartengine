//! `Settings::decode` on any bytes: the settings in an Init request (ADR 0008).

#![no_main]

use achart_abi::{Settings, SettingsCodec};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    let Ok(settings) = Settings::decode(bytes) else {
        return;
    };
    // Compared as bytes, because a decoded NaN is never equal to itself.
    let encoded = settings
        .encode()
        .expect("decoded settings fit in u32 lengths");
    let again = Settings::decode(&encoded).expect("encoded settings decode");
    assert_eq!(
        again.encode().expect("they encoded once"),
        encoded,
        "decode, encode, decode is stable"
    );
});
