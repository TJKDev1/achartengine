use achart_core::ColumnType;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use rmp::encode;

use super::{MAX_FIELDS, MAX_LABEL, MAX_OPTIONS, MAX_PRESETS, MAX_STEPS, StyleGroups};
use crate::data::type_tag;
use crate::settings_schema::{
    Choice, Field, FieldKind, Group, GroupRole, Importance, OutOfRange, Preset, Rename,
    SettingsSchema, Slider, Step, Transform, ValuePair, When,
};
use crate::{DecodeError, Setting, Settings};

/// A moving average's schema that uses every part of the layout.
fn average() -> SettingsSchema {
    SettingsSchema {
        version: 3,
        groups: vec![average_inputs(), average_style()],
        presets: vec![Preset {
            name: "fast".into(),
            label: "Fast".into(),
            values: Settings::new().with("period", 7_i64).with("bands", true),
        }],
        steps: average_steps(),
    }
}

/// [`average`]'s input group: a primary period, a choice, a bool and a width while it is on.
fn average_inputs() -> Group {
    Group {
        label: "Inputs".into(),
        role: GroupRole::Inputs,
        fields: vec![
            Field {
                importance: Importance::Primary,
                help: "Bars in the average".into(),
                ..field("period", int(14, 1, i64::from(u32::MAX), 2, 200))
            },
            field("average", choice("simple", &["simple", "exponential"])),
            field("bands", FieldKind::Bool { default: false }),
            Field {
                when: Some(When {
                    field: "bands".into(),
                    values: vec![Setting::Bool(true)],
                }),
                ..field("width", f64_field(2.0, 0.0, f64::INFINITY, 0.5, 5.0))
            },
            field(
                "source",
                FieldKind::Column {
                    default: "close".into(),
                    types: vec![ColumnType::F64, ColumnType::I64],
                },
            ),
        ],
    }
}

/// [`average`]'s style group, with a local title while the average is exponential.
fn average_style() -> Group {
    Group {
        label: "Style".into(),
        role: GroupRole::Style,
        fields: vec![
            field(
                "colour",
                FieldKind::Colour {
                    default: "#ff8800".into(),
                },
            ),
            field(
                "line",
                FieldKind::LineStyle {
                    default: "dashed".into(),
                },
            ),
            Field {
                importance: Importance::Advanced,
                when: Some(When {
                    field: "average".into(),
                    values: vec![Setting::Str("exponential".into())],
                }),
                local: true,
                ..field(
                    "title",
                    FieldKind::Text {
                        default: "EMA".into(),
                    },
                )
            },
        ],
    }
}

/// [`average`]'s steps, from version 1 to 3, with every kind of change.
fn average_steps() -> Vec<Step> {
    vec![
        Step {
            to: 2,
            renames: vec![Rename {
                old: "length".into(),
                new: "period".into(),
            }],
            transforms: vec![Transform::ValueMap {
                field: "bands".into(),
                pairs: vec![
                    ValuePair {
                        old: Setting::Bool(true),
                        new: Setting::Str("bands".into()),
                    },
                    ValuePair {
                        old: Setting::Int(0),
                        new: Setting::F64(0.5),
                    },
                ],
            }],
            resets: Vec::new(),
        },
        Step {
            to: 3,
            renames: Vec::new(),
            transforms: vec![
                Transform::LinearMap {
                    field: "width".into(),
                    multiply: 100.0,
                    offset: -1.5,
                    out_of_range: OutOfRange::Clamp,
                },
                Transform::LinearMap {
                    field: "period".into(),
                    multiply: 2.0,
                    offset: 0.0,
                    out_of_range: OutOfRange::Reset,
                },
                Transform::Copy {
                    field: "slow".into(),
                    from: "period".into(),
                },
            ],
            resets: vec!["title".into()],
        },
    ]
}

/// A secondary field with no help, `when` or unit, which isn't local.
fn field(name: &str, kind: FieldKind) -> Field {
    Field {
        name: name.into(),
        label: format!("{name} label"),
        kind,
        importance: Importance::Secondary,
        help: String::new(),
        when: None,
        local: false,
        aliases: Vec::new(),
        keywords: Vec::new(),
    }
}

fn int(default: i64, min: i64, max: i64, slider_min: i64, slider_max: i64) -> FieldKind {
    FieldKind::Int {
        default,
        min,
        max,
        step: 1,
        slider: Some(Slider {
            min: slider_min,
            max: slider_max,
        }),
        unit: "bars".into(),
    }
}

fn f64_field(default: f64, min: f64, max: f64, slider_min: f64, slider_max: f64) -> FieldKind {
    FieldKind::F64 {
        default,
        min,
        max,
        step: 0.1,
        slider: Some(Slider {
            min: slider_min,
            max: slider_max,
        }),
        unit: "%".into(),
    }
}

fn choice(default: &str, values: &[&str]) -> FieldKind {
    FieldKind::Choice {
        default: default.into(),
        options: values
            .iter()
            .map(|value| Choice {
                value: (*value).into(),
                label: format!("{value} label"),
            })
            .collect(),
    }
}

/// A schema of one input group holding `fields`.
fn inputs(fields: Vec<Field>) -> SettingsSchema {
    SettingsSchema {
        groups: vec![Group {
            label: "Inputs".into(),
            role: GroupRole::Inputs,
            fields,
        }],
        ..SettingsSchema::default()
    }
}

/// `n` bool fields named `f0`, `f1` and so on.
fn bools(n: usize) -> Vec<Field> {
    (0..n)
        .map(|i| field(&format!("f{i}"), FieldKind::Bool { default: false }))
        .collect()
}

/// `schema` after `change`.
fn with(mut schema: SettingsSchema, change: impl FnOnce(&mut SettingsSchema)) -> SettingsSchema {
    change(&mut schema);
    schema
}

/// The field called `name`, to change it.
fn field_mut<'a>(schema: &'a mut SettingsSchema, name: &str) -> &'a mut Field {
    schema
        .groups
        .iter_mut()
        .flat_map(|group| &mut group.fields)
        .find(|field| field.name == name)
        .unwrap()
}

fn decode(bytes: &[u8]) -> Result<SettingsSchema, DecodeError> {
    SettingsSchema::decode(bytes, StyleGroups::Allowed)
}

#[track_caller]
fn assert_decodes(schema: &SettingsSchema) {
    assert_eq!(decode(&encode_schema(schema)).as_ref(), Ok(schema));
}

