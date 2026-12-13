use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::{
    LineStyle, Setting, SettingError, Settings, StaticChoice, StaticField, StaticGroup,
    StaticSettingsSchema,
};
use crate::ColumnType;

fn sma() -> Settings {
    Settings::new()
        .with("period", 20_i64)
        .with("column", "close")
}

#[test]
fn getters_return_values_of_their_type() {
    let settings = Settings::new()
        .with("on", true)
        .with("period", 20_i64)
        .with("start", 1.5)
        .with("column", "close");
    assert_eq!(settings.bool("on"), Ok(true));
    assert_eq!(settings.int("period"), Ok(20));
    assert_eq!(settings.f64("start"), Ok(1.5));
    assert_eq!(settings.str("column"), Ok("close"));
}

#[test]
fn getters_name_the_setting_that_is_missing_or_of_another_type() {
    let settings = Settings::new().with("x", "text").with("y", 1_i64);
    let message = |error: SettingError| error.to_string();
    let cases = [
        (
            settings.int("period").map(drop),
            "the setting `period` is missing",
        ),
        (
            settings.bool("x").map(drop),
            "the setting `x` must be a bool",
        ),
        (
            settings.int("x").map(drop),
            "the setting `x` must be an integer",
        ),
        (
            settings.f64("y").map(drop),
            "the setting `y` must be an f64",
        ),
        (settings.str("y").map(drop), "the setting `y` must be a str"),
    ];
    for (result, expected) in cases {
        assert_eq!(result.map_err(message), Err(expected.into()));
    }
}

#[test]
fn a_setting_error_becomes_a_plugins_error_string() {
    fn period(settings: &Settings) -> Result<i64, String> {
        Ok(settings.int("period")?)
    }
    assert_eq!(
        period(&Settings::new()),
        Err("the setting `period` is missing".into())
    );
}

#[test]
fn len_counts_the_settings_set() {
    assert_eq!(
        (Settings::new().len(), Settings::new().is_empty()),
        (0, true),
        "none"
    );
    let two = sma().with("period", 30_i64);
    assert_eq!(
        (two.len(), two.is_empty()),
        (2, false),
        "a replaced value counts once"
    );
}

#[test]
fn with_replaces_a_value() {
    let settings = Settings::new().with("a", 1_i64).with("a", 2_i64);
    assert_eq!(settings.get("a"), Some(&Setting::Int(2)));
    assert_eq!(Settings::new().get("a"), None, "nothing is set at first");
}

#[test]
fn iter_gives_every_setting_by_name() {
    let settings = sma();
    let names: Vec<(&str, &Setting)> = settings.iter().collect();
    assert_eq!(
        names,
        vec![
            ("column", &Setting::Str(String::from("close"))),
            ("period", &Setting::Int(20)),
        ],
        "every setting, in byte order of the names"
    );
}

#[test]
fn line_styles_go_by_name() {
    for style in LineStyle::ALL {
        assert_eq!(LineStyle::from_name(style.name()), Some(style), "{style:?}");
    }
    assert_eq!(
        LineStyle::ALL.map(LineStyle::name),
        ["solid", "dashed", "dotted"],
        "the names"
    );
    assert_eq!(LineStyle::from_name("wavy"), None, "a name that isn't one");
}

#[test]
fn a_declared_schema_gives_every_fields_default() {
    const OPTIONS: &[StaticChoice] = &[StaticChoice {
        value: "simple",
        label: "Simple",
    }];
    const SCHEMA: StaticSettingsSchema = StaticSettingsSchema {
        groups: &[
            StaticGroup {
                label: "Inputs",
                fields: &[
                    StaticField::column("column", "Source", "close", &[ColumnType::F64]),
                    StaticField::int("period", "Period", 20, 1..=500, 1),
                    StaticField::choice("average", "Average", "simple", OPTIONS),
                ],
            },
            StaticGroup {
                label: "Style",
                fields: &[
                    StaticField::f64("base", "Base", 0.5, 0.0..=1.0, 0.1),
                    StaticField::bool("filled", "Filled", true),
                    StaticField::text("title", "Title", "SMA"),
                    StaticField::colour("color", "Colour", "#2962ff"),
                    StaticField::line_style("style", "Style", LineStyle::Dashed),
                ],
            },
        ],
    };
    let expected = Settings::new()
        .with("column", "close")
        .with("period", 20_i64)
        .with("average", "simple")
        .with("base", 0.5)
        .with("filled", true)
        .with("title", "SMA")
        .with("color", "#2962ff")
        .with("style", "dashed");
    assert_eq!(SCHEMA.defaults(), expected);
}
