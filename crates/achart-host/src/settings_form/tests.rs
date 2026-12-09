use achart_abi::settings_schema::{
    LineStyle, Problem, StaticField, StaticGroup, StaticSettingsSchema,
};
use achart_abi::{Setting, Settings, SettingsSchema};
use achart_core::{ColumnSpec, ColumnType, NodeError, Schema};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::{SettingsForm, check_settings};

const MA: StaticSettingsSchema = StaticSettingsSchema {
    groups: &[
        StaticGroup {
            label: "Inputs",
            fields: &[
                StaticField::column("column", "Source", "close", &[ColumnType::F64]),
                StaticField::int("period", "Period", 20, 1..=500, 1),
            ],
        },
        StaticGroup {
            label: "Style",
            fields: &[
                StaticField::line_style("line", "Line", LineStyle::Solid),
                StaticField::column("label", "Label", "symbol", &[]),
            ],
        },
    ],
};

fn ma() -> SettingsSchema {
    MA.to_schema()
}

/// Bars with a time key, two `f64` columns and a `str` column.
fn bars() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("time", ColumnType::Timestamp),
            ColumnSpec::new("close", ColumnType::F64),
            ColumnSpec::new("symbol", ColumnType::Str),
            ColumnSpec::new("high", ColumnType::F64),
        ],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

#[test]
fn check_settings_gives_back_settings_that_fit() {
    let settings = ma().defaults().with("period", 50_i64);
    assert_eq!(
        check_settings(&ma(), &settings.encode().unwrap()),
        Ok(settings)
    );
}

#[test]
fn check_settings_names_every_setting_that_doesnt_fit() {
    let settings = ma().defaults().with("period", 0_i64).with("line", "wavy");
    let message = "the setting `period` must be from 1 to 500; \
                   the setting `line` must be `solid`, `dashed` or `dotted`";
    assert_eq!(
        check_settings(&ma(), &settings.encode().unwrap()),
        Err(NodeError {
            message: message.into()
        })
    );
}

#[test]
fn check_settings_refuses_bytes_that_arent_settings() {
    assert_eq!(
        check_settings(&ma(), &[0x90]),
        Err(NodeError {
            message: "the settings don't decode: expected settings: a map at byte 0".into()
        })
    );
}

#[test]
fn a_form_has_a_section_per_group_and_an_entry_per_field() {
    let schema = ma();
    let settings = schema.defaults().with("period", 7_i64);
    let form = SettingsForm::new(&schema, &settings, None);
    let layout: Vec<(&str, Vec<(&str, Setting)>)> = form
        .sections
        .iter()
        .map(|section| {
            let entries = section
                .entries
                .iter()
                .map(|entry| (entry.field.name.as_str(), entry.value.clone()))
                .collect();
            (section.label, entries)
        })
        .collect();
    let text = |value: &str| Setting::Str(value.into());
    assert_eq!(
        layout,
        [
            (
                "Inputs",
                vec![("column", text("close")), ("period", Setting::Int(7))]
            ),
            (
                "Style",
                vec![("line", text("solid")), ("label", text("symbol"))]
            ),
        ]
    );
    assert!(form.unknown.is_empty(), "every setting has a field");
}

#[test]
fn a_form_shows_defaults_for_missing_settings_and_each_problem() {
    let schema = ma();
    let settings = Settings::new()
        .with("period", 0_i64)
        .with("zebra", true)
        .with("apple", 1_i64);
    let form = SettingsForm::new(&schema, &settings, None);
    let inputs = &form.sections[0].entries;
    assert_eq!(
        inputs[0].value,
        Setting::Str("close".into()),
        "a missing column shows its default"
    );
    assert_eq!(
        inputs[0].problem,
        Some(Problem::Missing),
        "and says it is missing"
    );
    assert_eq!(
        inputs[1].value,
        Setting::Int(0),
        "a set value shows as it is"
    );
    assert_eq!(
        inputs[1].problem,
        Some(Problem::IntOutOfRange { min: 1, max: 500 })
    );
    assert_eq!(form.unknown, [String::from("apple"), String::from("zebra")]);
}

#[test]
fn a_column_field_offers_the_inputs_columns_of_its_types() {
    let schema = ma();
    let input = bars();
    let form = SettingsForm::new(&schema, &schema.defaults(), Some(&input));
    let columns: Vec<(&str, &[&str])> = form
        .sections
        .iter()
        .flat_map(|section| &section.entries)
        .map(|entry| (entry.field.name.as_str(), entry.columns.as_slice()))
        .collect();
    assert_eq!(
        columns,
        [
            ("column", ["close", "high"].as_slice()),
            ("period", [].as_slice()),
            ("line", [].as_slice()),
            ("label", ["time", "close", "symbol", "high"].as_slice()),
        ]
    );
    let problems = form
        .sections
        .iter()
        .flat_map(|section| &section.entries)
        .filter(|entry| entry.problem.is_some())
        .count();
    assert_eq!(problems, 0, "the defaults fit");
}
