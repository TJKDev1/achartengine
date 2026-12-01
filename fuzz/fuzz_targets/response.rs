//! `Response::decode` on any bytes: what the host reads back from a plugin's `call`.

#![no_main]

use achart_abi::Response;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    let Ok(response) = Response::decode(bytes) else {
        return;
    };
    // Compared as bytes, because a decoded NaN is never equal to itself.
    let encoded = response
        .encode()
        .expect("a decoded response fits in u32 lengths");
    let again = Response::decode(&encoded).expect("an encoded response decodes");
    assert_eq!(
        again.encode().expect("it encoded once"),
        encoded,
        "decode, encode, decode is stable"
    );
});
