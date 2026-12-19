use achart_core::ColumnType;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::{
    GroupRole, Importance, LineStyle, StaticChoice, StaticField, StaticGroup, StaticPreset,
    StaticRename, StaticSettingsSchema, StaticStep, StaticTransform, StaticValue, StaticValuePair,
    ToSchema, check_plugin_settings, check_static, encode_static, has_style_group, static_len,
};
use crate::manifest::{Orders, StaticPermission};
use crate::settings_schema::{
    MAX_FIELDS, MAX_LABEL, MAX_OPTIONS, MAX_PRESETS, MAX_STEPS, OutOfRange, SettingsSchema,
    StyleGroups,
};

const AVERAGES: &[StaticChoice] = &[
    StaticChoice {
        value: "simple",
        label: "Simple",
    },
    StaticChoice {
        value: "exponential",
        label: "Exponential",
    },
];

const FULL_INPUTS: &[StaticField] = &[
    StaticField::int("period", "Period", 14, 1..=u32::MAX as i64, 1)
        .primary()
        .with_help("Bars in the average")
        .with_int_slider(2..=200)
        .with_unit("bars")
        .with_aliases(&["len"])
        .with_keywords(&["length", "lookback"]),
    StaticField::choice("average", "Average", "simple", AVERAGES).with_keywords(&["kind"]),
    StaticField::bool("bands", "Bands", false),
    StaticField::f64("width", "Band width", 2.0, 0.0..=f64::INFINITY, 0.1)
        .with_when("bands", &[StaticValue::Bool(true)])
        .with_f64_slider(0.5..=5.0)
        .with_unit("%"),
    StaticField::column(
        "source",
        "Source",
        "close",
        &[ColumnType::F64, ColumnType::I64],
    ),
    StaticField::text("note", "Note", "").not_local(),
    StaticField::colour("accent", "Accent", "#112233"),
    StaticField::line_style("dash", "Dash", LineStyle::Solid),
];

const FULL_STYLE: &[StaticField] = &[
    StaticField::colour("colour", "Colour", "#ff8800"),
    StaticField::line_style("line", "Line", LineStyle::Dashed),
    StaticField::text("title", "Title", "EMA")
        .advanced()
        .with_when("average", &[StaticValue::Str("exponential")])
        .local(),
];

const FULL_PRESETS: &[StaticPreset] = &[
    StaticPreset::new(
        "fast",
        "Fast",
        &[
            ("period", StaticValue::Int(7)),
            ("average", StaticValue::Str("exponential")),
            ("bands", StaticValue::Bool(true)),
            ("width", StaticValue::F64(1.5)),
            ("source", StaticValue::Str("high")),
            ("note", StaticValue::Str("quick")),
            ("accent", StaticValue::Str("#aabbcc80")),
            ("dash", StaticValue::Str("dotted")),
        ],
    ),
    StaticPreset::new("slow", "Slow", &[("period", StaticValue::Int(50))]),
];

const FULL_STEPS: &[StaticStep] = &[
    StaticStep::to(2)
        .with_renames(&[
            StaticRename::new("length", "period"),
            StaticRename::new("swap_a", "swap_b"),
            StaticRename::new("swap_b", "swap_a"),
        ])
        .with_transforms(&[StaticTransform::value_map(
            "bands",
            &[
                StaticValuePair::new(StaticValue::Bool(true), StaticValue::Str("bands")),
                StaticValuePair::new(StaticValue::Int(0), StaticValue::F64(0.5)),
            ],
        )]),
    StaticStep::to(3)
        .with_transforms(&[
            StaticTransform::linear_map("width", 100.0, -1.5, OutOfRange::Clamp),
            StaticTransform::linear_map("period", 2.0, 0.0, OutOfRange::Reset),
            StaticTransform::copy("slow", "period"),
        ])
        .with_resets(&["title"]),
];

const FULL: StaticSettingsSchema = StaticSettingsSchema::new(&[
    StaticGroup::inputs("Inputs", FULL_INPUTS),
    StaticGroup::style("Style", FULL_STYLE),
])
.with_version(3)
.with_presets(FULL_PRESETS)
.with_steps(FULL_STEPS);

fn one_group(fields: &'static [StaticField]) -> StaticSettingsSchema {
    let groups = Box::leak(Box::new([StaticGroup::inputs("G", fields)]));
    StaticSettingsSchema::new(groups)
}

fn leak_fields(fields: Vec<StaticField>) -> &'static [StaticField] {
    Vec::leak(fields)
}

fn leak_str(text: String) -> &'static str {
    String::leak(text)
}

fn check_one(field: StaticField) -> Result<(), &'static str> {
    check_static(&one_group(Box::leak(Box::new([field]))))
}

