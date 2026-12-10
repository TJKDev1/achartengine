use achart_core::Timestamp;

use super::{
    ALERT, Alert, CROSSHAIR, Crosshair, CrosshairAt, SELECTION, Selected, Selection, TopicMessage,
};
use crate::DecodeError;
use crate::manifest::valid_id;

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

#[test]
fn each_topic_is_a_valid_name_with_its_version() {
    assert_eq!(Alert::TOPIC, "alert");
    assert_eq!(Crosshair::TOPIC, "crosshair.1");
    assert_eq!(Selection::TOPIC, "selection.1");
    for topic in [ALERT, CROSSHAIR, SELECTION] {
        assert!(valid_id(topic), "{topic}");
    }
}

fn crosshair(at: Option<(i64, Option<f64>)>) -> Crosshair {
    Crosshair {
        source: "pane.1".into(),
        at: at.map(|(time, price)| CrosshairAt {
            time: Timestamp(time),
            price,
        }),
    }
}

#[test]
fn crosshairs_round_trip() {
    for crosshair in [
        crosshair(None),
        crosshair(Some((i64::MIN, None))),
        crosshair(Some((7, Some(-0.5)))),
    ] {
        let bytes = crosshair.encode().unwrap();
        assert_eq!(
            Crosshair::decode(&bytes),
            Ok(crosshair.clone()),
            "{crosshair:?}"
        );
    }
}

#[test]
fn the_crosshair_layout_is_fixed() {
    let moved = Crosshair {
        source: "a".into(),
        at: Some(CrosshairAt {
            time: Timestamp(5),
            price: Some(2.0),
        }),
    };
    assert_eq!(
        moved.encode().unwrap(),
        [0x92, 0xa1, b'a', 0x92, 5, 0xcb, 0x40, 0, 0, 0, 0, 0, 0, 0],
        "[source, [time, price]]"
    );
    let over_the_axis = Crosshair {
        source: "a".into(),
        at: Some(CrosshairAt {
            time: Timestamp(5),
            price: None,
        }),
    };
    assert_eq!(
        over_the_axis.encode().unwrap(),
        [0x92, 0xa1, b'a', 0x92, 5, 0xc0],
        "[source, [time, nil]]"
    );
    let left = Crosshair {
        source: "a".into(),
        at: None,
    };
    assert_eq!(left.encode().unwrap(), [0x92, 0xa1, b'a', 0xc0]);
}

#[test]
fn a_crosshairs_nan_price_is_canonical() {
    let mut bytes = alloc::vec![0x92, 0xa0, 0x92, 0, 0xcb];
    bytes.extend_from_slice(&0x7ff8_0000_dead_beef_u64.to_be_bytes());
    let decoded = Crosshair::decode(&bytes).unwrap();
    let price = decoded.at.unwrap().price.unwrap();
    assert_eq!(price.to_bits(), f64::NAN.to_bits());
}

#[test]
fn a_malformed_crosshair_is_refused() {
    let malformed = |expected, at| Err(DecodeError::Malformed { expected, at });
    for (bytes, expected) in [
        (
            &[0x91, 0xa0][..],
            malformed("a crosshair: an array of 2", 0),
        ),
        (
            &[0x92, 0, 0xc0],
            malformed("a crosshair's source: a str", 1),
        ),
        (
            &[0x92, 0xa0, 0x91, 0],
            malformed("a crosshair's place: nil or an array of 2", 2),
        ),
        (
            &[0x92, 0xa0, 0x92, 0xa0, 0xc0],
            malformed("a crosshair's time: an integer", 3),
        ),
        (
            &[0x92, 0xa0, 0x92, 0, 0],
            malformed("a crosshair's price: nil or an f64", 4),
        ),
        (
            &[0x92, 0xa0, 0xc0, 0],
            Err(DecodeError::TrailingBytes { at: 3 }),
        ),
    ] {
        assert_eq!(Crosshair::decode(bytes), expected, "{bytes:x?}");
    }
}

fn selection(selected: Selected) -> Selection {
    Selection {
        source: "watchlist".into(),
        selected,
    }
}

#[test]
fn selections_round_trip() {
    for selection in [
        selection(Selected::Nothing),
        selection(Selected::Symbol("BTCUSDT".into())),
        selection(Selected::Rows {
            from: Timestamp(3),
            to: Timestamp(3),
        }),
        selection(Selected::Rows {
            from: Timestamp(i64::MIN),
            to: Timestamp(i64::MAX),
        }),
    ] {
        let bytes = selection.encode().unwrap();
        assert_eq!(
            Selection::decode(&bytes),
            Ok(selection.clone()),
            "{selection:?}"
        );
    }
}

#[test]
fn the_selection_layout_is_fixed() {
    let source = |selected| Selection {
        source: "a".into(),
        selected,
    };
    for (selection, bytes) in [
        (source(Selected::Nothing), &[0x92, 0xa1, b'a', 0x91, 0][..]),
        (
            source(Selected::Symbol("X".into())),
            &[0x92, 0xa1, b'a', 0x92, 1, 0xa1, b'X'],
        ),
        (
            source(Selected::Rows {
                from: Timestamp(1),
                to: Timestamp(2),
            }),
            &[0x92, 0xa1, b'a', 0x93, 2, 1, 2],
        ),
    ] {
        assert_eq!(selection.encode().unwrap(), bytes, "{selection:?}");
    }
}

#[test]
fn a_malformed_selection_is_refused() {
    let selected = "what is selected: [0], [1, symbol] or [2, from, to] with from <= to";
    let malformed = |expected, at| Err(DecodeError::Malformed { expected, at });
    for (bytes, expected) in [
        (
            &[0x91, 0xa0][..],
            malformed("a selection: an array of 2", 0),
        ),
        (
            &[0x92, 0, 0x91, 0],
            malformed("a selection's source: a str", 1),
        ),
        (&[0x92, 0xa0, 0x92, 0, 0], malformed(selected, 2)),
        (&[0x92, 0xa0, 0x91, 1], malformed(selected, 2)),
        (&[0x92, 0xa0, 0x91, 3], malformed(selected, 2)),
        (&[0x92, 0xa0, 0x93, 2, 2, 1], malformed(selected, 2)),
        (&[0x92, 0xa0, 0x92, 1, 0], malformed(selected, 4)),
        (
            &[0x92, 0xa0, 0x91, 0, 0],
            Err(DecodeError::TrailingBytes { at: 4 }),
        ),
    ] {
        assert_eq!(Selection::decode(bytes), expected, "{bytes:x?}");
    }
}
