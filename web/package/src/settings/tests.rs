use achart_core::settings::{LineStyle, StaticFieldKind};
use achart_core::{Setting, Settings};

use super::{setting_of, settings_for, what_it_takes};
use crate::value::Value;

/// `pairs` as the flat list the wrapper passes.
fn given(pairs: &[(&str, Value)]) -> Vec<Value> {
    pairs
        .iter()
        .flat_map(|(name, value)| [Value::from(*name), value.clone()])
        .collect()
}

#[test]
fn only_the_settings_given_are_set() {
    let settings = settings_for("achart.sma", Vec::new()).unwrap();
    assert_eq!(
        settings,
        Settings::new(),
        "the session fills in the defaults"
    );
}

#[test]
fn a_name_the_schema_lacks_keeps_its_values_type() {
    let given = given(&[
        ("length", Value::Number(5.0)),
        ("label", Value::from("x")),
        ("shown", Value::Bool(true)),
    ]);
    let expected = Settings::new()
        .with("length", 5.0)
        .with("label", "x")
        .with("shown", true);
    assert_eq!(
        settings_for("achart.sma", given),
        Ok(expected),
        "for the session to refuse"
    );
    assert_eq!(
        settings_for("achart.sma", vec![Value::from("length"), Value::Null]),
        Err(
            "the setting `length` of `achart.sma` takes a number, a string or true or false"
                .to_owned()
        ),
        "null"
    );
}

#[test]
fn given_settings_get_the_schemas_types() {
    let cases = [
        (
            "an integer from a whole number",
            "achart.sma",
            given(&[("period", Value::Number(50.0))]),
            ("period", Setting::Int(50)),
        ),
        (
            "a column",
            "achart.ema",
            given(&[("column", Value::from("open"))]),
            ("column", Setting::Str("open".into())),
        ),
        (
            "an f64 from a whole number",
            "chart.candles",
            given(&[("body_fraction", Value::Number(1.0))]),
            ("body_fraction", Setting::F64(1.0)),
        ),
        (
            "a choice",
            "chart.histogram",
            given(&[("colors", Value::from("direction"))]),
            ("colors", Setting::Str("direction".into())),
        ),
    ];
    for (case, kind, given, (name, expected)) in cases {
        let settings = settings_for(kind, given).unwrap();
        assert_eq!(settings.get(name), Some(&expected), "{case}");
    }
}

#[test]
fn the_last_value_given_for_a_name_wins() {
    let settings = settings_for(
        "achart.sma",
        given(&[
            ("period", Value::Number(5.0)),
            ("period", Value::Number(7.0)),
        ]),
    )
    .unwrap();
    assert_eq!(settings.int("period"), Ok(7), "the second");
}

#[test]
fn settings_that_dont_fit_the_kind_are_refused() {
    let cases = [
        (
            "a kind the package lacks",
            "achart.rsi",
            Vec::new(),
            "the chart has no kind `achart.rsi` built in; a plugin's kind needs the full engine",
        ),
        (
            "a name that isn't a string",
            "achart.sma",
            vec![Value::Number(5.0), Value::Number(5.0)],
            "settings are a name and then its value, for each setting",
        ),
        (
            "a name without a value",
            "achart.sma",
            vec![Value::from("period")],
            "the setting `period` of `achart.sma` takes a whole number",
        ),
        (
            "a fraction for an integer",
            "achart.sma",
            given(&[("period", Value::Number(2.5))]),
            "the setting `period` of `achart.sma` takes a whole number",
        ),
        (
            "a number for a column",
            "chart.line",
            given(&[("column", Value::Number(1.0))]),
            "the setting `column` of `chart.line` takes a string",
        ),
    ];
    for (case, kind, given, expected) in cases {
        assert_eq!(
            settings_for(kind, given),
            Err(expected.to_owned()),
            "{case}"
        );
    }
}

#[test]
fn each_field_kind_takes_its_type() {
    let number = Value::Number(3.0);
    let fraction = Value::Number(0.5);
    let text = Value::from("x");
    let yes = Value::Bool(true);
    let int = StaticFieldKind::Int {
        default: 0,
        min: 0,
        max: 9,
        step: 1,
    };
    let f64 = StaticFieldKind::F64 {
        default: 0.0,
        min: 0.0,
        max: 1.0,
        step: 0.1,
    };
    let bool = StaticFieldKind::Bool { default: false };
    let cases = [
        (int, number.clone(), Some(Setting::Int(3)), "a whole number"),
        (int, fraction.clone(), None, "a whole number"),
        (int, text.clone(), None, "a whole number"),
        (f64, fraction, Some(Setting::F64(0.5)), "a number"),
        (f64, yes.clone(), None, "a number"),
        (bool, yes, Some(Setting::Bool(true)), "true or false"),
        (bool, number.clone(), None, "true or false"),
    ];
    for (kind, value, expected, takes) in cases {
        assert_eq!(
            setting_of(kind, value.clone()),
            expected,
            "{kind:?} of {value:?}"
        );
        assert_eq!(what_it_takes(kind), takes, "{kind:?}");
    }
}

#[test]
fn the_string_kinds_take_a_string() {
    let text = Value::from("x");
    let number = Value::Number(3.0);
    let strings = [
        StaticFieldKind::Text { default: "" },
        StaticFieldKind::Choice {
            default: "",
            options: &[],
        },
        StaticFieldKind::Colour { default: "#000" },
        StaticFieldKind::LineStyle {
            default: LineStyle::Solid,
        },
        StaticFieldKind::Column {
            default: "",
            types: &[],
        },
    ];
    for kind in strings {
        assert_eq!(
            setting_of(kind, text.clone()),
            Some(Setting::Str("x".into())),
            "{kind:?}"
        );
        assert_eq!(
            setting_of(kind, number.clone()),
            None,
            "{kind:?} of a number"
        );
        assert_eq!(what_it_takes(kind), "a string", "{kind:?}");
    }
}