#[test]
fn full_schema_round_trips_through_const_encoding_and_to_schema() {
    const LEN: usize = static_len(&FULL);
    const BYTES: [u8; LEN] = match encode_static(&FULL) {
        Ok(bytes) => bytes,
        Err(message) => panic!("{}", message),
    };
    let decoded = SettingsSchema::decode(&BYTES, StyleGroups::Allowed).unwrap();
    assert_eq!(
        decoded,
        FULL.to_schema(),
        "const encoding matches to_schema"
    );
    assert_eq!(decoded.version, 3, "version");
    assert_eq!(decoded.groups[0].role, GroupRole::Inputs, "inputs role");
    assert_eq!(decoded.groups[1].role, GroupRole::Style, "style role");
    assert_eq!(
        decoded.field("period").unwrap().importance,
        Importance::Primary,
        "primary importance"
    );
    assert_eq!(
        decoded.field("title").unwrap().importance,
        Importance::Advanced,
        "advanced importance"
    );
    assert!(decoded.field("title").unwrap().local, "title is local");
    assert!(!decoded.field("note").unwrap().local, "note is not local");
    assert_eq!(decoded.presets.len(), 2, "two presets");
    assert_eq!(decoded.steps.len(), 2, "two steps");
    let period = decoded.field("period").unwrap();
    assert_eq!(period.aliases, ["len"], "period's aliases");
    assert_eq!(period.keywords, ["length", "lookback"], "period's keywords");
    let average = decoded.field("average").unwrap();
    assert!(average.aliases.is_empty(), "average has keywords alone");
    assert_eq!(average.keywords, ["kind"], "average's keywords");
}

#[test]
fn a_field_without_terms_encodes_as_7_values_and_one_with_terms_as_9() {
    fn field_len(field: StaticField) -> u8 {
        let schema = one_group(Box::leak(Box::new([field])));
        // The field's array follows the schema's array, version, groups array, group array,
        // the label "G", the role and the fields array.
        super::write_static::<64>(&schema).bytes[8]
    }
    assert_eq!(
        field_len(StaticField::bool("on", "On", false)),
        0x97,
        "no terms"
    );
    assert_eq!(
        field_len(StaticField::bool("on", "On", false).with_aliases(&["o"])),
        0x99,
        "an alias"
    );
    assert_eq!(
        field_len(StaticField::bool("on", "On", false).with_keywords(&["enabled"])),
        0x99,
        "a keyword"
    );
}

#[test]
fn a_fields_terms_follow_the_command_caps() {
    let ok = StaticField::bool("on", "On", false)
        .with_aliases(&["a", "b", "c", "dddddddddddddddddddddddddddddddd"])
        .with_keywords(&["1", "2", "3", "4", "5", "6", "7", "8"]);
    assert_eq!(check_one(ok), Ok(()), "at the caps");
    let alias_rule = "a field may have at most 4 aliases, each 1 to 32 bytes";
    let keyword_rule = "a field may have at most 8 keywords, each 1 to 32 bytes";
    let cases: [(&str, StaticField, &str); 6] = [
        (
            "5 aliases",
            ok.with_aliases(&["a", "b", "c", "d", "e"]),
            alias_rule,
        ),
        ("an empty alias", ok.with_aliases(&[""]), alias_rule),
        (
            "a 33-byte alias",
            ok.with_aliases(&["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"]),
            alias_rule,
        ),
        (
            "9 keywords",
            ok.with_keywords(&["1", "2", "3", "4", "5", "6", "7", "8", "9"]),
            keyword_rule,
        ),
        ("an empty keyword", ok.with_keywords(&[""]), keyword_rule),
        (
            "a 33-byte keyword",
            ok.with_keywords(&["kkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkk"]),
            keyword_rule,
        ),
    ];
    for (case, field, expected) in cases {
        assert_eq!(check_one(field), Err(expected), "{case}");
    }
}

#[test]
fn to_schema_canonicalizes_nan_and_ignores_mismatched_sliders() {
    let other_nan = f64::from_bits(f64::NAN.to_bits() ^ 1);
    let pairs = Box::leak(Box::new([StaticValuePair::new(
        StaticValue::F64(other_nan),
        StaticValue::F64(other_nan),
    )]));
    let transforms = Box::leak(Box::new([StaticTransform::value_map("x", pairs)]));
    let steps = Box::leak(Box::new([StaticStep::to(2).with_transforms(transforms)]));
    let schema = StaticSettingsSchema::new(Box::leak(Box::new([StaticGroup::inputs(
        "G",
        Box::leak(Box::new([
            StaticField::int("n", "N", 1, 0..=10, 1).with_f64_slider(0.0..=1.0),
            StaticField::f64("x", "X", 1.0, 0.0..=10.0, 0.5).with_int_slider(0..=5),
        ])),
    )])))
    .with_version(2)
    .with_steps(steps)
    .to_schema();
    assert!(
        matches!(
            schema.field("n").unwrap().kind,
            crate::settings_schema::FieldKind::Int { slider: None, .. }
        ),
        "mismatched int slider becomes None"
    );
    assert!(
        matches!(
            schema.field("x").unwrap().kind,
            crate::settings_schema::FieldKind::F64 { slider: None, .. }
        ),
        "mismatched f64 slider becomes None"
    );
    let crate::settings_schema::Transform::ValueMap { pairs, .. } = &schema.steps[0].transforms[0]
    else {
        panic!("value map");
    };
    let crate::Setting::F64(old_nan) = pairs[0].old else {
        panic!("f64");
    };
    assert_eq!(old_nan.to_bits(), f64::NAN.to_bits(), "canonical NaN");
}

