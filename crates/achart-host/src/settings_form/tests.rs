use achart_abi::settings_schema::ToSchema;
use achart_abi::settings_schema::{
    Importance, LineStyle, Problem, StaticField, StaticGroup, StaticSettingsSchema, When,
};
use achart_abi::{Setting, Settings, SettingsCodec, SettingsSchema};
use achart_core::{ColumnSpec, ColumnType, NodeError, Schema};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::{FormEntry, SettingsForm, TargetState, View, check_settings, check_settings_for};
use crate::settings_stack::{Layer, Source, resolve, resolve_for};

const MA: StaticSettingsSchema = StaticSettingsSchema::new(&[
    StaticGroup::inputs(
        "Inputs",
        &[
            StaticField::column("column", "Source", "close", &[ColumnType::F64]),
            StaticField::int("period", "Period", 20, 1..=500, 1),
        ],
    ),
    StaticGroup::inputs(
        "Style",
        &[
            StaticField::line_style("line", "Line", LineStyle::Solid),
            StaticField::column("label", "Label", "symbol", &[]),
        ],
    ),
]);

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
                   the setting `line` must be `solid`, `dashed`, `dotted` or a dash token";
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

#[test]
fn a_forms_settings_are_its_one_layer() {
    let schema = ma();
    let settings = Settings::new().with("period", 7_i64).with("line", "wavy");
    let form = SettingsForm::new(&schema, &settings, None);
    let sources: Vec<(&str, Source, bool)> = entries(&form)
        .map(|entry| (entry.field.name.as_str(), entry.source, entry.own))
        .collect();
    assert_eq!(
        sources,
        [
            ("column", Source::Base, false),
            ("period", Source::Layer(0), true),
            ("line", Source::Base, true),
            ("label", Source::Base, false),
        ]
    );
    assert!(entries(&form).all(|entry| entry.overridden_by.is_none() && entry.applies));
    assert_eq!(form.target, TargetState::Editable);
}

fn entries<'f, 'a>(form: &'f SettingsForm<'a>) -> impl Iterator<Item = &'f FormEntry<'a>> {
    form.sections.iter().flat_map(|section| &section.entries)
}

fn entry<'f, 'a>(form: &'f SettingsForm<'a>, name: &str) -> &'f FormEntry<'a> {
    entries(form)
        .find(|entry| entry.field.name == name)
        .unwrap()
}

fn layer(name: &'static str, version: u32, values: &Settings) -> (&'static str, u32, Vec<u8>) {
    (name, version, values.encode().unwrap())
}

/// The form for layer `target` of `layers`, from the bottom, each a name, a settings version
/// and the values' bytes.
fn layer_form<'a>(
    schema: &'a SettingsSchema,
    layers: &[(&'static str, u32, Vec<u8>)],
    target: usize,
    view: View,
) -> SettingsForm<'a> {
    let layers: Vec<Layer<'_>> = layers
        .iter()
        .map(|(name, version, values)| Layer {
            name,
            version: *version,
            values,
        })
        .collect();
    SettingsForm::for_layer(schema, &resolve(schema, &layers), target, view, None)
}

fn stack() -> Vec<(&'static str, u32, Vec<u8>)> {
    vec![
        layer("Workspace", 1, &Settings::new().with("period", 21_i64)),
        layer("Chart", 1, &Settings::new().with("line", "dashed")),
        layer("Window", 1, &Settings::new().with("period", 9_i64)),
    ]
}

#[test]
fn a_layers_form_shows_the_resolved_values_and_their_layers() {
    let schema = ma();
    let form = layer_form(&schema, &stack(), 1, View::Full);
    let period = entry(&form, "period");
    assert_eq!(period.value, Setting::Int(9));
    assert_eq!(period.source, Source::Layer(2));
    assert!(!period.own, "the chart doesn't set the period");
    assert_eq!(period.overridden_by, Some(2), "the window overrides it");
    let line = entry(&form, "line");
    assert_eq!(line.value, Setting::Str("dashed".into()));
    assert_eq!(line.source, Source::Layer(1));
    assert!(line.own);
    assert_eq!(line.overridden_by, None);
    let column = entry(&form, "column");
    assert_eq!(column.source, Source::Base);
    assert_eq!(column.overridden_by, None);
    assert_eq!(column.problem, None, "an unset value isn't a problem");
    assert_eq!(form.target, TargetState::Editable);
}

#[test]
fn a_layer_below_the_winner_is_overridden_and_the_winner_isnt() {
    let schema = ma();
    let workspace = layer_form(&schema, &stack(), 0, View::Full);
    let period = entry(&workspace, "period");
    assert!(period.own);
    assert_eq!(period.overridden_by, Some(2));
    let window = layer_form(&schema, &stack(), 2, View::Full);
    let period = entry(&window, "period");
    assert!(period.own);
    assert_eq!(period.overridden_by, None);
}

#[test]
fn a_layers_form_shows_the_problem_of_its_own_value_and_its_unknown_names() {
    let schema = ma();
    let layers = vec![
        layer("Workspace", 1, &Settings::new().with("period", 21_i64)),
        layer(
            "Chart",
            1,
            &Settings::new().with("period", 0_i64).with("smooth", true),
        ),
    ];
    let form = layer_form(&schema, &layers, 1, View::Full);
    let period = entry(&form, "period");
    assert_eq!(period.value, Setting::Int(21), "the value that fits shows");
    assert!(period.own);
    assert_eq!(
        period.problem,
        Some(Problem::IntOutOfRange { min: 1, max: 500 })
    );
    assert_eq!(form.unknown, [String::from("smooth")]);
    let workspace = layer_form(&schema, &layers, 0, View::Full);
    assert!(workspace.unknown.is_empty());
    assert_eq!(entry(&workspace, "period").problem, None);
}