/// What the decoder expected where it refused `bytes`.
#[track_caller]
fn refusal(bytes: &[u8]) -> &'static str {
    match decode(bytes) {
        Err(DecodeError::Malformed { expected, .. }) => expected,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[track_caller]
fn refusal_of(schema: &SettingsSchema) -> &'static str {
    refusal(&encode_schema(schema))
}

#[test]
fn a_schema_decodes_to_what_was_encoded() {
    assert_decodes(&average());
}

#[test]
fn a_schema_may_be_empty_at_any_version_from_1() {
    let empty = SettingsSchema::default();
    assert_eq!(encode_schema(&empty), [0x94, 0x01, 0x90, 0x90, 0x90]);
    assert_decodes(&empty);
    assert_decodes(&SettingsSchema {
        version: u32::MAX,
        ..SettingsSchema::default()
    });
}

#[test]
fn a_settings_version_is_from_1_and_fits_a_u32() {
    const EXPECTED: &str = "a settings version: an integer from 1";
    assert_eq!(refusal(&[0x94, 0x00, 0x90, 0x90, 0x90]), EXPECTED, "0");
    let mut too_large = vec![0x94];
    encode::write_uint(&mut too_large, u64::from(u32::MAX) + 1).unwrap();
    too_large.extend([0x90, 0x90, 0x90]);
    assert_eq!(refusal(&too_large), EXPECTED, "u32::MAX + 1");
}

#[test]
fn a_panel_refuses_style_groups() {
    let bytes = encode_schema(&average());
    assert_eq!(
        SettingsSchema::decode(&bytes, StyleGroups::Refused),
        Err(DecodeError::Malformed {
            expected: "a panel's group: inputs, since a panel's looks come from its plugin tokens",
            at: style_role_at(&average()),
        })
    );
    let no_style = with(average(), |schema| {
        schema.groups.truncate(1);
    });
    assert_eq!(
        SettingsSchema::decode(&encode_schema(&no_style), StyleGroups::Refused),
        Ok(no_style)
    );
}

/// The offset of the style group's role in `schema`'s encoding, its second group's.
fn style_role_at(schema: &SettingsSchema) -> usize {
    let mut prefix = Vec::new();
    encode::write_array_len(&mut prefix, 4).unwrap();
    encode::write_uint(&mut prefix, schema.version.into()).unwrap();
    encode::write_array_len(&mut prefix, 2).unwrap();
    write_group(&mut prefix, &schema.groups[0]);
    encode::write_array_len(&mut prefix, 3).unwrap();
    encode::write_str(&mut prefix, &schema.groups[1].label).unwrap();
    prefix.len()
}

#[test]
fn roles_and_importances_have_their_tags() {
    let bytes = encode_schema(&average());
    let roles: Vec<GroupRole> = decode(&bytes)
        .unwrap()
        .groups
        .iter()
        .map(|group| group.role)
        .collect();
    assert_eq!(roles, [GroupRole::Inputs, GroupRole::Style]);
    for (tag, importance) in [
        (0, Importance::Primary),
        (1, Importance::Secondary),
        (2, Importance::Advanced),
    ] {
        let schema = inputs(vec![Field {
            importance,
            ..field("on", FieldKind::Bool { default: true })
        }]);
        let bytes = encode_schema(&schema);
        assert_eq!(bytes[bytes.len() - 6], tag, "{importance:?}'s tag");
        assert_eq!(decode(&bytes), Ok(schema), "{importance:?}");
    }
}

#[test]
fn an_unknown_role_or_importance_is_refused() {
    let schema = inputs(bools(1));
    let mut bytes = encode_schema(&schema);
    let importance = bytes.len() - 6;
    bytes[importance] = 3;
    assert_eq!(
        refusal(&bytes),
        "a field's importance: 0 for primary, 1 for secondary or 2 for advanced"
    );
    let mut bytes = encode_schema(&schema);
    let role = bytes.iter().position(|&byte| byte == 0x00).unwrap();
    bytes[role] = 2;
    assert_eq!(
        refusal(&bytes),
        "a group's role: 0 for inputs or 1 for style"
    );
}

#[test]
fn a_field_has_7_values_and_a_number_has_7() {
    let mut bytes = encode_schema(&inputs(bools(1)));
    let field = bytes.iter().position(|&byte| byte == 0x97).unwrap();
    bytes[field] = 0x93;
    assert_eq!(
        refusal(&bytes),
        "a field: an array of 7, or of 9 with aliases and keywords"
    );
    bytes[field] = 0x98;
    assert_eq!(
        refusal(&bytes),
        "a field: an array of 7, or of 9 with aliases and keywords",
        "8 values"
    );

    // ABI 10's integer, with no slider or unit.
    let mut abi_10 = vec![0x94, 0x01, 0x91, 0x93, 0xa1, b'G', 0x00, 0x91, 0x97];
    abi_10.extend([0xa1, b'n', 0xa1, b'N', 0x95, 0x00, 0x01, 0x00, 0x02, 0x01]);
    abi_10.extend([0x01, 0xa0, 0xc0, 0xc2, 0x90, 0x90]);
    assert_eq!(
        refusal(&abi_10),
        "a field's kind: tag 0 to 7, with its fields",
        "an integer"
    );

    // ABI 10's f64, with no slider or unit.
    let mut abi_10 = vec![0x94, 0x01, 0x91, 0x93, 0xa1, b'G', 0x00, 0x91, 0x97];
    abi_10.extend([0xa1, b'x', 0xa1, b'X', 0x95, 0x01]);
    for value in [1.0, 0.0, 2.0, 1.0_f64] {
        encode::write_f64(&mut abi_10, value).unwrap();
    }
    abi_10.extend([0x01, 0xa0, 0xc0, 0xc2, 0x90, 0x90]);
    assert_eq!(
        refusal(&abi_10),
        "a field's kind: tag 0 to 7, with its fields",
        "an f64"
    );
}

#[test]
fn a_fields_search_terms_round_trip_up_to_their_caps() {
    let max = |byte: char, count: usize| -> Vec<String> {
        (0..count)
            .map(|i| format!("{i}{}", String::from(byte).repeat(31)))
            .collect()
    };
    let schema = with(inputs(bools(2)), |schema| {
        let field = field_mut(schema, "f0");
        field.aliases = max('a', 4);
        field.keywords = max('k', 8);
    });
    assert_decodes(&schema);
    let only_keywords = with(inputs(bools(1)), |schema| {
        field_mut(schema, "f0").keywords = vec!["period".into()];
    });
    assert_decodes(&only_keywords);
}

