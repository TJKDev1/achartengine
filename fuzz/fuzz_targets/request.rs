//! `Request::decode`, the panel's `PanelRequest::decode`, the shell's `ShellRequest::decode`
//! and `HostRequest::decode` on any bytes. Plugins decode requests, but the column decoder this
//! reaches is the one the host runs on every response, and the host decodes every host call a
//! plugin makes, the shell's included.

#![no_main]

use achart_abi::panel::PanelRequest;
use achart_abi::shell::ShellRequest;
use achart_abi::{HostRequest, Request};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    // A panel's messages are types of their own (ADR 0063), which the same bytes go through.
    if let Ok(panel) = PanelRequest::decode(bytes) {
        let encoded = panel
            .encode()
            .expect("a decoded panel request fits in u32 lengths");
        let again = PanelRequest::decode(&encoded).expect("an encoded panel request decodes");
        assert_eq!(
            again.encode().expect("it encoded once"),
            encoded,
            "decode, encode, decode is stable"
        );
    }
    // So are the shell's (ADR 0064).
    if let Ok(shell) = ShellRequest::decode(bytes) {
        let encoded = shell
            .encode()
            .expect("a decoded shell request fits in u32 lengths");
        let again = ShellRequest::decode(&encoded).expect("an encoded shell request decodes");
        assert_eq!(
            again.encode().expect("it encoded once"),
            encoded,
            "decode, encode, decode is stable"
        );
    }
    // A host call, which any plugin sends (ADR 0064 and ADR 0075 add the shell's, 17 to 33).
    if let Ok(call) = HostRequest::decode(bytes) {
        let encoded = call
            .encode()
            .expect("a decoded host call fits in u32 lengths");
        let again = HostRequest::decode(&encoded).expect("an encoded host call decodes");
        assert_eq!(
            again.encode().expect("it encoded once"),
            encoded,
            "decode, encode, decode is stable"
        );
    }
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
