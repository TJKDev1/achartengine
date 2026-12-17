//! `HostRequest::decode` on any bytes: what the host reads whenever a plugin calls
//! `achart::host_call` (ADR 0014).

#![no_main]

use achart_abi::HostRequest;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    let Ok(call) = HostRequest::decode(bytes) else {
        return;
    };
    // Compared as bytes, because a decoded NaN font size is never equal to itself.
    let encoded = call
        .encode()
        .expect("a decoded host call fits in u32 lengths");
    let again = HostRequest::decode(&encoded).expect("an encoded host call decodes");
    assert_eq!(
        again.encode().expect("it encoded once"),
        encoded,
        "decode, encode, decode is stable"
    );
});