#[test]
fn a_field_of_9_needs_a_term() {
    let mut bytes = encode_schema(&inputs(bools(1)));
    let field = bytes.iter().position(|&byte| byte == 0x97).unwrap();
    bytes[field] = 0x99;
    // The empty lists go before the schema's empty presets and steps.
    let end = bytes.len() - 2;
    bytes.splice(end..end, [0x90, 0x90]);
    assert_eq!(
        refusal(&bytes),
        "a field of 9: at least one alias or keyword"
    );
}

#[test]
fn a_field_over_a_term_cap_is_refused() {
    let terms = |term: &str, count: usize| vec![String::from(term); count];
    let alias = "a field's alias: a str of 1 to 32 bytes";
    let keyword = "a field's keyword: a str of 1 to 32 bytes";
    let cases = [
        (
            "5 aliases",
            terms("a", 5),
            Vec::new(),
            "a field's aliases: an array of at most 4",
        ),
        (
            "9 keywords",
            Vec::new(),
            terms("k", 9),
            "a field's keywords: an array of at most 8",
        ),
        (
            "a 33-byte alias",
            terms(&"a".repeat(33), 1),
            Vec::new(),
            alias,
        ),
        ("an empty alias", terms("", 1), Vec::new(), alias),
        (
            "a 33-byte keyword",
            Vec::new(),
            terms(&"k".repeat(33), 1),
            keyword,
        ),
        ("an empty keyword", Vec::new(), terms("", 1), keyword),
    ];
    for (case, aliases, keywords, expected) in cases {
        let schema = with(inputs(bools(1)), |schema| {
            let field = field_mut(schema, "f0");
            field.aliases = aliases;
            field.keywords = keywords;
        });
        assert_eq!(refusal_of(&schema), expected, "{case}");
    }
}

#[test]
fn trailing_bytes_are_refused() {
    let mut bytes = encode_schema(&average());
    let end = bytes.len();
    bytes.push(0xc0);
    assert_eq!(decode(&bytes), Err(DecodeError::TrailingBytes { at: end }));
}

#[test]
fn groups_and_fields_follow_their_rules() {
    let twice = inputs(vec![
        field("on", FieldKind::Bool { default: true }),
        field("on", FieldKind::Bool { default: false }),
    ]);
    assert_eq!(
        refusal_of(&twice),
        "a field: one whose name no other field has"
    );
    let twice_across_groups = with(average(), |schema| {
        let title = field_mut(schema, "title");
        title.name = "period".into();
        title.when = None;
    });
    assert_eq!(
        refusal_of(&twice_across_groups),
        "a field: one whose name no other field has"
    );
    let outside = inputs(vec![field("n", int(20, 1, 10, 2, 5))]);
    assert_eq!(
        refusal_of(&outside),
        "an integer field: min <= default <= max, and a step of at least 1"
    );
    let unlabelled = with(average(), |schema| schema.groups[0].label.clear());
    assert_eq!(
        refusal_of(&unlabelled),
        "a group's label: a str of 1 to 256 bytes"
    );
    let empty_group = with(average(), |schema| schema.groups[1].fields.clear());
    assert_eq!(
        refusal_of(&empty_group),
        "a group's fields: an array of at least one"
    );
}

#[test]
fn steps_lead_to_consecutive_versions_ending_at_the_schemas() {
    const NOT_NEXT: &str = "a step: one to the version after the step before it";
    const NOT_LAST: &str = "the last step: one to the schema's version";
    const TOO_LOW: &str = "a step's version: an integer from 2";
    for (version, tos) in [(1, &[][..]), (9, &[]), (2, &[2]), (5, &[3, 4, 5])] {
        assert_decodes(&steps(version, tos));
    }
    for (version, tos, expected) in [
        (5, &[3, 5][..], NOT_NEXT),
        (5, &[4, 3], NOT_NEXT),
        (3, &[2, 2, 3], NOT_NEXT),
        (5, &[3, 4], NOT_LAST),
        (4, &[3, 4, 5], NOT_LAST),
        (1, &[2], NOT_LAST),
        (1, &[1], TOO_LOW),
        (2, &[1, 2], TOO_LOW),
        (2, &[0], TOO_LOW),
    ] {
        assert_eq!(
            refusal_of(&steps(version, tos)),
            expected,
            "version {version}, steps to {tos:?}"
        );
    }
}

#[test]
fn a_step_error_points_at_the_step_at_fault() {
    // Each step is [to, [], [], []]: 5 bytes, after the 5 of the schema up to its steps.
    let step_at = |index: usize| 5 + 5 * index;
    assert_eq!(
        decode(&encode_schema(&steps(6, &[2, 3, 5, 6]))),
        Err(DecodeError::Malformed {
            expected: "a step: one to the version after the step before it",
            at: step_at(2),
        })
    );
    assert_eq!(
        decode(&encode_schema(&steps(6, &[2, 3, 4]))),
        Err(DecodeError::Malformed {
            expected: "the last step: one to the schema's version",
            at: step_at(2),
        })
    );
}

/// A schema at `version` with no fields and a step to each of `tos`.
fn steps(version: u32, tos: &[u32]) -> SettingsSchema {
    SettingsSchema {
        version,
        steps: tos.iter().map(|&to| step(to)).collect(),
        ..SettingsSchema::default()
    }
}

/// A step to `to` that changes nothing.
fn step(to: u32) -> Step {
    Step {
        to,
        renames: Vec::new(),
        transforms: Vec::new(),
        resets: Vec::new(),
    }
}