#[test]
fn a_form_for_a_newer_layer_warns_and_holds_no_values() {
    let schema = ma();
    let layers = vec![layer(
        "Chart",
        2,
        &Settings::new().with("period", 9_i64).with("smooth", true),
    )];
    let form = layer_form(&schema, &layers, 0, View::Full);
    assert_eq!(form.target, TargetState::Newer(2));
    assert!(form.unknown.is_empty());
    let period = entry(&form, "period");
    assert!(!period.own);
    assert_eq!(period.value, Setting::Int(20));
}

#[test]
fn a_form_for_an_unreadable_layer_cant_edit_it() {
    let schema = ma();
    let layers = vec![
        layer("Workspace", 1, &Settings::new().with("period", 21_i64)),
        ("Chart", 1, vec![0xc1]),
    ];
    let form = layer_form(&schema, &layers, 1, View::Full);
    assert_eq!(form.target, TargetState::Unreadable);
    assert!(entries(&form).all(|entry| !entry.own));
    assert_eq!(entry(&form, "period").value, Setting::Int(21));
    let workspace = layer_form(&schema, &layers, 0, View::Full);
    assert_eq!(workspace.target, TargetState::Editable);
}

#[test]
fn a_form_for_a_layer_past_the_stack_holds_no_values() {
    let schema = ma();
    let form = layer_form(&schema, &stack(), 3, View::Full);
    assert!(entries(&form).all(|entry| !entry.own && entry.overridden_by.is_none()));
    assert_eq!(form.target, TargetState::Editable);
}

#[test]
fn the_primary_view_shows_the_primary_fields() {
    let mut schema = ma();
    for field in schema.groups.iter_mut().flat_map(|group| &mut group.fields) {
        if field.name == "period" {
            field.importance = Importance::Primary;
        }
    }
    let form = layer_form(&schema, &stack(), 1, View::Primary);
    let layout: Vec<(&str, Vec<&str>)> = form
        .sections
        .iter()
        .map(|section| {
            let names = section
                .entries
                .iter()
                .map(|entry| entry.field.name.as_str())
                .collect();
            (section.label, names)
        })
        .collect();
    assert_eq!(layout, [("Inputs", vec!["period"])]);
    assert_eq!(
        layer_form(&schema, &stack(), 1, View::Full).sections.len(),
        2
    );
}

const BANDS: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
    "Style",
    &[
        StaticField::bool("bands", "Bands", false),
        StaticField::int("width", "Width", 2, 1..=10, 1),
        StaticField::int("offset", "Offset", 0, 0..=10, 1),
    ],
)]);

/// Bands whose `width` applies while `bands` is on, and whose `offset` applies always.
fn bands() -> SettingsSchema {
    let mut schema = BANDS.to_schema();
    for field in schema.groups.iter_mut().flat_map(|group| &mut group.fields) {
        if field.name == "width" {
            field.when = Some(When {
                field: "bands".into(),
                values: vec![Setting::Bool(true)],
            });
        }
    }
    schema
}

#[test]
fn an_entry_applies_while_its_when_holds() {
    let schema = bands();
    let applies = |form: &SettingsForm<'_>| -> Vec<bool> {
        entries(form).map(|entry| entry.applies).collect()
    };
    let off = layer_form(&schema, &[], 0, View::Full);
    assert_eq!(applies(&off), [true, false, true]);
    let on = vec![layer("Chart", 1, &Settings::new().with("bands", true))];
    assert_eq!(
        applies(&layer_form(&schema, &on, 0, View::Full)),
        [true, true, true]
    );
    let form = SettingsForm::new(&schema, &Settings::new(), None);
    assert_eq!(
        applies(&form),
        [true, false, true],
        "a missing setting has its default"
    );
    let form = SettingsForm::new(&schema, &Settings::new().with("bands", true), None);
    assert_eq!(applies(&form), [true, true, true]);
}

#[test]
fn check_settings_for_and_form_accept_tokens_for_matching_plugin() {
    const STYLED: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::style(
        "Style",
        &[
            StaticField::colour("colour", "Colour", "{color.line}"),
            StaticField::line_style_token("line", "Line", "{dash.series-1}"),
        ],
    )]);
    let schema = STYLED.to_schema();
    let own = schema
        .defaults()
        .with("colour", "{plugin/acme.ma/accent}")
        .with("line", "{plugin/acme.ma/dash}");
    let encoded = own.encode().unwrap();
    assert_eq!(
        check_settings_for(&schema, &encoded, Some("acme.ma")),
        Ok(own.clone()),
        "own plugin tokens fit"
    );
    assert!(
        check_settings_for(&schema, &encoded, Some("other.ma")).is_err(),
        "another plugin's tokens are refused"
    );
    assert!(
        check_settings(&schema, &encoded).is_err(),
        "plugin tokens without plugin id are refused"
    );
    let form = SettingsForm::new_for(&schema, &own, None, Some("acme.ma"));
    assert_eq!(form.plugin(), Some("acme.ma"), "form tracks plugin id");
    assert!(
        entries(&form).all(|entry| entry.problem.is_none()),
        "own plugin tokens have no form problem"
    );
    let layers = [Layer {
        name: "Chart",
        version: 1,
        values: &encoded,
    }];
    let resolved = resolve_for(&schema, &layers, Some("acme.ma"));
    assert_eq!(resolved.plugin(), Some("acme.ma"), "resolved tracks plugin");
    let layered = SettingsForm::for_layer(&schema, &resolved, 0, View::Full, None);
    assert_eq!(layered.plugin(), Some("acme.ma"), "for_layer tracks plugin");
    assert!(
        entries(&layered).all(|entry| entry.problem.is_none()),
        "layered form accepts own plugin tokens"
    );
}
