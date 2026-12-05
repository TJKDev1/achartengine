use achart_sdk::core::Timestamp;
use achart_sdk::host::bus::Alert;

use super::alert;

fn body(text: &str) -> String {
    alert(&Alert {
        time: Timestamp(1_700_000_000_000),
        text: text.into(),
    })
}

#[test]
fn the_body_has_the_time_and_the_text() {
    assert_eq!(
        body("bought 1"),
        r#"{"time":1700000000000,"text":"bought 1"}"#
    );
}

#[test]
fn the_text_is_escaped() {
    let cases = [
        ("say \"hi\"", r#"say \"hi\""#),
        ("a\\b", r"a\\b"),
        ("one\ntwo\r\tthree", r"one\ntwo\r\tthree"),
        ("\u{1}\u{1f}", r"\u0001\u001f"),
        ("ünï €", "ünï €"),
    ];
    for (text, escaped) in cases {
        assert_eq!(
            body(text),
            format!(r#"{{"time":1700000000000,"text":"{escaped}"}}"#),
            "{text:?}"
        );
    }
}