#[test]
fn a_when_names_an_earlier_bool_or_choice_field() {
    const EXPECTED: &str = "a `when`'s field: a bool or choice field earlier in the schema";
    let depends_on = |name: &str, values: Vec<Setting>| {
        with(average(), |schema| {
            field_mut(schema, "width").when = Some(When {
                field: name.into(),
                values,
            });
        })
    };
    assert_decodes(&depends_on("average", vec![Setting::Str("simple".into())]));
    assert_decodes(&depends_on("bands", vec![Setting::Bool(false)]));
    assert_eq!(
        refusal_of(&depends_on("period", vec![Setting::Int(1)])),
        EXPECTED,
        "an integer"
    );
    assert_eq!(
        refusal_of(&depends_on("source", vec![Setting::Str("close".into())])),
        EXPECTED,
        "a column"
    );
    assert_eq!(
        refusal_of(&depends_on("title", vec![Setting::Str("EMA".into())])),
        EXPECTED,
        "a later field"
    );
    assert_eq!(
        refusal_of(&depends_on("width", vec![Setting::F64(1.0)])),
        EXPECTED,
        "itself"
    );
    assert_eq!(
        refusal_of(&depends_on("missing", vec![Setting::Bool(true)])),
        EXPECTED,
        "a field that doesn't exist"
    );
}

#[test]
fn a_when_lists_values_its_field_can_hold() {
    const EXPECTED: &str = "a `when`'s value: one its field can hold, listed once";
    let depends_on = |name: &str, values: Vec<Setting>| {
        with(average(), |schema| {
            field_mut(schema, "width").when = Some(When {
                field: name.into(),
                values,
            });
        })
    };
    assert_eq!(
        refusal_of(&depends_on(
            "average",
            vec![Setting::Str("weighted".into())]
        )),
        EXPECTED,
        "not an option"
    );
    assert_eq!(
        refusal_of(&depends_on("bands", vec![Setting::Int(1)])),
        EXPECTED,
        "not a bool"
    );
    assert_eq!(
        refusal_of(&depends_on(
            "bands",
            vec![Setting::Bool(true), Setting::Bool(true)]
        )),
        EXPECTED,
        "listed twice"
    );
    assert_eq!(
        refusal_of(&depends_on("bands", Vec::new())),
        format!("a `when`'s values: an array of 1 to {MAX_OPTIONS}")
    );
}

#[test]
fn a_when_error_points_at_the_value() {
    let mut fields = bools(2);
    fields[1].when = Some(When {
        field: "f0".into(),
        values: vec![Setting::Int(1)],
    });
    let bytes = encode_schema(&inputs(fields));
    // The value is 1 byte, before the field's `local` and the empty presets and steps.
    assert_eq!(
        decode(&bytes),
        Err(DecodeError::Malformed {
            expected: "a `when`'s value: one its field can hold, listed once",
            at: bytes.len() - 4,
        })
    );
}

#[test]
fn a_slider_lies_inside_its_limits() {
    const INT: &str =
        "an integer's slider: nil, or [min, max] inside its limits with min below max";
    const F64: &str =
        "an f64's slider: nil, or finite [min, max] inside its limits with min below max";
    let ints = |min: i64, max: i64| inputs(vec![field("n", int(5, 1, 10, min, max))]);
    assert_decodes(&ints(1, 10));
    assert_decodes(&ints(9, 10));
    for (min, max) in [(0, 10), (1, 11), (5, 5), (6, 5)] {
        assert_eq!(refusal_of(&ints(min, max)), INT, "{min} to {max}");
    }
    let f64s = |min: f64, max: f64| inputs(vec![field("x", f64_field(0.5, 0.0, 1.0, min, max))]);
    assert_decodes(&f64s(0.0, 1.0));
    for (min, max) in [
        (-0.1, 1.0),
        (0.0, 1.1),
        (0.5, 0.5),
        (f64::NAN, 1.0),
        (0.0, f64::NAN),
    ] {
        assert_eq!(refusal_of(&f64s(min, max)), F64, "{min} to {max}");
    }
    let open = |min: f64, max: f64| {
        inputs(vec![field(
            "x",
            f64_field(0.0, f64::NEG_INFINITY, f64::INFINITY, min, max),
        )])
    };
    assert_decodes(&open(-1e300, 1e300));
    assert_eq!(refusal_of(&open(f64::NEG_INFINITY, 1.0)), F64, "-inf");
    assert_eq!(refusal_of(&open(0.0, f64::INFINITY)), F64, "inf");
}

#[test]
fn a_number_may_have_no_slider() {
    let schema = inputs(vec![
        field(
            "n",
            FieldKind::Int {
                default: 1,
                min: 0,
                max: 2,
                step: 1,
                slider: None,
                unit: String::new(),
            },
        ),
        field(
            "x",
            FieldKind::F64 {
                default: 1.0,
                min: 0.0,
                max: 2.0,
                step: 1.0,
                slider: None,
                unit: String::new(),
            },
        ),
    ]);
    assert_decodes(&schema);
}

#[test]
fn a_preset_sets_input_fields_with_values_that_fit() {
    const EXPECTED: &str = "a preset's value: one that fits an input field, set once";
    let preset = |values: Settings| with(average(), |schema| schema.presets[0].values = values);
    assert_decodes(&preset(Settings::new()));
    assert_decodes(&preset(Settings::new().with("average", "exponential")));
    for (case, values) in [
        ("a style field", Settings::new().with("colour", "#000000")),
        (
            "a field that doesn't exist",
            Settings::new().with("slow", 3_i64),
        ),
        ("outside the limits", Settings::new().with("period", 0_i64)),
        ("the wrong type", Settings::new().with("bands", "yes")),
        ("not an option", Settings::new().with("average", "weighted")),
    ] {
        assert_eq!(refusal_of(&preset(values)), EXPECTED, "{case}");
    }
}

#[test]
fn a_preset_sets_each_field_once() {
    let mut bytes = Vec::new();
    write_header(&mut bytes, &inputs(bools(1)));
    encode::write_array_len(&mut bytes, 1).unwrap();
    encode::write_array_len(&mut bytes, 3).unwrap();
    encode::write_str(&mut bytes, "twice").unwrap();
    encode::write_str(&mut bytes, "Twice").unwrap();
    encode::write_map_len(&mut bytes, 2).unwrap();
    for value in [true, false] {
        encode::write_str(&mut bytes, "f0").unwrap();
        encode::write_bool(&mut bytes, value).unwrap();
    }
    encode::write_array_len(&mut bytes, 0).unwrap();
    assert_eq!(
        refusal(&bytes),
        "a preset's value: one that fits an input field, set once"
    );
}