#[test]
fn version_and_step_ordering_rules_are_checked() {
    let with_steps = |version: u32, tos: &[u32]| {
        let steps: &'static [StaticStep] =
            Vec::leak(tos.iter().map(|&to| StaticStep::to(to)).collect());
        StaticSettingsSchema::EMPTY
            .with_version(version)
            .with_steps(steps)
    };
    for (version, tos) in [
        (1, &[][..]),
        (9, &[]),
        (2, &[2]),
        (5, &[3, 4, 5]),
        (u32::MAX, &[u32::MAX - 1, u32::MAX]),
    ] {
        assert_eq!(
            check_static(&with_steps(version, tos)),
            Ok(()),
            "version {version}, steps {tos:?}"
        );
    }
    let broken = [
        (0, &[][..], "a settings version must be at least 1"),
        (1, &[1], "a step's version must be at least 2"),
        (2, &[0], "a step's version must be at least 2"),
        (2, &[1, 2], "a step's version must be at least 2"),
        (5, &[3, 5], "steps must lead to consecutive versions"),
        (5, &[4, 3], "steps must lead to consecutive versions"),
        (3, &[2, 2, 3], "steps must lead to consecutive versions"),
        (2, &[u32::MAX, 2], "steps must lead to consecutive versions"),
        (
            5,
            &[3, 4],
            "the last step must lead to the schema's version",
        ),
        (
            4,
            &[3, 4, 5],
            "the last step must lead to the schema's version",
        ),
        (1, &[2], "the last step must lead to the schema's version"),
    ];
    for (version, tos, expected) in broken {
        assert_eq!(
            check_static(&with_steps(version, tos)),
            Err(expected),
            "version {version}, steps {tos:?}"
        );
    }
}

#[test]
fn step_limit_is_checked() {
    let max_u32 = u32::try_from(MAX_STEPS).unwrap();
    let at_max: &'static [StaticStep] = Vec::leak((2..=max_u32 + 1).map(StaticStep::to).collect());
    assert_eq!(
        check_static(
            &StaticSettingsSchema::EMPTY
                .with_version(max_u32 + 1)
                .with_steps(at_max)
        ),
        Ok(()),
        "MAX_STEPS steps fit"
    );
    let over_max: &'static [StaticStep] =
        Vec::leak((2..=max_u32 + 2).map(StaticStep::to).collect());
    assert_eq!(
        check_static(
            &StaticSettingsSchema::EMPTY
                .with_version(max_u32 + 2)
                .with_steps(over_max)
        ),
        Err("a settings schema may have at most 256 steps"),
        "one past MAX_STEPS"
    );
}

#[test]
fn rename_rules_and_limits_are_checked() {
    let schema_with_renames = |renames: &[StaticRename]| {
        let renames: &'static [StaticRename] = Vec::leak(renames.to_vec());
        let steps = Box::leak(Box::new([StaticStep::to(2).with_renames(renames)]));
        StaticSettingsSchema::EMPTY
            .with_version(2)
            .with_steps(steps)
    };
    let name_err = "a setting's name must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'";
    let dup_err = "a step's renames must use each old and new name once";
    for (case, renames, expected) in [
        (
            "invalid old",
            &[StaticRename::new("Bad", "ok")][..],
            name_err,
        ),
        ("invalid new", &[StaticRename::new("ok", "Bad")], name_err),
        (
            "duplicate old",
            &[StaticRename::new("a", "b"), StaticRename::new("a", "c")],
            dup_err,
        ),
        (
            "duplicate new",
            &[StaticRename::new("a", "c"), StaticRename::new("b", "c")],
            dup_err,
        ),
    ] {
        assert_eq!(
            check_static(&schema_with_renames(renames)),
            Err(expected),
            "{case}"
        );
    }
    let many_renames = |n: usize| -> Vec<StaticRename> {
        (0..n)
            .map(|i| StaticRename::new(leak_str(format!("a{i}")), leak_str(format!("b{i}"))))
            .collect()
    };
    assert_eq!(
        check_static(&schema_with_renames(&many_renames(MAX_FIELDS))),
        Ok(()),
        "MAX_FIELDS renames fit"
    );
    assert_eq!(
        check_static(&schema_with_renames(&many_renames(MAX_FIELDS + 1))),
        Err("a step may have at most 256 renames"),
        "one past MAX_FIELDS renames"
    );
}

