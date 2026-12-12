//! `CatalogAnswer::decode` on any bytes: the app decodes each page a source's catalog answers
//! (ADR 0067).

#![no_main]

use achart_abi::catalog::CatalogAnswer;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    let Ok(answer) = CatalogAnswer::decode(bytes) else {
        return;
    };
    // Compared as bytes, because a decoded NaN setting is never equal to itself.
    let encoded = answer
        .encode()
        .expect("a decoded answer keeps the catalog's limits");
    let again = CatalogAnswer::decode(&encoded).expect("an encoded answer decodes");
    assert_eq!(
        again.encode().expect("it encoded once"),
        encoded,
        "decode, encode, decode is stable"
    );
});