#[test]
fn presets_have_names_and_labels() {
    let renamed = |name: &str| with(average(), |schema| schema.presets[0].name = name.into());
    assert_eq!(
        refusal_of(&renamed("Fast")),
        "a preset's name: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'"
    );
    let unlabelled = with(average(), |schema| schema.presets[0].label.clear());
    assert_eq!(
        refusal_of(&unlabelled),
        "a preset's label: a str of 1 to 256 bytes"
    );
    let twice = with(average(), |schema| {
        let mut again = schema.presets[0].clone();
        again.label = "Again".into();
        schema.presets.push(again);
    });
    assert_eq!(
        refusal_of(&twice),
        "a preset: one whose name no other preset has"
    );
}

#[test]
fn a_duplicate_preset_error_points_at_the_second_preset() {
    let once = with(average(), |schema| {
        schema.version = 1;
        schema.steps.clear();
    });
    let twice = with(once.clone(), |schema| {
        let again = schema.presets[0].clone();
        schema.presets.push(again);
    });
    // The second preset starts where the steps start with one preset: before the last byte.
    assert_eq!(
        decode(&encode_schema(&twice)),
        Err(DecodeError::Malformed {
            expected: "a preset: one whose name no other preset has",
            at: encode_schema(&once).len() - 1,
        })
    );
}

#[test]
fn transforms_keep_their_rules() {
    let transform = |transform: Transform| {
        with(average(), |schema| {
            schema.steps[1].transforms = vec![transform];
        })
    };
    for (case, multiply, offset) in [
        ("inf multiply", f64::INFINITY, 0.0),
        ("NaN multiply", f64::NAN, 0.0),
        ("inf offset", 1.0, f64::NEG_INFINITY),
        ("NaN offset", 1.0, f64::NAN),
    ] {
        let linear = transform(Transform::LinearMap {
            field: "width".into(),
            multiply,
            offset,
            out_of_range: OutOfRange::Clamp,
        });
        assert_eq!(
            refusal_of(&linear),
            "a linear map: a finite multiply and offset",
            "{case}"
        );
    }
    let same_old = |old: Setting| {
        transform(Transform::ValueMap {
            field: "bands".into(),
            pairs: vec![
                ValuePair {
                    old: old.clone(),
                    new: Setting::Bool(true),
                },
                ValuePair {
                    old,
                    new: Setting::Bool(false),
                },
            ],
        })
    };
    for old in [Setting::Int(1), Setting::F64(f64::NAN), Setting::F64(0.0)] {
        assert_eq!(
            refusal_of(&same_old(old.clone())),
            "a value map's pair: [old, new], with an old value used once",
            "{old:?} twice"
        );
    }
    let bad_name = transform(Transform::Copy {
        field: "slow".into(),
        from: "Period".into(),
    });
    assert_eq!(
        refusal_of(&bad_name),
        "a setting's name: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'"
    );
}

#[test]
fn a_value_map_cant_list_zero_and_negative_zero() {
    let olds = |first: f64, second: f64| {
        with(average(), |schema| {
            schema.steps[0].transforms = vec![Transform::ValueMap {
                field: "width".into(),
                pairs: vec![
                    ValuePair {
                        old: Setting::F64(first),
                        new: Setting::F64(1.0),
                    },
                    ValuePair {
                        old: Setting::F64(second),
                        new: Setting::F64(2.0),
                    },
                ],
            }];
        })
    };
    assert_decodes(&olds(0.0, 1.0));
    for (first, second) in [(0.0, -0.0), (-0.0, 0.0)] {
        assert_eq!(
            refusal_of(&olds(first, second)),
            "a value map's pair: [old, new], with an old value used once",
            "{first:?} and {second:?}"
        );
    }
}

#[test]
fn a_pair_matches_the_values_the_decoder_counts_as_its_old() {
    let pair = |old: Setting| ValuePair {
        old,
        new: Setting::Bool(true),
    };
    let other_nan = f64::from_bits(f64::NAN.to_bits() ^ 1);
    assert!(other_nan.is_nan());
    for (old, value, matches) in [
        (Setting::F64(0.0), Setting::F64(-0.0), true),
        (Setting::F64(-0.0), Setting::F64(0.0), true),
        (Setting::F64(f64::NAN), Setting::F64(other_nan), true),
        (Setting::F64(1.5), Setting::F64(1.5), true),
        (Setting::F64(1.5), Setting::F64(2.5), false),
        (Setting::F64(f64::NAN), Setting::F64(0.0), false),
        (Setting::F64(0.0), Setting::Int(0), false),
        (Setting::Int(3), Setting::Int(3), true),
        (Setting::Str("a".into()), Setting::Str("b".into()), false),
    ] {
        assert_eq!(
            pair(old.clone()).matches(&value),
            matches,
            "{old:?} against {value:?}"
        );
    }
}

#[test]
fn an_unknown_transform_is_refused() {
    let schema = with(average(), |schema| {
        schema.steps[1].transforms = vec![Transform::Copy {
            field: "a".into(),
            from: "b".into(),
        }];
    });
    let mut bytes = encode_schema(&schema);
    let copy = [0x93, 0x02, 0xa1, b'a', 0xa1, b'b'];
    let tag = 1 + bytes
        .windows(copy.len())
        .position(|window| window == copy)
        .unwrap();
    for (case, wrong) in [("a linear map's tag", 0x01), ("tag 3", 0x03)] {
        bytes[tag] = wrong;
        assert_eq!(
            refusal(&bytes),
            "a transform: tag 0 to 2, with its fields",
            "{case} with a copy's fields"
        );
    }
}

#[test]
fn names_in_a_step_follow_the_id_rule() {
    const EXPECTED: &str = "a setting's name: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'";
    let renamed = with(average(), |schema| {
        schema.steps[0].renames[0].new = String::new();
    });
    assert_eq!(refusal_of(&renamed), EXPECTED, "a rename");
    let reset = with(average(), |schema| schema.steps[1].resets[0] = "A".into());
    assert_eq!(refusal_of(&reset), EXPECTED, "a reset");
}