fn schema_with_transform(transform: StaticTransform) -> StaticSettingsSchema {
    let steps = Box::leak(Box::new([
        StaticStep::to(2).with_transforms(Box::leak(Box::new([transform])))
    ]));
    StaticSettingsSchema::EMPTY
        .with_version(2)
        .with_steps(steps)
}

#[test]
fn transform_field_and_linear_rules_are_checked() {
    let name_err = "a setting's name must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'";
    let finite_err = "a linear map's multiply and offset must be finite";
    let bad_transforms = [
        (
            "bad value_map field",
            StaticTransform::value_map("Bad", &[]),
            name_err,
        ),
        (
            "bad linear field",
            StaticTransform::linear_map("Bad", 1.0, 0.0, OutOfRange::Clamp),
            name_err,
        ),
        (
            "inf multiply",
            StaticTransform::linear_map("x", f64::INFINITY, 0.0, OutOfRange::Clamp),
            finite_err,
        ),
        (
            "nan multiply",
            StaticTransform::linear_map("x", f64::NAN, 0.0, OutOfRange::Clamp),
            finite_err,
        ),
        (
            "neg inf offset",
            StaticTransform::linear_map("x", 1.0, f64::NEG_INFINITY, OutOfRange::Reset),
            finite_err,
        ),
        (
            "nan offset",
            StaticTransform::linear_map("x", 1.0, f64::NAN, OutOfRange::Reset),
            finite_err,
        ),
        (
            "bad copy field",
            StaticTransform::copy("Bad", "ok"),
            name_err,
        ),
        (
            "bad copy from",
            StaticTransform::copy("ok", "Bad"),
            name_err,
        ),
    ];
    for (case, transform, expected) in bad_transforms {
        assert_eq!(
            check_static(&schema_with_transform(transform)),
            Err(expected),
            "{case}"
        );
    }
}

#[test]
fn value_map_duplicate_old_values_are_checked() {
    let dup_pair_err = "a value map may list each old value once";
    let other_nan = f64::from_bits(f64::NAN.to_bits() ^ 1);
    let dup_olds = [
        (
            "bool twice",
            StaticValue::Bool(true),
            StaticValue::Bool(true),
        ),
        ("int twice", StaticValue::Int(1), StaticValue::Int(1)),
        ("str twice", StaticValue::Str("a"), StaticValue::Str("a")),
        (
            "0.0 and -0.0",
            StaticValue::F64(0.0),
            StaticValue::F64(-0.0),
        ),
        (
            "nan twice",
            StaticValue::F64(f64::NAN),
            StaticValue::F64(other_nan),
        ),
    ];
    for (case, first, second) in dup_olds {
        let pairs = Box::leak(Box::new([
            StaticValuePair::new(first, StaticValue::Bool(true)),
            StaticValuePair::new(second, StaticValue::Bool(false)),
        ]));
        assert_eq!(
            check_static(&schema_with_transform(StaticTransform::value_map(
                "x", pairs
            ))),
            Err(dup_pair_err),
            "{case}"
        );
    }
    let distinct = Box::leak(Box::new([
        StaticValuePair::new(StaticValue::Bool(false), StaticValue::Int(0)),
        StaticValuePair::new(StaticValue::Int(0), StaticValue::Int(1)),
        StaticValuePair::new(StaticValue::F64(0.0), StaticValue::Int(2)),
        StaticValuePair::new(StaticValue::Str("0"), StaticValue::Int(3)),
    ]));
    assert_eq!(
        check_static(&schema_with_transform(StaticTransform::value_map(
            "x", distinct
        ))),
        Ok(()),
        "different value types are distinct"
    );
}

