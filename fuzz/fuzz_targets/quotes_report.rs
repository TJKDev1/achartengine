//! `Report::decode` on any bytes: the host decodes each report a source's quotes instance makes
//! (ADR 0102).

#![no_main]

use achart_abi::quotes::Report;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    let Ok(report) = Report::decode(bytes) else {
        return;
    };
    let encoded = report
        .encode()
        .expect("a decoded report keeps the contract's limits");
    assert_eq!(
        Report::decode(&encoded).expect("an encoded report decodes"),
        report,
        "decode, encode, decode is stable"
    );
});