#[test]
fn a_schema_holds_up_to_max_fields() {
    let max = encode_schema(&inputs(bools(MAX_FIELDS)));
    assert_decodes(&inputs(bools(MAX_FIELDS)));
    // The field past the limit starts where the presets start at the limit. Both field counts
    // take a 3-byte array header.
    assert_eq!(
        decode(&encode_schema(&inputs(bools(MAX_FIELDS + 1)))),
        Err(DecodeError::Malformed {
            expected: "a settings schema: at most 256 fields",
            at: max.len() - 2,
        })
    );
    assert_eq!(
        refusal_of(&inputs(bools(MAX_FIELDS + 1))),
        format!("a settings schema: at most {MAX_FIELDS} fields")
    );
    let split = |first: usize, second: usize| {
        let mut fields = bools(first + second);
        let rest = fields.split_off(first);
        let group = |fields| Group {
            label: "G".into(),
            role: GroupRole::Inputs,
            fields,
        };
        SettingsSchema {
            groups: vec![group(fields), group(rest)],
            ..SettingsSchema::default()
        }
    };
    assert_decodes(&split(200, MAX_FIELDS - 200));
    assert_eq!(
        refusal_of(&split(200, MAX_FIELDS - 199)),
        format!("a settings schema: at most {MAX_FIELDS} fields"),
        "across groups"
    );
}

#[test]
fn a_choice_holds_up_to_max_options() {
    let options = |n: usize| {
        let values: Vec<String> = (0..n).map(|i| format!("o{i}")).collect();
        let values: Vec<&str> = values.iter().map(String::as_str).collect();
        inputs(vec![field("c", choice("o0", &values))])
    };
    assert_decodes(&options(MAX_OPTIONS));
    assert_eq!(
        refusal_of(&options(MAX_OPTIONS + 1)),
        format!("a choice's options: an array of at most {MAX_OPTIONS}")
    );
}