#[test]
fn transform_and_pair_limits_are_checked() {
    let pairs = |n: usize| -> &'static [StaticValuePair] {
        Vec::leak(
            (0..n)
                .map(|i| {
                    StaticValuePair::new(
                        StaticValue::Int(i64::try_from(i).unwrap()),
                        StaticValue::Bool(true),
                    )
                })
                .collect(),
        )
    };
    let with_pairs = |n: usize| {
        let transforms = Box::leak(Box::new([StaticTransform::value_map("x", pairs(n))]));
        let steps = Box::leak(Box::new([StaticStep::to(2).with_transforms(transforms)]));
        StaticSettingsSchema::EMPTY
            .with_version(2)
            .with_steps(steps)
    };
    assert_eq!(
        check_static(&with_pairs(MAX_OPTIONS)),
        Ok(()),
        "MAX_OPTIONS pairs"
    );
    assert_eq!(
        check_static(&with_pairs(MAX_OPTIONS + 1)),
        Err("a value map may have at most 256 pairs"),
        "one past MAX_OPTIONS pairs"
    );
    let with_transforms = |n: usize| {
        let transforms: &'static [StaticTransform] =
            Vec::leak(alloc::vec![StaticTransform::copy("a", "b"); n]);
        let steps = Box::leak(Box::new([StaticStep::to(2).with_transforms(transforms)]));
        StaticSettingsSchema::EMPTY
            .with_version(2)
            .with_steps(steps)
    };
    assert_eq!(
        check_static(&with_transforms(MAX_FIELDS)),
        Ok(()),
        "MAX_FIELDS transforms"
    );
    assert_eq!(
        check_static(&with_transforms(MAX_FIELDS + 1)),
        Err("a step may have at most 256 transforms"),
        "one past MAX_FIELDS transforms"
    );
}

#[test]
fn reset_rules_and_limits_are_checked() {
    let with_resets = |resets: &'static [&'static str]| {
        let steps = Box::leak(Box::new([StaticStep::to(2).with_resets(resets)]));
        StaticSettingsSchema::EMPTY
            .with_version(2)
            .with_steps(steps)
    };
    assert_eq!(
        check_static(&with_resets(&["Bad"])),
        Err("a setting's name must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'"),
        "invalid reset name"
    );
    assert_eq!(
        check_static(&with_resets(Vec::leak(alloc::vec!["a"; MAX_FIELDS]))),
        Ok(()),
        "MAX_FIELDS resets"
    );
    assert_eq!(
        check_static(&with_resets(Vec::leak(alloc::vec!["a"; MAX_FIELDS + 1]))),
        Err("a step may have at most 256 resets"),
        "one past MAX_FIELDS resets"
    );
}

#[test]
fn when_target_rules_are_checked() {
    const TARGET_ERR: &str = "a `when` must name an earlier bool or choice field";
    let base = || {
        alloc::vec![
            StaticField::int("n", "N", 1, 0..=10, 1),
            StaticField::f64("x", "X", 0.5, 0.0..=1.0, 0.1),
            StaticField::text("t", "T", ""),
            StaticField::colour("col", "Col", "#000000"),
            StaticField::line_style("ls", "Ls", LineStyle::Solid),
            StaticField::column("src", "Src", "close", &[]),
            StaticField::bool("flag", "Flag", false),
            StaticField::choice("pick", "Pick", "simple", AVERAGES),
        ]
    };
    let with_dep = |dep: &'static str, values: &'static [StaticValue]| {
        let mut fields = base();
        fields.push(StaticField::bool("target", "Target", false).with_when(dep, values));
        fields.push(StaticField::bool("later", "Later", false));
        one_group(leak_fields(fields))
    };
    assert_eq!(
        check_static(&with_dep(
            "flag",
            &[StaticValue::Bool(true), StaticValue::Bool(false)]
        )),
        Ok(()),
        "earlier bool with both values"
    );
    assert_eq!(
        check_static(&with_dep("pick", &[StaticValue::Str("simple")])),
        Ok(()),
        "earlier choice"
    );
    for (case, dep, val) in [
        ("int", "n", StaticValue::Int(1)),
        ("f64", "x", StaticValue::F64(0.5)),
        ("text", "t", StaticValue::Str("")),
        ("colour", "col", StaticValue::Str("#000000")),
        ("line style", "ls", StaticValue::Str("solid")),
        ("column", "src", StaticValue::Str("close")),
        ("self", "target", StaticValue::Bool(false)),
        ("later", "later", StaticValue::Bool(false)),
        ("missing", "absent", StaticValue::Bool(false)),
    ] {
        let vals = Box::leak(Box::new([val]));
        assert_eq!(
            check_static(&with_dep(dep, vals)),
            Err(TARGET_ERR),
            "{case}"
        );
    }
}

