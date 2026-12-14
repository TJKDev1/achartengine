//! `Response::decode` the panel's `PanelResponse::decode` and the shell's
//! `ShellResponse::decode` on any bytes: what the host reads
//! back from a plugin's `call`.

#![no_main]

use achart_abi::Response;
use achart_abi::panel::PanelResponse;
use achart_abi::shell::ShellResponse;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    // A panel's messages are types of their own (ADR 0063), which the same bytes go through.
    if let Ok(panel) = PanelResponse::decode(bytes) {
        let encoded = panel
            .encode()
            .expect("a decoded panel response fits in u32 lengths");
        let again = PanelResponse::decode(&encoded).expect("an encoded panel response decodes");
        assert_eq!(
            again.encode().expect("it encoded once"),
            encoded,
            "decode, encode, decode is stable"
        );
    }
    // So are the shell's (ADR 0064).
    if let Ok(shell) = ShellResponse::decode(bytes) {
        let encoded = shell
            .encode()
            .expect("a decoded shell response fits in u32 lengths");
        let again = ShellResponse::decode(&encoded).expect("an encoded shell response decodes");
        assert_eq!(
            again.encode().expect("it encoded once"),
            encoded,
            "decode, encode, decode is stable"
        );
    }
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