#[test]
fn a_when_lists_up_to_max_options() {
    let names: Vec<String> = (0..MAX_OPTIONS).map(|i| format!("o{i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let listing = |n: usize| {
        let values = (0..n)
            .map(|i| Setting::Str(format!("o{}", i % MAX_OPTIONS)))
            .collect();
        inputs(vec![
            field("c", choice("o0", &names)),
            Field {
                when: Some(When {
                    field: "c".into(),
                    values,
                }),
                ..field("b", FieldKind::Bool { default: true })
            },
        ])
    };
    assert_decodes(&listing(MAX_OPTIONS));
    assert_eq!(
        refusal_of(&listing(MAX_OPTIONS + 1)),
        format!("a `when`'s values: an array of 1 to {MAX_OPTIONS}")
    );
}

#[test]
fn a_value_map_holds_up_to_max_options() {
    let pairs = |n: usize| {
        let pairs = (0..n)
            .map(|i| ValuePair {
                old: Setting::Int(i64::try_from(i).unwrap()),
                new: Setting::Bool(true),
            })
            .collect();
        with(average(), |schema| {
            schema.steps[0].transforms = vec![Transform::ValueMap {
                field: "bands".into(),
                pairs,
            }];
        })
    };
    assert_decodes(&pairs(MAX_OPTIONS));
    assert_eq!(
        refusal_of(&pairs(MAX_OPTIONS + 1)),
        format!("a value map's pairs: an array of at most {MAX_OPTIONS}")
    );
}

#[test]
fn a_schema_holds_up_to_max_presets() {
    let presets = |n: usize| SettingsSchema {
        presets: (0..n)
            .map(|i| Preset {
                name: format!("p{i}"),
                label: "P".into(),
                values: Settings::new(),
            })
            .collect(),
        ..SettingsSchema::default()
    };
    assert_decodes(&presets(MAX_PRESETS));
    assert_eq!(
        refusal_of(&presets(MAX_PRESETS + 1)),
        format!("a schema's presets: an array of at most {MAX_PRESETS}")
    );
}

#[test]
fn a_preset_holds_up_to_max_fields_values() {
    let preset = |n: usize| {
        let values = (0..n).fold(Settings::new(), |values, i| {
            values.with(format!("f{i}"), true)
        });
        SettingsSchema {
            presets: vec![Preset {
                name: "all".into(),
                label: "All".into(),
                values,
            }],
            ..inputs(bools(MAX_FIELDS))
        }
    };
    assert_decodes(&preset(MAX_FIELDS));
    assert_eq!(
        refusal_of(&preset(MAX_FIELDS + 1)),
        format!("a preset's values: a map of at most {MAX_FIELDS}")
    );
}

#[test]
fn a_schema_holds_up_to_max_steps() {
    let steps = |n: u32| SettingsSchema {
        version: n + 1,
        steps: (2..=n + 1).map(step).collect(),
        ..SettingsSchema::default()
    };
    let max = u32::try_from(MAX_STEPS).unwrap();
    assert_decodes(&steps(max));
    assert_eq!(
        refusal_of(&steps(max + 1)),
        format!("a schema's steps: an array of at most {MAX_STEPS}")
    );
}

#[test]
fn a_step_holds_up_to_max_fields_of_each_change() {
    let copy = Transform::Copy {
        field: "a".into(),
        from: "b".into(),
    };
    let changes = |renames: usize, transforms: usize, resets: usize| SettingsSchema {
        version: 2,
        steps: vec![Step {
            to: 2,
            renames: (0..renames)
                .map(|index| Rename {
                    old: format!("a{index}"),
                    new: format!("b{index}"),
                })
                .collect(),
            transforms: vec![copy.clone(); transforms],
            resets: vec![String::from("a"); resets],
        }],
        ..SettingsSchema::default()
    };
    assert_decodes(&changes(MAX_FIELDS, MAX_FIELDS, MAX_FIELDS));
    for (renames, transforms, resets, expected) in [
        (
            MAX_FIELDS + 1,
            0,
            0,
            format!("a step's renames: an array of at most {MAX_FIELDS}"),
        ),
        (
            0,
            MAX_FIELDS + 1,
            0,
            format!("a step's transforms: an array of at most {MAX_FIELDS}"),
        ),
        (
            0,
            0,
            MAX_FIELDS + 1,
            format!("a step's resets: an array of at most {MAX_FIELDS}"),
        ),
    ] {
        assert_eq!(refusal_of(&changes(renames, transforms, resets)), expected);
    }
}

#[test]
fn a_column_lists_each_type_once() {
    const EXPECTED: &str = "a column's types: an array of at most 5, each type once";
    let column = |types: Vec<ColumnType>| {
        inputs(vec![field(
            "source",
            FieldKind::Column {
                default: "close".into(),
                types,
            },
        )])
    };
    let every = vec![
        ColumnType::F64,
        ColumnType::I64,
        ColumnType::Timestamp,
        ColumnType::Str,
        ColumnType::Bool,
    ];
    assert_decodes(&column(every.clone()));
    assert_decodes(&column(Vec::new()));
    let mut six = every;
    six.push(ColumnType::F64);
    assert_eq!(refusal_of(&column(six)), EXPECTED, "one past every type");
    let twice = column(vec![ColumnType::I64, ColumnType::I64]);
    assert_eq!(refusal_of(&twice), EXPECTED, "a type twice");
}

#[test]
fn the_fuzz_seeds_decode() {
    let seeds: [(&str, &[u8]); 3] = [
        (
            "average",
            include_bytes!("../../../../../fuzz/corpus/settings_schema/average"),
        ),
        (
            "empty",
            include_bytes!("../../../../../fuzz/corpus/settings_schema/empty"),
        ),
        (
            "sdk",
            include_bytes!("../../../../../fuzz/corpus/settings_schema/sdk"),
        ),
    ];
    for (name, bytes) in seeds {
        let schema = decode(bytes).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(schema, decode(&encode_schema(&schema)).unwrap(), "{name}");
    }
}

// A runtime encoder of the whole layout for these tests (`achart-abi` provides only the `const`
// encoder for `StaticSettingsSchema`).

fn encode_schema(schema: &SettingsSchema) -> Vec<u8> {
    let mut bytes = Vec::new();
    write_header(&mut bytes, schema);
    encode::write_array_len(&mut bytes, len(&schema.presets)).unwrap();
    for preset in &schema.presets {
        encode::write_array_len(&mut bytes, 3).unwrap();
        encode::write_str(&mut bytes, &preset.name).unwrap();
        encode::write_str(&mut bytes, &preset.label).unwrap();
        let values: Vec<(&str, &Setting)> = preset.values.iter().collect();
        encode::write_map_len(&mut bytes, len(&values)).unwrap();
        for (name, value) in values {
            encode::write_str(&mut bytes, name).unwrap();
            write_value(&mut bytes, value);
        }
    }
    encode::write_array_len(&mut bytes, len(&schema.steps)).unwrap();
    for step in &schema.steps {
        write_step(&mut bytes, step);
    }
    bytes
}

/// The schema's array, its version and its groups, up to its presets.
fn write_header(bytes: &mut Vec<u8>, schema: &SettingsSchema) {
    encode::write_array_len(bytes, 4).unwrap();
    encode::write_uint(bytes, schema.version.into()).unwrap();
    encode::write_array_len(bytes, len(&schema.groups)).unwrap();
    for group in &schema.groups {
        write_group(bytes, group);
    }
}

fn write_group(bytes: &mut Vec<u8>, group: &Group) {
    encode::write_array_len(bytes, 3).unwrap();
    encode::write_str(bytes, &group.label).unwrap();
    let role = match group.role {
        GroupRole::Inputs => 0,
        GroupRole::Style => 1,
    };
    encode::write_uint(bytes, role).unwrap();
    encode::write_array_len(bytes, len(&group.fields)).unwrap();
    for field in &group.fields {
        let has_terms = !field.aliases.is_empty() || !field.keywords.is_empty();
        encode::write_array_len(bytes, if has_terms { 9 } else { 7 }).unwrap();
        encode::write_str(bytes, &field.name).unwrap();
        encode::write_str(bytes, &field.label).unwrap();
        write_kind(bytes, &field.kind);
        let importance = match field.importance {
            Importance::Primary => 0,
            Importance::Secondary => 1,
            Importance::Advanced => 2,
        };
        encode::write_uint(bytes, importance).unwrap();
        encode::write_str(bytes, &field.help).unwrap();
        match &field.when {
            None => encode::write_nil(bytes).unwrap(),
            Some(when) => {
                encode::write_array_len(bytes, 2).unwrap();
                encode::write_str(bytes, &when.field).unwrap();
                encode::write_array_len(bytes, len(&when.values)).unwrap();
                for value in &when.values {
                    write_value(bytes, value);
                }
            }
        }
        encode::write_bool(bytes, field.local).unwrap();
        if has_terms {
            write_strs(bytes, &field.aliases);
            write_strs(bytes, &field.keywords);
        }
    }
}

fn write_strs(bytes: &mut Vec<u8>, strs: &[String]) {
    encode::write_array_len(bytes, len(strs)).unwrap();
    for text in strs {
        encode::write_str(bytes, text).unwrap();
    }
}

fn write_kind(bytes: &mut Vec<u8>, kind: &FieldKind) {
    match kind {
        FieldKind::Int {
            default,
            min,
            max,
            step,
            slider,
            unit,
        } => {
            encode::write_array_len(bytes, 7).unwrap();
            encode::write_uint(bytes, 0).unwrap();
            for value in [*default, *min, *max] {
                encode::write_sint(bytes, value).unwrap();
            }
            encode::write_uint(bytes, *step).unwrap();
            let slider = slider.map(|slider| [slider.min, slider.max]);
            write_slider(bytes, slider, |bytes, value| {
                encode::write_sint(bytes, value).unwrap();
            });
            encode::write_str(bytes, unit).unwrap();
        }
        FieldKind::F64 {
            default,
            min,
            max,
            step,
            slider,
            unit,
        } => {
            encode::write_array_len(bytes, 7).unwrap();
            encode::write_uint(bytes, 1).unwrap();
            for value in [*default, *min, *max, *step] {
                encode::write_f64(bytes, value).unwrap();
            }
            let slider = slider.map(|slider| [slider.min, slider.max]);
            write_slider(bytes, slider, |bytes, value| {
                encode::write_f64(bytes, value).unwrap();
            });
            encode::write_str(bytes, unit).unwrap();
        }
        FieldKind::Bool { default } => {
            encode::write_array_len(bytes, 2).unwrap();
            encode::write_uint(bytes, 2).unwrap();
            encode::write_bool(bytes, *default).unwrap();
        }
        FieldKind::Text { default } => write_str_kind(bytes, 3, default),
        FieldKind::Choice { default, options } => write_choice(bytes, default, options),
        FieldKind::Colour { default } => write_str_kind(bytes, 5, default),
        FieldKind::LineStyle { default } => write_str_kind(bytes, 6, default),
        FieldKind::Column { default, types } => write_column(bytes, default, types),
    }
}

fn write_slider<T: Copy>(
    bytes: &mut Vec<u8>,
    slider: Option<[T; 2]>,
    write: impl Fn(&mut Vec<u8>, T),
) {
    match slider {
        None => encode::write_nil(bytes).unwrap(),
        Some(ends) => {
            encode::write_array_len(bytes, 2).unwrap();
            for end in ends {
                write(bytes, end);
            }
        }
    }
}

fn write_choice(bytes: &mut Vec<u8>, default: &str, options: &[Choice]) {
    encode::write_array_len(bytes, 3).unwrap();
    encode::write_uint(bytes, 4).unwrap();
    encode::write_str(bytes, default).unwrap();
    encode::write_array_len(bytes, len(options)).unwrap();
    for option in options {
        encode::write_array_len(bytes, 2).unwrap();
        encode::write_str(bytes, &option.value).unwrap();
        encode::write_str(bytes, &option.label).unwrap();
    }
}

fn write_column(bytes: &mut Vec<u8>, default: &str, types: &[ColumnType]) {
    encode::write_array_len(bytes, 3).unwrap();
    encode::write_uint(bytes, 7).unwrap();
    encode::write_str(bytes, default).unwrap();
    encode::write_array_len(bytes, len(types)).unwrap();
    for column_type in types {
        encode::write_uint(bytes, type_tag(*column_type).into()).unwrap();
    }
}

fn write_str_kind(bytes: &mut Vec<u8>, tag: u64, default: &str) {
    encode::write_array_len(bytes, 2).unwrap();
    encode::write_uint(bytes, tag).unwrap();
    encode::write_str(bytes, default).unwrap();
}

fn write_step(bytes: &mut Vec<u8>, step: &Step) {
    encode::write_array_len(bytes, 4).unwrap();
    encode::write_uint(bytes, step.to.into()).unwrap();
    encode::write_array_len(bytes, len(&step.renames)).unwrap();
    for rename in &step.renames {
        encode::write_array_len(bytes, 2).unwrap();
        encode::write_str(bytes, &rename.old).unwrap();
        encode::write_str(bytes, &rename.new).unwrap();
    }
    encode::write_array_len(bytes, len(&step.transforms)).unwrap();
    for transform in &step.transforms {
        write_transform(bytes, transform);
    }
    encode::write_array_len(bytes, len(&step.resets)).unwrap();
    for reset in &step.resets {
        encode::write_str(bytes, reset).unwrap();
    }
}

fn write_transform(bytes: &mut Vec<u8>, transform: &Transform) {
    match transform {
        Transform::ValueMap { field, pairs } => {
            encode::write_array_len(bytes, 3).unwrap();
            encode::write_uint(bytes, 0).unwrap();
            encode::write_str(bytes, field).unwrap();
            encode::write_array_len(bytes, len(pairs)).unwrap();
            for pair in pairs {
                encode::write_array_len(bytes, 2).unwrap();
                write_value(bytes, &pair.old);
                write_value(bytes, &pair.new);
            }
        }
        Transform::LinearMap {
            field,
            multiply,
            offset,
            out_of_range,
        } => {
            encode::write_array_len(bytes, 5).unwrap();
            encode::write_uint(bytes, 1).unwrap();
            encode::write_str(bytes, field).unwrap();
            encode::write_f64(bytes, *multiply).unwrap();
            encode::write_f64(bytes, *offset).unwrap();
            let clamp = match out_of_range {
                OutOfRange::Clamp => true,
                OutOfRange::Reset => false,
            };
            encode::write_bool(bytes, clamp).unwrap();
        }
        Transform::Copy { field, from } => {
            encode::write_array_len(bytes, 3).unwrap();
            encode::write_uint(bytes, 2).unwrap();
            encode::write_str(bytes, field).unwrap();
            encode::write_str(bytes, from).unwrap();
        }
    }
}

fn write_value(bytes: &mut Vec<u8>, value: &Setting) {
    match value {
        Setting::Bool(value) => encode::write_bool(bytes, *value).unwrap(),
        Setting::Int(value) => {
            encode::write_sint(bytes, *value).unwrap();
        }
        Setting::F64(value) => encode::write_f64(bytes, *value).unwrap(),
        Setting::Str(value) => encode::write_str(bytes, value).unwrap(),
    }
}

fn len<T>(items: &[T]) -> u32 {
    u32::try_from(items.len()).unwrap()
}

#[test]
fn a_steps_renames_use_each_old_and_new_name_once() {
    const EXPECTED: &str =
        "a rename: [old: str, new: str], with an old and a new name used once in its step";
    let renames = |pairs: &[(&str, &str)]| {
        with(average(), |schema| {
            schema.steps[0].renames = pairs
                .iter()
                .map(|(old, new)| Rename {
                    old: String::from(*old),
                    new: String::from(*new),
                })
                .collect();
        })
    };
    assert_decodes(&renames(&[("a", "b"), ("b", "a")]));
    assert_decodes(&renames(&[("a", "b"), ("c", "d")]));
    assert_eq!(
        refusal_of(&renames(&[("a", "c"), ("b", "c")])),
        EXPECTED,
        "one new name"
    );
    assert_eq!(
        refusal_of(&renames(&[("a", "b"), ("a", "c")])),
        EXPECTED,
        "one old name"
    );
}

/// Sets one kind of label of a schema.
type SetLabel = fn(&mut SettingsSchema, String);

#[test]
fn every_label_holds_up_to_max_label_bytes() {
    // `é` is two bytes, so a label of them ends on a character either side of the limit.
    let at = |bytes: usize| {
        let mut label = "é".repeat(bytes / 2);
        label.push_str(&"a".repeat(bytes % 2));
        label
    };
    let labels: [(&str, SetLabel); 4] = [
        ("a group's", |schema, label| schema.groups[0].label = label),
        ("a field's", |schema, label| {
            field_mut(schema, "period").label = label;
        }),
        ("an option's", |schema, label| {
            if let FieldKind::Choice { options, .. } = &mut field_mut(schema, "average").kind {
                options[0].label = label;
            }
        }),
        ("a preset's", |schema, label| {
            schema.presets[0].label = label;
        }),
    ];
    for (whose, set) in labels {
        assert_decodes(&with(average(), |schema| set(schema, at(MAX_LABEL))));
        assert_eq!(
            refusal_of(&with(average(), |schema| set(schema, at(MAX_LABEL + 1)))),
            format!("{whose} label: a str of 1 to {MAX_LABEL} bytes"),
            "{whose} label one byte past"
        );
    }
}