#[test]
fn when_value_and_limit_rules_are_checked() {
    let when_on_flag = |values: &'static [StaticValue]| {
        one_group(Box::leak(Box::new([
            StaticField::bool("flag", "Flag", false),
            StaticField::bool("b", "B", false).with_when("flag", values),
        ])))
    };
    assert_eq!(
        check_static(&when_on_flag(&[])),
        Err("a `when` must list 1 to 256 values"),
        "empty values"
    );
    assert_eq!(
        check_static(&when_on_flag(&[StaticValue::Int(1)])),
        Err("each value of a `when` must be one its field can hold"),
        "wrong type on bool"
    );
    assert_eq!(
        check_static(&when_on_flag(&[
            StaticValue::Bool(true),
            StaticValue::Bool(true),
        ])),
        Err("each value of a `when` may be listed once"),
        "duplicate bool value"
    );
    let options: &'static [StaticChoice] = Vec::leak(
        (0..MAX_OPTIONS)
            .map(|i| StaticChoice {
                value: String::leak(format!("o{i}")),
                label: "O",
            })
            .collect(),
    );
    let many_values = |n: usize| -> &'static [StaticValue] {
        Vec::leak(
            (0..n)
                .map(|i| StaticValue::Str(options[i % MAX_OPTIONS].value))
                .collect(),
        )
    };
    let on_choice = |values: &'static [StaticValue]| {
        one_group(Box::leak(Box::new([
            StaticField::choice("pick", "Pick", "o0", options),
            StaticField::bool("b", "B", false).with_when("pick", values),
        ])))
    };
    assert_eq!(
        check_static(&on_choice(many_values(MAX_OPTIONS))),
        Ok(()),
        "MAX_OPTIONS when values"
    );
    assert_eq!(
        check_static(&on_choice(many_values(MAX_OPTIONS + 1))),
        Err("a `when` must list 1 to 256 values"),
        "one past MAX_OPTIONS when values"
    );
    assert_eq!(
        check_static(&on_choice(&[StaticValue::Str("other")])),
        Err("each value of a `when` must be one its field can hold"),
        "not an option"
    );
}

#[test]
fn slider_and_unit_rules_are_checked() {
    const INT_ERR: &str = "an integer's slider must lie inside its limits with min below max";
    const F64_ERR: &str =
        "an f64's slider must be finite and lie inside its limits with min below max";

    assert_eq!(
        check_one(StaticField::int("n", "N", 5, 1..=10, 1).with_int_slider(1..=10)),
        Ok(()),
        "int slider at limits"
    );
    for (min, max) in [(0, 10), (1, 11), (5, 5), (6, 5)] {
        assert_eq!(
            check_one(StaticField::int("n", "N", 5, 1..=10, 1).with_int_slider(min..=max)),
            Err(INT_ERR),
            "int slider {min}..={max}"
        );
    }
    assert_eq!(
        check_one(StaticField::int("n", "N", 5, 1..=10, 1).with_f64_slider(1.0..=5.0)),
        Err("an integer field's slider must be an integer range"),
        "f64 slider on int"
    );
    assert_eq!(
        check_one(StaticField::f64("x", "X", 0.5, 0.0..=1.0, 0.1).with_f64_slider(0.0..=1.0)),
        Ok(()),
        "f64 slider at limits"
    );
    for (min, max) in [(-0.1, 1.0), (0.0, 1.1), (0.5, 0.5), (0.6, 0.5)] {
        assert_eq!(
            check_one(StaticField::f64("x", "X", 0.5, 0.0..=1.0, 0.1).with_f64_slider(min..=max)),
            Err(F64_ERR),
            "f64 slider {min}..={max}"
        );
    }
    for (min, max) in [
        (f64::NAN, 1.0),
        (0.0, f64::NAN),
        (f64::NEG_INFINITY, 1.0),
        (0.0, f64::INFINITY),
    ] {
        assert_eq!(
            check_one(
                StaticField::f64("x", "X", 0.5, f64::NEG_INFINITY..=f64::INFINITY, 0.1)
                    .with_f64_slider(min..=max)
            ),
            Err(F64_ERR),
            "non-finite f64 slider {min}..={max}"
        );
    }
    assert_eq!(
        check_one(StaticField::f64("x", "X", 0.5, 0.0..=1.0, 0.1).with_int_slider(0..=1)),
        Err("an f64 field's slider must be an f64 range"),
        "int slider on f64"
    );
}

#[test]
fn non_number_fields_refuse_sliders_and_units() {
    let non_numbers = [
        StaticField::bool("b", "B", false),
        StaticField::text("t", "T", ""),
        StaticField::choice("c", "C", "simple", AVERAGES),
        StaticField::colour("col", "Col", "#000000"),
        StaticField::line_style("ls", "Ls", LineStyle::Solid),
        StaticField::column("src", "Src", "close", &[]),
    ];
    for field in non_numbers {
        assert_eq!(
            check_one(field.with_int_slider(0..=1)),
            Err("only integer and f64 fields may have a slider"),
            "int slider on {}",
            field.name
        );
        assert_eq!(
            check_one(field.with_f64_slider(0.0..=1.0)),
            Err("only integer and f64 fields may have a slider"),
            "f64 slider on {}",
            field.name
        );
        assert_eq!(
            check_one(field.with_unit("bars")),
            Err("only integer and f64 fields may have a unit"),
            "unit on {}",
            field.name
        );
    }
}

