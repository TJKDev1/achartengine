use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::{
    GroupRole, Importance, LineStyle, OutOfRange, Setting, SettingError, Settings, Slider,
    StaticChoice, StaticField, StaticFieldKind, StaticGroup, StaticPreset, StaticRename,
    StaticSettingsSchema, StaticSlider, StaticStep, StaticTransform, StaticValue, StaticValuePair,
    StaticWhen,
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
    assert_eq!(
        SettingError::invalid("color", "a colour or a colour token").to_string(),
        "the setting `color` must be a colour or a colour token",
        "invalid setting value error"
    );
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
    const SCHEMA: StaticSettingsSchema = StaticSettingsSchema::new(&[
        StaticGroup::inputs(
            "Inputs",
            &[
                StaticField::column("column", "Source", "close", &[ColumnType::F64]),
                StaticField::int("period", "Period", 20, 1..=500, 1),
                StaticField::choice("average", "Average", "simple", OPTIONS),
            ],
        ),
        StaticGroup::style(
            "Style",
            &[
                StaticField::f64("base", "Base", 0.5, 0.0..=1.0, 0.1),
                StaticField::bool("filled", "Filled", true),
                StaticField::text("title", "Title", "SMA"),
                StaticField::colour("color", "Colour", "#2962ff"),
                StaticField::line_style("style", "Style", LineStyle::Dashed),
                StaticField::line_style_token("dash", "Dash", "{dash.series-2}"),
            ],
        ),
    ]);
    let expected = Settings::new()
        .with("column", "close")
        .with("period", 20_i64)
        .with("average", "simple")
        .with("base", 0.5)
        .with("filled", true)
        .with("title", "SMA")
        .with("color", "#2962ff")
        .with("style", "dashed")
        .with("dash", "{dash.series-2}");
    assert_eq!(SCHEMA.defaults(), expected);
}

#[test]
fn static_schema_builders_set_version_groups_presets_and_steps() {
    const PRESET_VALUES: &[(&str, StaticValue)] = &[("period", StaticValue::Int(7))];
    const PAIRS: &[StaticValuePair] = &[StaticValuePair::new(
        StaticValue::Bool(true),
        StaticValue::Str("bands"),
    )];
    const RENAMES: &[StaticRename] = &[StaticRename::new("len", "period")];
    const TRANSFORMS: &[StaticTransform] = &[
        StaticTransform::value_map("bands", PAIRS),
        StaticTransform::linear_map("width", 2.0, 0.5, OutOfRange::Clamp),
        StaticTransform::copy("slow", "period"),
    ];
    const STEPS: &[StaticStep] = &[StaticStep::to(2)
        .with_renames(RENAMES)
        .with_transforms(TRANSFORMS)
        .with_resets(&["title"])];
    const PRESETS: &[StaticPreset] = &[StaticPreset::new("fast", "Fast", PRESET_VALUES)];
    const FIELDS: &[StaticField] = &[StaticField::bool("bands", "Bands", false)];
    const GROUPS: &[StaticGroup] = &[
        StaticGroup::inputs("Inputs", FIELDS),
        StaticGroup::style("Style", FIELDS).with_role(GroupRole::Inputs),
    ];
    const SCHEMA: StaticSettingsSchema = StaticSettingsSchema::new(GROUPS)
        .with_version(2)
        .with_presets(PRESETS)
        .with_steps(STEPS);

    assert_eq!(SCHEMA.version, 2, "version");
    assert_eq!(SCHEMA.presets, PRESETS, "presets");
    assert_eq!(SCHEMA.steps, STEPS, "steps");
    assert_eq!(SCHEMA.groups[0].role, GroupRole::Inputs, "inputs group");
    assert_eq!(SCHEMA.groups[1].role, GroupRole::Inputs, "with_role");
    assert_eq!(
        StaticGroup::style("Style", FIELDS).role,
        GroupRole::Style,
        "style group"
    );
}

#[test]
fn static_field_builders_set_metadata_sliders_and_units() {
    const WHEN_VALUES: &[StaticValue] = &[StaticValue::Bool(true)];
    const PERIOD: StaticField = StaticField::int("period", "Period", 14, 1..=500, 1)
        .primary()
        .with_help("Bars")
        .with_unit("bars")
        .with_int_slider(2..=200);
    const WIDTH: StaticField = StaticField::f64("width", "Width", 1.0, 0.0..=10.0, 0.5)
        .primary()
        .secondary()
        .with_when("bands", WHEN_VALUES)
        .with_f64_slider(0.5..=5.0);
    const WEBHOOK: StaticField = StaticField::text("webhook", "Webhook", "").local();
    const NOTE: StaticField = StaticField::text("note", "Note", "").advanced().not_local();

    assert_eq!(PERIOD.importance, Importance::Primary, "primary");
    assert_eq!(PERIOD.help, "Bars", "help");
    assert_eq!(PERIOD.unit, "bars", "unit");
    assert_eq!(
        PERIOD.slider,
        Some(StaticSlider::Int(Slider { min: 2, max: 200 })),
        "int slider"
    );
    assert_eq!(WIDTH.importance, Importance::Secondary, "secondary");
    assert_eq!(
        WIDTH.when,
        Some(StaticWhen {
            field: "bands",
            values: WHEN_VALUES,
        }),
        "when"
    );
    assert_eq!(
        WIDTH.slider,
        Some(StaticSlider::F64(Slider { min: 0.5, max: 5.0 })),
        "f64 slider"
    );
    assert_eq!(WEBHOOK.local, Some(true), "local");
    assert_eq!(NOTE.local, Some(false), "not local");
    assert_eq!(NOTE.importance, Importance::Advanced, "advanced");
}

#[test]
fn static_value_converts_to_setting_and_kind_reports_str_fields() {
    assert_eq!(
        StaticValue::Bool(true).to_setting(),
        Setting::Bool(true),
        "bool"
    );
    assert_eq!(StaticValue::Int(5).to_setting(), Setting::Int(5), "int");
    assert_eq!(StaticValue::F64(1.5).to_setting(), Setting::F64(1.5), "f64");
    assert_eq!(
        StaticValue::Str("ok").to_setting(),
        Setting::Str("ok".into()),
        "str"
    );
    let non_str = [
        StaticFieldKind::Int {
            default: 0,
            min: 0,
            max: 1,
            step: 1,
        },
        StaticFieldKind::F64 {
            default: 0.0,
            min: 0.0,
            max: 1.0,
            step: 0.1,
        },
        StaticFieldKind::Bool { default: false },
    ];
    for kind in non_str {
        assert!(!kind.is_str(), "{kind:?} is not a str");
    }
    let str_kinds = [
        StaticFieldKind::Text { default: "" },
        StaticFieldKind::Choice {
            default: "a",
            options: &[],
        },
        StaticFieldKind::Colour { default: "#000000" },
        StaticFieldKind::LineStyle { default: "solid" },
        StaticFieldKind::Column {
            default: "close",
            types: &[],
        },
    ];
    for kind in str_kinds {
        assert!(kind.is_str(), "{kind:?} is a str");
    }
}
