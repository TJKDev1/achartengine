//! `Request::decode` on any bytes. A plugin decodes requests, so this is the plugin's side of
//! the ABI, but the column decoder it reaches is the one the host uses on responses.

#![no_main]

use achart_abi::Request;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    let Ok(request) = Request::decode(bytes) else {
        return;
    };
    // Compared as bytes, because a decoded NaN is never equal to itself.
    let encoded = request
        .encode()
        .expect("a decoded request fits in u32 lengths");
    let again = Request::decode(&encoded).expect("an encoded request decodes");
    assert_eq!(
        again.encode().expect("it encoded once"),
        encoded,
        "decode, encode, decode is stable"
    );
});
