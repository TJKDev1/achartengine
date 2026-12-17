//! `SearchAnswer::decode` on any bytes: the host decodes each answer a `palette.search` provider
//! returns (ADR 0075).

#![no_main]

use achart_abi::palette::SearchAnswer;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    let Ok(answer) = SearchAnswer::decode(bytes) else {
        return;
    };
    // Compared as bytes, because a decoded NaN setting is never equal to itself.
    let encoded = answer
        .encode()
        .expect("a decoded search answer keeps the palette contract's limits");
    let again = SearchAnswer::decode(&encoded).expect("an encoded search answer decodes");
    assert_eq!(
        again.encode().expect("it encoded once"),
        encoded,
        "decode, encode, decode is stable"
    );
});