#[test]
fn preset_names_labels_and_limits_are_checked() {
    let with_presets = |presets: &[StaticPreset]| {
        StaticSettingsSchema::EMPTY.with_presets(Vec::leak(presets.to_vec()))
    };
    let label_of = |n: usize| leak_str("a".repeat(n));
    assert_eq!(
        check_static(&with_presets(&[StaticPreset::new("Fast", "Fast", &[])])),
        Err("a preset's name must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'"),
        "invalid preset name"
    );
    assert_eq!(
        check_static(&with_presets(&[
            StaticPreset::new("fast", "Fast", &[]),
            StaticPreset::new("fast", "Faster", &[]),
        ])),
        Err("each preset's name may be used once"),
        "duplicate preset name"
    );
    assert_eq!(
        check_static(&with_presets(&[StaticPreset::new("fast", "", &[])])),
        Err("a preset's label must be 1 to 256 bytes"),
        "empty preset label"
    );
    assert_eq!(
        check_static(&with_presets(&[StaticPreset::new(
            "fast",
            label_of(MAX_LABEL),
            &[],
        )])),
        Ok(()),
        "MAX_LABEL preset label"
    );
    assert_eq!(
        check_static(&with_presets(&[StaticPreset::new(
            "fast",
            label_of(MAX_LABEL + 1),
            &[],
        )])),
        Err("a preset's label must be 1 to 256 bytes"),
        "one past MAX_LABEL preset label"
    );
    let many_presets = |n: usize| -> Vec<StaticPreset> {
        (0..n)
            .map(|i| StaticPreset::new(leak_str(format!("p{i}")), "P", &[]))
            .collect()
    };
    assert_eq!(
        check_static(&with_presets(&many_presets(MAX_PRESETS))),
        Ok(()),
        "MAX_PRESETS presets"
    );
    assert_eq!(
        check_static(&with_presets(&many_presets(MAX_PRESETS + 1))),
        Err("a settings schema may have at most 64 presets"),
        "one past MAX_PRESETS"
    );
}

fn schema_with_preset_values(values: &[(&'static str, StaticValue)]) -> StaticSettingsSchema {
    let presets = Box::leak(Box::new([StaticPreset::new(
        "p",
        "P",
        Vec::leak(values.to_vec()),
    )]));
    StaticSettingsSchema::new(FULL.groups).with_presets(presets)
}

#[test]
fn preset_targets_and_duplicates_are_checked() {
    assert_eq!(
        check_static(&schema_with_preset_values(&[(
            "colour",
            StaticValue::Str("#000000")
        )])),
        Err("a preset may set input fields only"),
        "style field refused"
    );
    assert_eq!(
        check_static(&schema_with_preset_values(&[(
            "missing",
            StaticValue::Int(1)
        )])),
        Err("a preset may set input fields only"),
        "missing field refused"
    );
    assert_eq!(
        check_static(&schema_with_preset_values(&[
            ("period", StaticValue::Int(5)),
            ("period", StaticValue::Int(10)),
        ])),
        Err("a preset may set each field once"),
        "duplicate field in preset"
    );
}

#[test]
fn preset_values_must_fit_input_fields() {
    let bounded_f64 = one_group(Box::leak(Box::new([StaticField::f64(
        "x",
        "X",
        0.5,
        0.0..=1.0,
        0.1,
    )])));
    assert_eq!(
        check_static(
            &bounded_f64.with_presets(Box::leak(Box::new([StaticPreset::new(
                "hi",
                "Hi",
                &[("x", StaticValue::F64(1.1))],
            )])))
        ),
        Err("each preset value must fit its field"),
        "f64 above max"
    );
    let unfit = [
        ("int below min", "period", StaticValue::Int(0)),
        ("int above max", "period", StaticValue::Int(i64::MAX)),
        ("int wrong type", "period", StaticValue::F64(5.0)),
        ("f64 below min", "width", StaticValue::F64(-1.0)),
        ("f64 nan", "width", StaticValue::F64(f64::NAN)),
        ("f64 wrong type", "width", StaticValue::Int(1)),
        ("bool wrong type", "bands", StaticValue::Str("true")),
        ("text wrong type", "note", StaticValue::Bool(true)),
        ("choice bad opt", "average", StaticValue::Str("weighted")),
        ("choice wrong type", "average", StaticValue::Int(0)),
        ("colour bad", "accent", StaticValue::Str("red")),
        ("colour wrong type", "accent", StaticValue::Bool(false)),
        ("line style bad", "dash", StaticValue::Str("wavy")),
        ("line style wrong type", "dash", StaticValue::F64(1.0)),
        ("column empty", "source", StaticValue::Str("")),
        ("column wrong type", "source", StaticValue::Bool(true)),
    ];
    for (case, name, val) in unfit {
        assert_eq!(
            check_static(&schema_with_preset_values(&[(name, val)])),
            Err("each preset value must fit its field"),
            "{case}"
        );
    }
}

#[test]
fn preset_value_count_limit_is_checked() {
    let fields: &'static [StaticField] = Vec::leak(
        (0..MAX_FIELDS)
            .map(|i| StaticField::bool(leak_str(format!("f{i}")), "F", false))
            .collect(),
    );
    let make_vals = |n: usize| -> &'static [(&'static str, StaticValue)] {
        Vec::leak(
            (0..n)
                .map(|i| (leak_str(format!("f{i}")), StaticValue::Bool(true)))
                .collect(),
        )
    };
    let at_limit = one_group(fields).with_presets(Box::leak(Box::new([StaticPreset::new(
        "all",
        "All",
        make_vals(MAX_FIELDS),
    )])));
    assert_eq!(check_static(&at_limit), Ok(()), "MAX_FIELDS preset values");
    let over_limit = one_group(fields).with_presets(Box::leak(Box::new([StaticPreset::new(
        "all",
        "All",
        make_vals(MAX_FIELDS + 1),
    )])));
    assert_eq!(
        check_static(&over_limit),
        Err("a preset may set at most 256 values"),
        "one past MAX_FIELDS preset values"
    );
}

