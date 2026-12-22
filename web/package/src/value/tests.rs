use achart_core::{NodeId, PaneId, SeriesId};
use achart_draw::theme::{ColorToken, Token};
use achart_web::{Click, CrosshairAt, Event, Latest, ShownRange, ThemeWarning, TimeRange};

use super::{Value, counted, event, events, id_from_js, js_id, js_node_id, warnings, whole_number};

/// A list of `values`.
fn list(values: impl IntoIterator<Item = Value>) -> Value {
    Value::List(values.into_iter().collect())
}

#[test]
fn whole_numbers_are_the_ones_a_js_number_holds_exactly() {
    let cases = [
        (20.0, Some(20)),
        (-3.0, Some(-3)),
        (0.0, Some(0)),
        (9_007_199_254_740_991.0, Some(9_007_199_254_740_991)),
        (-9_007_199_254_740_991.0, Some(-9_007_199_254_740_991)),
        (9_007_199_254_740_992.0, None),
        (-9_007_199_254_740_992.0, None),
        (2.5, None),
        (-0.5, None),
        (f64::NAN, None),
        (f64::INFINITY, None),
        (f64::NEG_INFINITY, None),
    ];
    for (number, expected) in cases {
        assert_eq!(whole_number(number), expected, "{number}");
    }
}

#[test]
fn ids_are_whole_numbers_from_zero() {
    let cases = [
        (0.0, Some(0)),
        (7.0, Some(7)),
        (-1.0, None),
        (1.5, None),
        (f64::NAN, None),
    ];
    for (number, expected) in cases {
        assert_eq!(id_from_js(number), expected, "{number}");
    }
    assert_eq!(
        Value::from(js_id(7)),
        Value::Number(7.0),
        "an id as a number"
    );
    assert_eq!(
        Value::from(js_node_id(NodeId::from_index(4))),
        Value::Number(4.0),
        "a node's id"
    );
}

#[test]
fn values_say_what_they_hold() {
    let cases = [
        (Value::Null, None, None, None),
        (Value::Bool(true), None, Some(true), None),
        (Value::Number(2.0), Some(2.0), None, None),
        (Value::from("a"), None, None, Some("a".to_owned())),
        (Value::List(Vec::new()), None, None, None),
    ];
    for (value, number, boolean, text) in cases {
        assert_eq!(value.as_number(), number, "{value:?}'s number");
        assert_eq!(value.as_bool(), boolean, "{value:?}'s boolean");
        assert_eq!(value.clone().into_text(), text, "{value:?}'s text");
    }
    assert_eq!(Value::from(None), Value::Null, "no number");
    assert_eq!(Value::from(Some(1.5)), Value::Number(1.5), "a number");
}

#[test]
fn crosshair_and_click_events_are_arrays_with_their_kind_first() {
    let crosshair = CrosshairAt {
        time: 60_000.0,
        values: vec![(SeriesId(2), Some(10.5)), (SeriesId(3), None)],
    };
    let click = Click {
        time: 120_000.0,
        value: Some(11.0),
        pane: PaneId(1),
    };
    let cases = [
        (
            Event::Crosshair(None),
            list(["crosshair".into(), Value::Null]),
        ),
        (
            Event::Crosshair(Some(crosshair)),
            list([
                "crosshair".into(),
                60_000.0.into(),
                list([
                    list([2.0.into(), 10.5.into()]),
                    list([3.0.into(), Value::Null]),
                ]),
            ]),
        ),
        (
            Event::Click(click),
            list(["click".into(), 120_000.0.into(), 11.0.into(), 1.0.into()]),
        ),
        (
            Event::Click(Click {
                value: None,
                ..click
            }),
            list(["click".into(), 120_000.0.into(), Value::Null, 1.0.into()]),
        ),
    ];
    for (given, expected) in cases {
        assert_eq!(event(&given), expected, "{given:?}");
    }
}

#[test]
fn range_older_and_error_events_are_arrays_with_their_kind_first() {
    let range = TimeRange {
        from: 0.0,
        to: 180_000.0,
    };
    let cases = [
        (Event::Range(None), list(["range".into(), Value::Null])),
        (
            Event::Range(Some(ShownRange {
                times: range,
                latest: None,
            })),
            list(["range".into(), 0.0.into(), 180_000.0.into()]),
        ),
        (
            Event::Range(Some(ShownRange {
                times: range,
                latest: Some(Latest::new(7.5, 4.0).unwrap()),
            })),
            list([
                "range".into(),
                0.0.into(),
                180_000.0.into(),
                7.5.into(),
                4.0.into(),
            ]),
        ),
        (
            Event::Older {
                feed: NodeId::from_index(5),
                before: 60_000.0,
            },
            list(["older".into(), 5.0.into(), 60_000.0.into()]),
        ),
        (
            Event::Error("it broke".into()),
            list(["error".into(), "it broke".into()]),
        ),
    ];
    for (given, expected) in cases {
        assert_eq!(event(&given), expected, "{given:?}");
    }
}

#[test]
fn events_keep_their_order() {
    let both = [Event::Crosshair(None), Event::Range(None)];
    assert_eq!(
        events(&both),
        list([event(&both[0]), event(&both[1])]),
        "events in order"
    );
}

#[test]
fn warnings_are_arrays_of_layer_token_and_message() {
    let given = [
        ThemeWarning {
            layer: Some(1),
            token: Some(Token::Color(ColorToken::Up)),
            message: "too pale".into(),
        },
        ThemeWarning {
            layer: None,
            token: None,
            message: "too little contrast".into(),
        },
    ];
    let expected = list([
        list([1.0.into(), "color.up".into(), "too pale".into()]),
        list([Value::Null, Value::Null, "too little contrast".into()]),
    ]);
    assert_eq!(warnings(&given), expected, "both warnings");
}

#[test]
fn counts_are_plural_unless_one() {
    assert_eq!(counted(0, "row"), "0 rows", "none");
    assert_eq!(counted(1, "row"), "1 row", "one");
    assert_eq!(counted(2, "row"), "2 rows", "two");
}
