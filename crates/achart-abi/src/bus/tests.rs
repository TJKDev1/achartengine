use achart_core::Timestamp;

use super::Alert;
use crate::DecodeError;

fn alert(time: i64, text: &str) -> Alert {
    Alert {
        time: Timestamp(time),
        text: text.into(),
    }
}

#[test]
fn alerts_round_trip() {
    for alert in [
        alert(0, ""),
        alert(i64::MIN, "BTC crossed 100,000"),
        alert(i64::MAX, "ünï"),
    ] {
        let bytes = alert.encode().unwrap();
        assert_eq!(Alert::decode(&bytes), Ok(alert.clone()), "{alert:?}");
    }
}

#[test]
fn the_layout_is_fixed() {
    assert_eq!(
        alert(5, "hi").encode().unwrap(),
        [0x92, 5, 0xa2, b'h', b'i'],
        "[time, text]"
    );
}

#[test]
fn a_malformed_alert_is_refused() {
    let malformed = |expected, at| Err(DecodeError::Malformed { expected, at });
    for (bytes, expected) in [
        (&[0x91, 5][..], malformed("an alert: an array of 2", 0)),
        (
            &[0x92, 0xa0, 0xa0],
            malformed("an alert's time: an integer", 1),
        ),
        (&[0x92, 5, 5], malformed("an alert's text: a str", 2)),
        (
            &[0x92, 5, 0xa0, 0],
            Err(DecodeError::TrailingBytes { at: 3 }),
        ),
    ] {
        assert_eq!(Alert::decode(bytes), expected, "{bytes:x?}");
    }
}