#[test]
fn panel_plugin_settings_refuse_style_groups_and_non_network_allows_unmarked_str() {
    assert!(has_style_group(FULL.groups), "FULL has a style group");
    assert!(
        !has_style_group(&[StaticGroup::inputs("Inputs", FULL_INPUTS)]),
        "inputs-only has no style group"
    );
    assert_eq!(
        check_plugin_settings(&FULL, "acme.panel", StyleGroups::Refused, &[]),
        Err(
            "a panel's schema may have no style groups, since its looks come from its plugin \
             tokens"
        ),
        "panel refuses style group"
    );
    let non_net = [
        StaticPermission::Storage,
        StaticPermission::Secrets(&["key"]),
        StaticPermission::Orders(Orders::Paper),
        StaticPermission::ReadGraph,
        StaticPermission::Notify,
        StaticPermission::Clipboard,
        StaticPermission::FilesPick,
        StaticPermission::Bus {
            publish: &["alert"],
            subscribe: &[],
        },
    ];
    assert_eq!(
        check_plugin_settings(&FULL, "acme.node", StyleGroups::Allowed, &non_net),
        Ok(()),
        "non-network plugins may leave str fields unmarked"
    );
}

#[test]
fn network_plugins_must_mark_every_str_field_local_or_not_local() {
    let str_fields = [
        StaticField::text("t", "T", ""),
        StaticField::choice("c", "C", "simple", AVERAGES),
        StaticField::colour("col", "Col", "#112233"),
        StaticField::line_style("ls", "Ls", LineStyle::Solid),
        StaticField::column("src", "Src", "close", &[]),
    ];
    let net_perms: [&[StaticPermission]; 2] = [
        &[StaticPermission::Net(&["api.example.com"])],
        &[StaticPermission::UserHosts],
    ];
    for perms in net_perms {
        for field in str_fields {
            let unmarked = one_group(Box::leak(Box::new([field])));
            assert_eq!(
                check_plugin_settings(&unmarked, "acme.net", StyleGroups::Allowed, perms),
                Err(
                    "a plugin that asks for `net` or `user-hosts` must mark every str field \
                     `.local()` or `.not_local()`"
                ),
                "unmarked {} with {perms:?}",
                field.name
            );
            let marked_local = one_group(Box::leak(Box::new([field.local()])));
            assert_eq!(
                check_plugin_settings(&marked_local, "acme.net", StyleGroups::Allowed, perms),
                Ok(()),
                "local {} with {perms:?}",
                field.name
            );
            let marked_not_local = one_group(Box::leak(Box::new([field.not_local()])));
            assert_eq!(
                check_plugin_settings(&marked_not_local, "acme.net", StyleGroups::Allowed, perms),
                Ok(()),
                "not_local {} with {perms:?}",
                field.name
            );
        }
        let non_str = one_group(Box::leak(Box::new([
            StaticField::int("n", "N", 1, 0..=10, 1),
            StaticField::f64("x", "X", 0.5, 0.0..=1.0, 0.1),
            StaticField::bool("b", "B", false),
        ])));
        assert_eq!(
            check_plugin_settings(&non_str, "acme.net", StyleGroups::Allowed, perms),
            Ok(()),
            "non-str fields don't need local with {perms:?}"
        );
    }
}
