//! `AskAnswer::decode` on any bytes, plan steps included: the host decodes each answer a
//! `palette.ask` provider returns (ADR 0075).

#![no_main]

use achart_abi::palette::AskAnswer;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    let Ok(answer) = AskAnswer::decode(bytes) else {
        return;
    };
    // Compared as bytes, because a decoded NaN setting is never equal to itself.
    let encoded = answer
        .encode()
        .expect("a decoded ask answer keeps the palette contract's limits");
    let again = AskAnswer::decode(&encoded).expect("an encoded ask answer decodes");
    assert_eq!(
        again.encode().expect("it encoded once"),
        encoded,
        "decode, encode, decode is stable"
    );
});
