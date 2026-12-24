use achart_core::ColumnType;
use achart_draw::theme::{DashToken, Layer, Theme, Token, Value};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use rmp::encode;

use super::declare::write_static;
use super::{
    Choice, Field, FieldKind, Group, GroupRole, Importance, InvalidSetting, InvalidSettings,
    LineStyle, MAX_FIELDS, MAX_LABEL, MAX_OPTIONS, Problem, SettingsSchema, StaticChoice,
    StaticField, StaticGroup, StaticSettingsSchema, StyleGroups, TIMEFRAME_ALIAS, ToSchema,
    check_static, colour_rgba, encode_static, line_style_shown, static_len,
};
use crate::{DecodeError, Setting, Settings};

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

/// A schema with every kind of field, in two groups.
const EVERY_KIND: StaticSettingsSchema = StaticSettingsSchema::new(&[
    StaticGroup::inputs(
        "Inputs",
        &[
            StaticField::column("column", "Source", "close", &[ColumnType::F64]),
            StaticField::int("period", "Period", 20, 1..=500, 1),
            StaticField::choice("average", "Average", "simple", AVERAGES),
            StaticField::f64("offset", "Offset", -0.5, f64::NEG_INFINITY..=1.0, 0.25),
            StaticField::bool("smooth", "Smooth", true),
        ],
    ),
    StaticGroup::inputs(
        "Style",
        &[
            StaticField::colour("colour", "Colour", "#ff8800"),
            StaticField::line_style("line", "Line", LineStyle::Dashed),
            StaticField::text("title", "Title", "MA"),
        ],
    ),
]);

/// [`EVERY_KIND`]'s defaults.
fn defaults() -> Settings {
    Settings::new()
        .with("column", "close")
        .with("period", 20_i64)
        .with("average", "simple")
        .with("offset", -0.5)
        .with("smooth", true)
        .with("colour", "#ff8800")
        .with("line", "dashed")
        .with("title", "MA")
}

fn decode(bytes: &[u8]) -> Result<SettingsSchema, DecodeError> {
    SettingsSchema::decode(bytes, StyleGroups::Allowed)
}

/// A schema of one group, `G`, holding `fields`.
fn one_group(fields: &'static [StaticField]) -> StaticSettingsSchema {
    let groups = Box::leak(Box::new([StaticGroup::inputs("G", fields)]));
    StaticSettingsSchema::new(groups)
}

#[test]
fn a_schema_decodes_to_what_the_plugin_declared() {
    const LEN: usize = static_len(&EVERY_KIND);
    const BYTES: [u8; LEN] = match encode_static(&EVERY_KIND) {
        Ok(bytes) => bytes,
        Err(message) => panic!("{}", message),
    };
    let schema = decode(&BYTES).unwrap();
    assert_eq!(schema, EVERY_KIND.to_schema());
    let labels: Vec<(&str, &str)> = schema
        .fields()
        .map(|field| (field.name.as_str(), field.label.as_str()))
        .collect();
    assert_eq!(
        labels,
        [
            ("column", "Source"),
            ("period", "Period"),
            ("average", "Average"),
            ("offset", "Offset"),
            ("smooth", "Smooth"),
            ("colour", "Colour"),
            ("line", "Line"),
            ("title", "Title"),
        ]
    );
    let groups: Vec<&str> = schema
        .groups
        .iter()
        .map(|group| group.label.as_str())
        .collect();
    assert_eq!(groups, ["Inputs", "Style"]);
}

#[test]
fn the_sdk_writes_adr_0062s_other_parts_at_their_defaults() {
    const LEN: usize = static_len(&EVERY_KIND);
    const BYTES: [u8; LEN] = match encode_static(&EVERY_KIND) {
        Ok(bytes) => bytes,
        Err(message) => panic!("{}", message),
    };
    let schema = decode(&BYTES).unwrap();
    assert_eq!(
        (schema.version, schema.presets.len(), schema.steps.len()),
        (1, 0, 0)
    );
    for group in &schema.groups {
        assert_eq!(group.role, GroupRole::Inputs, "{}", group.label);
    }
    for field in schema.fields() {
        assert_eq!(field.importance, Importance::Secondary, "{}", field.name);
        assert_eq!(
            (field.help.as_str(), &field.when, field.local),
            ("", &None, false),
            "{}",
            field.name
        );
    }
    let Some(FieldKind::Int { slider, unit, .. }) = schema.field("period").map(|field| &field.kind)
    else {
        panic!("period is an integer");
    };
    assert_eq!((slider, unit.as_str()), (&None, ""));
    let Some(FieldKind::F64 { slider, unit, .. }) = schema.field("offset").map(|field| &field.kind)
    else {
        panic!("offset is an f64");
    };
    assert_eq!((slider, unit.as_str()), (&None, ""));
}

#[test]
fn an_empty_schema_is_version_1_with_no_groups_presets_or_steps() {
    const EMPTY: StaticSettingsSchema = StaticSettingsSchema::EMPTY;
    const BYTES: [u8; 5] = [0x94, 1, 0x90, 0x90, 0x90];
    assert_eq!(encode_static::<5>(&EMPTY), Ok(BYTES));
    assert_eq!(decode(&BYTES), Ok(SettingsSchema::default()));
}

#[test]
fn encode_refuses_the_wrong_length_and_a_broken_schema() {
    const UNLABELLED: &[StaticField] = &[StaticField::bool("b", "", false)];
    assert_eq!(
        encode_static::<3>(&EVERY_KIND),
        Err("N isn't the settings schema's encoded length")
    );
    let broken = one_group(UNLABELLED);
    assert_eq!(
        encode_static::<0>(&broken),
        Err("a field's label must be 1 to 256 bytes")
    );
}

const INT_RULE: &str = "an integer field needs min <= default <= max and a step of at least 1";
const F64_RULE: &str =
    "an f64 field needs min <= default <= max, none of them NaN, and a finite step above 0";
const CHOICE_DEFAULT_RULE: &str = "a choice's default must be one of its options' values";

const A: StaticChoice = StaticChoice {
    value: "a",
    label: "A",
};

/// Fields that each break one of a field's rules, and the message that says so.
const BROKEN_FIELDS: &[(&str, StaticField, &str)] = &[
    (
        "a name outside the id rule",
        StaticField::bool("Period", "P", false),
        "a setting's name must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
    ),
    (
        "an empty label",
        StaticField::bool("b", "", false),
        "a field's label must be 1 to 256 bytes",
    ),
    (
        "an integer default below min",
        StaticField::int("n", "N", 0, 1..=5, 1),
        INT_RULE,
    ),
    (
        "an integer default above max",
        StaticField::int("n", "N", 6, 1..=5, 1),
        INT_RULE,
    ),
    (
        "an integer step of 0",
        StaticField::int("n", "N", 1, 1..=5, 0),
        INT_RULE,
    ),
    (
        "an f64 default below min",
        StaticField::f64("x", "X", -1.0, 0.0..=1.0, 0.1),
        F64_RULE,
    ),
    (
        "an f64 default above max",
        StaticField::f64("x", "X", 2.0, 0.0..=1.0, 0.1),
        F64_RULE,
    ),
    (
        "a NaN f64 default",
        StaticField::f64("x", "X", f64::NAN, 0.0..=1.0, 0.1),
        F64_RULE,
    ),
    (
        "an f64 step of 0",
        StaticField::f64("x", "X", 0.5, 0.0..=1.0, 0.0),
        F64_RULE,
    ),
    (
        "an infinite f64 step",
        StaticField::f64("x", "X", 0.5, 0.0..=1.0, f64::INFINITY),
        F64_RULE,
    ),
    (
        "a choice without options",
        StaticField::choice("c", "C", "a", &[]),
        CHOICE_DEFAULT_RULE,
    ),
    (
        "a default among no value",
        StaticField::choice("c", "C", "z", &[A]),
        CHOICE_DEFAULT_RULE,
    ),
    (
        "a choice's value used twice",
        StaticField::choice("c", "C", "a", &[A, A]),
        "each of a choice's values may be used once",
    ),
    (
        "an option without a label",
        StaticField::choice(
            "c",
            "C",
            "a",
            &[
                A,
                StaticChoice {
                    value: "b",
                    label: "",
                },
            ],
        ),
        "an option's label must be 1 to 256 bytes",
    ),
    (
        "a colour default that isn't one",
        StaticField::colour("c", "C", "orange"),
        "a colour's default must be a colour or a colour token",
    ),
    (
        "an empty column default",
        StaticField::column("c", "C", "", &[]),
        "a column's default must not be empty",
    ),
];

#[test]
fn check_refuses_a_field_that_breaks_a_rule() {
    for &(case, field, message) in BROKEN_FIELDS {
        let fields = Box::leak(Box::new([field]));
        assert_eq!(check_static(&one_group(fields)), Err(message), "{case}");
    }
    assert_eq!(
        check_static(&EVERY_KIND),
        Ok(()),
        "a schema that keeps every rule"
    );
}

const B: StaticField = StaticField::bool("b", "B", false);
const C: StaticField = StaticField::bool("c", "C", false);
/// Groups that break a rule, and the message that says so.
const BROKEN_GROUPS: &[(&str, &[StaticGroup], &str)] = &[
    (
        "an empty group label",
        &[StaticGroup::inputs("", &[B])],
        "a group's label must be 1 to 256 bytes",
    ),
    (
        "a group without fields",
        &[StaticGroup::inputs("G", &[])],
        "a group must have at least one field",
    ),
    (
        "a name used twice in a group",
        &[StaticGroup::inputs("G", &[B, C, B])],
        "each setting's name may be used once",
    ),
    (
        "a name used in two groups",
        &[
            StaticGroup::inputs("G", &[B]),
            StaticGroup::inputs("H", &[B]),
        ],
        "each setting's name may be used once",
    ),
];

#[test]
fn check_refuses_broken_groups_and_names_used_twice() {
    for &(case, groups, message) in BROKEN_GROUPS {
        assert_eq!(
            check_static(&StaticSettingsSchema::new(groups)),
            Err(message),
            "{case}"
        );
    }
    let apart = [
        StaticGroup::inputs("G", &[B]),
        StaticGroup::inputs("H", &[C]),
    ];
    let groups = Box::leak(Box::new(apart));
    assert_eq!(
        check_static(&StaticSettingsSchema::new(groups)),
        Ok(()),
        "two names in two groups"
    );
}

/// `n` bool fields named `f0`, `f1` and so on.
fn bools(n: usize) -> &'static [StaticField] {
    let fields = (0..n).map(|i| {
        let name: &'static str = String::leak(alloc::format!("f{i}"));
        StaticField::bool(name, "F", false)
    });
    Vec::leak(fields.collect())
}

/// A choice of `n` options with the values `o0`, `o1` and so on.
fn choice_of(n: usize) -> StaticField {
    let options = (0..n).map(|i| StaticChoice {
        value: String::leak(alloc::format!("o{i}")),
        label: "O",
    });
    StaticField::choice("c", "C", "o0", Vec::leak(options.collect()))
}

#[test]
fn check_keeps_the_decoders_limits() {
    let full = one_group(bools(MAX_FIELDS));
    assert_eq!(check_static(&full), Ok(()), "MAX_FIELDS fields");
    let bytes = write_static::<{ 64 * 1024 }>(&full);
    assert_eq!(
        decode(bytes.bytes.get(..bytes.len).unwrap()),
        Ok(full.to_schema()),
        "and the host reads them"
    );
    let (first, second) = bools(MAX_FIELDS + 1).split_at(MAX_FIELDS / 2);
    let groups = Box::leak(Box::new([
        StaticGroup::inputs("G", first),
        StaticGroup::inputs("H", second),
    ]));
    assert_eq!(
        check_static(&StaticSettingsSchema::new(groups)),
        Err("a settings schema may have at most 256 fields"),
        "one more, across two groups"
    );
    let options = Box::leak(Box::new([choice_of(MAX_OPTIONS)]));
    assert_eq!(
        check_static(&one_group(options)),
        Ok(()),
        "MAX_OPTIONS options"
    );
    let options = Box::leak(Box::new([choice_of(MAX_OPTIONS + 1)]));
    assert_eq!(
        check_static(&one_group(options)),
        Err("a choice may have at most 256 options"),
        "one more option"
    );
    let every_type = Box::leak(Box::new([StaticField::column(
        "c", "C", "close", EVERY_TYPE,
    )]));
    assert_eq!(
        check_static(&one_group(every_type)),
        Ok(()),
        "every column type"
    );
    let twice = &[ColumnType::F64, ColumnType::Str, ColumnType::F64];
    let twice = Box::leak(Box::new([StaticField::column("c", "C", "close", twice)]));
    assert_eq!(
        check_static(&one_group(twice)),
        Err("a column's types may list each type once"),
        "a column type twice"
    );
}

/// Writes a schema at settings version 1, with no presets or steps, of one input group, `G`,
/// holding one field, `f` labelled `F`, whose kind `write_kind` writes.
fn one_field(write_kind: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut bytes = Vec::new();
    encode::write_array_len(&mut bytes, 4).unwrap();
    encode::write_uint(&mut bytes, 1).unwrap();
    encode::write_array_len(&mut bytes, 1).unwrap();
    encode::write_array_len(&mut bytes, 3).unwrap();
    encode::write_str(&mut bytes, "G").unwrap();
    encode::write_uint(&mut bytes, 0).unwrap();
    encode::write_array_len(&mut bytes, 1).unwrap();
    encode::write_array_len(&mut bytes, 7).unwrap();
    encode::write_str(&mut bytes, "f").unwrap();
    encode::write_str(&mut bytes, "F").unwrap();
    write_kind(&mut bytes);
    write_field_tail(&mut bytes);
    write_no_presets_or_steps(&mut bytes);
    bytes
}

/// Writes what follows a field's kind: secondary, no help, no `when`, not local.
fn write_field_tail(bytes: &mut Vec<u8>) {
    encode::write_uint(bytes, 1).unwrap();
    encode::write_str(bytes, "").unwrap();
    encode::write_nil(bytes).unwrap();
    encode::write_bool(bytes, false).unwrap();
}

fn write_no_presets_or_steps(bytes: &mut Vec<u8>) {
    encode::write_array_len(bytes, 0).unwrap();
    encode::write_array_len(bytes, 0).unwrap();
}

/// The offset of the field's kind in [`one_field`]'s bytes.
const KIND_AT: usize = 13;
/// The offset of the kind's first field, past its array and its tag.
const IN_KIND: usize = KIND_AT + 2;

fn kind_tag(bytes: &mut Vec<u8>, len: u32, tag: u64) {
    encode::write_array_len(bytes, len).unwrap();
    encode::write_uint(bytes, tag).unwrap();
}

/// An integer with no slider or unit.
fn ints(bytes: &mut Vec<u8>, values: [i64; 4]) {
    kind_tag(bytes, 7, 0);
    for value in values {
        encode::write_sint(bytes, value).unwrap();
    }
    write_no_slider_or_unit(bytes);
}

/// An `f64` with no slider or unit.
fn f64s(bytes: &mut Vec<u8>, values: [f64; 4]) {
    kind_tag(bytes, 7, 1);
    for value in values {
        encode::write_f64(bytes, value).unwrap();
    }
    write_no_slider_or_unit(bytes);
}

fn write_no_slider_or_unit(bytes: &mut Vec<u8>) {
    encode::write_nil(bytes).unwrap();
    encode::write_str(bytes, "").unwrap();
}

fn str_kind(bytes: &mut Vec<u8>, tag: u64, default: &str) {
    kind_tag(bytes, 2, tag);
    encode::write_str(bytes, default).unwrap();
}

fn choice(bytes: &mut Vec<u8>, default: &str, options: &[(&str, &str)]) {
    kind_tag(bytes, 3, 4);
    encode::write_str(bytes, default).unwrap();
    encode::write_array_len(bytes, u32::try_from(options.len()).unwrap()).unwrap();
    for (value, label) in options {
        encode::write_array_len(bytes, 2).unwrap();
        encode::write_str(bytes, value).unwrap();
        encode::write_str(bytes, label).unwrap();
    }
}

fn column(bytes: &mut Vec<u8>, default: &str, types: &[u64]) {
    kind_tag(bytes, 3, 7);
    encode::write_str(bytes, default).unwrap();
    encode::write_array_len(bytes, u32::try_from(types.len()).unwrap()).unwrap();
    for &tag in types {
        encode::write_uint(bytes, tag).unwrap();
    }
}

type WriteKind = fn(&mut Vec<u8>);

const INT_LAYOUT: &str = "an integer field: min <= default <= max, and a step of at least 1";
const F64_LAYOUT: &str = "an f64 field: min <= default <= max, none NaN, and a finite step above 0";

/// Kinds that each break one rule, with the error and its offset in [`one_field`]'s bytes.
const BROKEN_KINDS: [(&str, WriteKind, &str, usize); 15] = [
    (
        "an integer default below min",
        |b| ints(b, [0, 1, 5, 1]),
        INT_LAYOUT,
        IN_KIND,
    ),
    (
        "an integer default above max",
        |b| ints(b, [6, 1, 5, 1]),
        INT_LAYOUT,
        IN_KIND,
    ),
    (
        "an integer step of 0",
        |b| ints(b, [1, 1, 5, 0]),
        INT_LAYOUT,
        IN_KIND,
    ),
    (
        "an f64 default below min",
        |b| f64s(b, [-1.0, 0.0, 1.0, 0.1]),
        F64_LAYOUT,
        IN_KIND,
    ),
    (
        "an f64 default above max",
        |b| f64s(b, [2.0, 0.0, 1.0, 0.1]),
        F64_LAYOUT,
        IN_KIND,
    ),
    (
        "a NaN f64 step",
        |b| f64s(b, [0.5, 0.0, 1.0, f64::NAN]),
        F64_LAYOUT,
        IN_KIND,
    ),
    (
        "an f64 step of 0",
        |b| f64s(b, [0.5, 0.0, 1.0, 0.0]),
        F64_LAYOUT,
        IN_KIND,
    ),
    (
        "a colour that isn't one",
        |b| str_kind(b, 5, "red"),
        "a colour's default: a colour or a colour token",
        IN_KIND,
    ),
    (
        "a line style that isn't one",
        |b| str_kind(b, 6, "wavy"),
        "a line style's default: `solid`, `dashed`, `dotted` or a dash token",
        IN_KIND,
    ),
    (
        "an empty column",
        |b| column(b, "", &[]),
        "a column's default: a str that isn't empty",
        IN_KIND,
    ),
    (
        "a column type past 4",
        |b| column(b, "close", &[5]),
        "a column type: 0 to 4",
        IN_KIND + 7,
    ),
    (
        "a choice's default not among its values",
        |b| choice(b, "z", &[("a", "A")]),
        "a choice's default: one of its options' values",
        IN_KIND,
    ),
    (
        "a choice's value used twice",
        |b| choice(b, "a", &[("a", "A"), ("a", "B")]),
        "an option: [value: str, label: str], with a value used once",
        IN_KIND + 8,
    ),
    (
        "an option without a label",
        |b| choice(b, "a", &[("a", "")]),
        "an option's label: a str of 1 to 256 bytes",
        IN_KIND + 6,
    ),
    (
        "an unknown kind",
        |b| str_kind(b, 8, "x"),
        "a field's kind: tag 0 to 7, with its fields",
        KIND_AT,
    ),
];

#[test]
fn decode_refuses_a_field_that_breaks_its_kinds_rules() {
    for (case, write, expected, at) in BROKEN_KINDS {
        assert_eq!(
            decode(&one_field(write)),
            Err(DecodeError::Malformed { expected, at }),
            "{case}"
        );
    }
}

/// Every column type, in the order of their tags.
const EVERY_TYPE: &[ColumnType] = &[
    ColumnType::F64,
    ColumnType::I64,
    ColumnType::Timestamp,
    ColumnType::Str,
    ColumnType::Bool,
];

/// A kind written by hand, the kind the host reads from it, and the same kind as a plugin
/// declares it.
type KindCase = (WriteKind, FieldKind, StaticField);

/// [`KindCase`]s of the kinds that aren't strs.
fn kinds_besides_strs() -> [KindCase; 3] {
    [
        (
            |b| ints(b, [-3, -10, -1, 2]),
            FieldKind::Int {
                default: -3,
                min: -10,
                max: -1,
                step: 2,
                slider: None,
                unit: String::new(),
            },
            StaticField::int("f", "F", -3, -10..=-1, 2),
        ),
        (
            |b| f64s(b, [0.5, 0.0, f64::INFINITY, 0.1]),
            FieldKind::F64 {
                default: 0.5,
                min: 0.0,
                max: f64::INFINITY,
                step: 0.1,
                slider: None,
                unit: String::new(),
            },
            StaticField::f64("f", "F", 0.5, 0.0..=f64::INFINITY, 0.1),
        ),
        (
            |b| {
                kind_tag(b, 2, 2);
                encode::write_bool(b, true).unwrap();
            },
            FieldKind::Bool { default: true },
            StaticField::bool("f", "F", true),
        ),
    ]
}

/// [`KindCase`]s of the kinds that are strs.
fn str_kinds() -> [KindCase; 5] {
    let text = String::from;
    let picks = vec![Choice {
        value: text("a"),
        label: text("A"),
    }];
    [
        (
            |b| str_kind(b, 3, ""),
            FieldKind::Text { default: text("") },
            StaticField::text("f", "F", ""),
        ),
        (
            |b| choice(b, "a", &[("a", "A")]),
            FieldKind::Choice {
                default: text("a"),
                options: picks,
            },
            StaticField::choice("f", "F", "a", &[A]),
        ),
        (
            |b| str_kind(b, 5, "#0000ff"),
            FieldKind::Colour {
                default: text("#0000ff"),
            },
            StaticField::colour("f", "F", "#0000ff"),
        ),
        (
            |b| str_kind(b, 6, "dotted"),
            FieldKind::LineStyle {
                default: text("dotted"),
            },
            StaticField::line_style("f", "F", LineStyle::Dotted),
        ),
        (
            |b| column(b, "volume", &[0, 1, 2, 3, 4]),
            FieldKind::Column {
                default: text("volume"),
                types: EVERY_TYPE.to_vec(),
            },
            StaticField::column("f", "F", "volume", EVERY_TYPE),
        ),
    ]
}

#[test]
fn each_kind_reads_from_its_bytes_and_matches_its_declaration() {
    for (write, kind, declared) in kinds_besides_strs().into_iter().chain(str_kinds()) {
        let bytes = one_field(write);
        let schema = decode(&bytes).unwrap();
        assert_eq!(schema.groups[0].fields[0].kind, kind, "decoded {kind:?}");
        let declared = one_group(Box::leak(Box::new([declared])));
        assert_eq!(declared.to_schema(), schema, "to_schema of {kind:?}");
        let written = write_static::<256>(&declared);
        assert_eq!(
            written.len,
            static_len(&declared),
            "encoded_len of {kind:?}"
        );
        let encoded = decode(&written.bytes[..written.len]);
        assert_eq!(encoded, Ok(schema), "the const encoding of {kind:?}");
    }
}

/// Groups of fields, each a label and its fields' names and labels.
type Groups<'a> = &'a [(&'a str, &'a [(&'a str, &'a str)])];

/// Writes a schema at settings version 1, with no presets or steps, with `groups`, each an
/// input group of a label and its fields' names and labels, where every field is a `bool`.
fn groups_of_bools(groups: Groups<'_>) -> Vec<u8> {
    let mut bytes = Vec::new();
    encode::write_array_len(&mut bytes, 4).unwrap();
    encode::write_uint(&mut bytes, 1).unwrap();
    encode::write_array_len(&mut bytes, u32::try_from(groups.len()).unwrap()).unwrap();
    for (label, fields) in groups {
        encode::write_array_len(&mut bytes, 3).unwrap();
        encode::write_str(&mut bytes, label).unwrap();
        encode::write_uint(&mut bytes, 0).unwrap();
        encode::write_array_len(&mut bytes, u32::try_from(fields.len()).unwrap()).unwrap();
        for (name, label) in *fields {
            encode::write_array_len(&mut bytes, 7).unwrap();
            encode::write_str(&mut bytes, name).unwrap();
            encode::write_str(&mut bytes, label).unwrap();
            kind_tag(&mut bytes, 2, 2);
            encode::write_bool(&mut bytes, false).unwrap();
            write_field_tail(&mut bytes);
        }
    }
    write_no_presets_or_steps(&mut bytes);
    bytes
}

#[test]
fn decode_refuses_broken_groups_and_fields() {
    let used_twice = "a field: one whose name no other field has";
    let cases: [(&str, Groups<'_>, &str, usize); 6] = [
        (
            "an empty group label",
            &[("", &[("a", "A")])],
            "a group's label: a str of 1 to 256 bytes",
            4,
        ),
        (
            "a group without fields",
            &[("G", &[])],
            "a group's fields: an array of at least one",
            7,
        ),
        (
            "a name outside the id rule",
            &[("G", &[("A", "A")])],
            "a setting's name: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
            9,
        ),
        (
            "an empty field label",
            &[("G", &[("a", "")])],
            "a field's label: a str of 1 to 256 bytes",
            11,
        ),
        (
            "a name used twice in a group",
            &[("G", &[("a", "A"), ("a", "B")])],
            used_twice,
            20,
        ),
        (
            "a name used in two groups",
            &[("G", &[("a", "A")]), ("H", &[("a", "B")])],
            used_twice,
            25,
        ),
    ];
    for (case, groups, expected, at) in cases {
        assert_eq!(
            decode(&groups_of_bools(groups)),
            Err(DecodeError::Malformed { expected, at }),
            "{case}"
        );
    }
    let mut trailing = groups_of_bools(&[]);
    trailing.push(0);
    assert_eq!(
        decode(&trailing),
        Err(DecodeError::TrailingBytes { at: 5 }),
        "one schema and nothing after it"
    );
    let apart = groups_of_bools(&[("G", &[("a", "A")]), ("H", &[("b", "B")])]);
    assert!(decode(&apart).is_ok(), "two names in two groups");
}

#[test]
fn defaults_hold_every_fields_default_and_fit_the_schema() {
    let schema = EVERY_KIND.to_schema();
    assert_eq!(schema.defaults(), defaults());
    assert_eq!(
        schema.check(&defaults()),
        Ok(()),
        "the defaults fit the schema"
    );
}

#[test]
fn fill_defaults_adds_only_what_is_missing() {
    let saved = Settings::new().with("period", 50_i64).with("title", "Slow");
    let filled = EVERY_KIND.to_schema().fill_defaults(saved);
    assert_eq!(
        filled,
        defaults().with("period", 50_i64).with("title", "Slow"),
        "the saved values stay, and the rest are defaults"
    );
}

fn invalid(name: &str, problem: Problem) -> InvalidSetting {
    InvalidSetting {
        name: name.into(),
        problem,
    }
}

#[test]
fn check_lists_every_setting_that_doesnt_fit() {
    let settings = defaults()
        .with("period", 0_i64)
        .with("offset", 1.5)
        .with("smooth", 1_i64)
        .with("colour", "#ff88")
        .with("line", "wavy")
        .with("average", "weighted")
        .with("column", "")
        .with("zebra", true)
        .with("apple", 1_i64);
    let offset_range = Problem::F64OutOfRange {
        min: f64::NEG_INFINITY,
        max: 1.0,
    };
    let expected = vec![
        invalid("column", Problem::NoColumn),
        invalid("period", Problem::IntOutOfRange { min: 1, max: 500 }),
        invalid("average", Problem::NotAnOption),
        invalid("offset", offset_range),
        invalid("smooth", Problem::WrongType { expected: "a bool" }),
        invalid("colour", Problem::NotAColour),
        invalid("line", Problem::NotALineStyle),
        invalid("apple", Problem::Unknown),
        invalid("zebra", Problem::Unknown),
    ];
    assert_eq!(
        EVERY_KIND.to_schema().check(&settings),
        Err(InvalidSettings { invalid: expected })
    );
}

#[test]
fn check_reports_missing_settings_and_wrong_types() {
    let schema = EVERY_KIND.to_schema();
    let wrong = |expected| Problem::WrongType { expected };
    let cases = [
        ("column", None, Problem::Missing),
        ("column", Some(Setting::Int(1)), wrong("a str")),
        ("period", Some(Setting::F64(20.0)), wrong("an integer")),
        ("offset", Some(Setting::Int(0)), wrong("an f64")),
        (
            "offset",
            Some(Setting::F64(f64::NAN)),
            Problem::F64OutOfRange {
                min: f64::NEG_INFINITY,
                max: 1.0,
            },
        ),
        ("smooth", Some(Setting::Str("yes".into())), wrong("a bool")),
        ("smooth", Some(Setting::F64(1.0)), wrong("a bool")),
        ("title", Some(Setting::Bool(true)), wrong("a str")),
        ("average", Some(Setting::F64(1.0)), wrong("a str")),
        ("colour", Some(Setting::Bool(false)), wrong("a str")),
        ("line", Some(Setting::Int(0)), wrong("a str")),
    ];
    for (name, value, problem) in cases {
        let field = schema.field(name).unwrap();
        assert_eq!(
            field.check(value.as_ref()),
            Err(problem),
            "{name} = {value:?}"
        );
    }
    assert_eq!(schema.field("zebra"), None, "no field has that name");
}

#[test]
fn check_accepts_values_at_the_limits() {
    let schema = EVERY_KIND.to_schema();
    let cases = [
        ("period", Setting::Int(1)),
        ("period", Setting::Int(500)),
        ("offset", Setting::F64(1.0)),
        ("offset", Setting::F64(-1e300)),
        ("average", Setting::Str("exponential".into())),
        ("colour", Setting::Str("#00FF0080".into())),
        ("line", Setting::Str("solid".into())),
        ("title", Setting::Str(String::new())),
        ("smooth", Setting::Bool(false)),
        ("column", Setting::Str("volume".into())),
    ];
    for (name, value) in cases {
        let field = schema.field(name).unwrap();
        assert_eq!(field.check(Some(&value)), Ok(()), "{name} = {value:?}");
    }
}

#[test]
fn errors_name_the_setting_and_say_what_is_wrong() {
    let both = InvalidSettings {
        invalid: vec![
            invalid("period", Problem::IntOutOfRange { min: 1, max: 500 }),
            invalid("zebra", Problem::Unknown),
        ],
    };
    assert_eq!(
        both.to_string(),
        "the setting `period` must be from 1 to 500; the setting `zebra` isn't in the schema"
    );
    let cases = [
        (Problem::Missing, "is missing"),
        (
            Problem::WrongType {
                expected: "an integer",
            },
            "must be an integer",
        ),
        (
            Problem::F64OutOfRange { min: 0.5, max: 2.0 },
            "must be from 0.5 to 2",
        ),
        (
            Problem::F64OutOfRange {
                min: 0.5,
                max: f64::INFINITY,
            },
            "must be at least 0.5",
        ),
        (
            Problem::F64OutOfRange {
                min: f64::NEG_INFINITY,
                max: 2.0,
            },
            "must be at most 2",
        ),
        (
            Problem::F64OutOfRange {
                min: f64::NEG_INFINITY,
                max: f64::INFINITY,
            },
            "must be a number",
        ),
        (Problem::NotAnOption, "must be one of its options"),
        (Problem::NotAColour, "must be a colour or a colour token"),
        (
            Problem::NotALineStyle,
            "must be `solid`, `dashed`, `dotted` or a dash token",
        ),
        (Problem::NoColumn, "must name a column"),
    ];
    for (problem, message) in cases {
        assert_eq!(problem.to_string(), message, "{problem:?}");
    }
}

#[test]
fn colours_read_with_or_without_alpha() {
    let cases = [
        ("#ff8800", Some([0xff, 0x88, 0x00, 0xff])),
        ("#Ff880080", Some([0xff, 0x88, 0x00, 0x80])),
        ("#0a1B2c", Some([0x0a, 0x1b, 0x2c, 0xff])),
        ("#09afAF", Some([0x09, 0xaf, 0xaf, 0xff])),
        ("ff8800", None),
        ("#ff880", None),
        ("#ff88000", None),
        ("#ff8800800", None),
        ("#ff88/0", None),
        ("#ff88:0", None),
        ("#ff88@0", None),
        ("#ff88G0", None),
        ("#ff88`0", None),
        ("#ff88g0", None),
        ("", None),
    ];
    for (colour, rgba) in cases {
        assert_eq!(colour_rgba(colour), rgba, "{colour}");
    }
}

#[test]
fn line_styles_have_names_that_read_back() {
    for style in LineStyle::ALL {
        assert_eq!(LineStyle::from_name(style.name()), Some(style), "{style:?}");
    }
    let names: Vec<&str> = LineStyle::ALL.iter().map(|style| style.name()).collect();
    assert_eq!(names, ["solid", "dashed", "dotted"]);
    assert_eq!(LineStyle::from_name("Solid"), None, "names are lowercase");
}

#[test]
fn unknown_lists_the_names_the_schema_lacks() {
    let settings = defaults().with("zebra", true).with("apple", 1_i64);
    let schema = EVERY_KIND.to_schema();
    let unknown: Vec<&str> = schema.unknown(&settings).collect();
    assert_eq!(unknown, ["apple", "zebra"]);
}

#[test]
fn check_static_keeps_labels_within_max_label_bytes() {
    let label = |bytes: usize| -> &'static str { Box::leak("a".repeat(bytes).into_boxed_str()) };
    let field = |bytes: usize| -> &'static [StaticField] {
        Box::leak(Box::new([StaticField::bool("b", label(bytes), false)]))
    };
    let option = |bytes: usize| -> &'static [StaticField] {
        let options = Box::leak(Box::new([StaticChoice {
            value: "a",
            label: label(bytes),
        }]));
        Box::leak(Box::new([StaticField::choice("c", "C", "a", options)]))
    };
    let group = |bytes: usize| {
        StaticSettingsSchema::new(Box::leak(Box::new([StaticGroup::inputs(
            label(bytes),
            field(1),
        )])))
    };
    assert_eq!(check_static(&one_group(field(MAX_LABEL))), Ok(()));
    assert_eq!(
        check_static(&one_group(field(MAX_LABEL + 1))),
        Err("a field's label must be 1 to 256 bytes")
    );
    assert_eq!(check_static(&one_group(option(MAX_LABEL))), Ok(()));
    assert_eq!(
        check_static(&one_group(option(MAX_LABEL + 1))),
        Err("an option's label must be 1 to 256 bytes")
    );
    assert_eq!(check_static(&group(MAX_LABEL)), Ok(()));
    assert_eq!(
        check_static(&group(MAX_LABEL + 1)),
        Err("a group's label must be 1 to 256 bytes")
    );
}

#[test]
fn f64_range_problem_formats_large_bounds_without_grouping() {
    let problem = Problem::F64OutOfRange {
        min: 1000.0,
        max: 2500.5,
    };
    assert_eq!(
        problem.to_string(),
        "must be from 1000 to 2500.5",
        "no thousands separators in range bounds"
    );
}

/// The default theme with `pattern` for the token `dash.series-2`.
fn theme_with(pattern: &str) -> Theme {
    let token = Token::Dash(DashToken::Series2);
    let mut layer = Layer::new("dash");
    layer.set(token, Value::parse_for(token.kind(), pattern).unwrap());
    Theme::default().with(layer)
}

#[test]
fn a_dash_token_shows_the_line_style_with_its_pattern() {
    for (pattern, shown) in [
        ("none", Some(LineStyle::Solid)),
        ("4 2", Some(LineStyle::Dashed)),
        ("0 2", Some(LineStyle::Dotted)),
        ("6 2 0 2", None),
    ] {
        let theme = theme_with(pattern);
        assert_eq!(
            line_style_shown("{dash.series-2}", &theme),
            shown,
            "{pattern}"
        );
    }
}

#[test]
fn a_named_line_style_shows_itself_whatever_the_theme() {
    for pattern in ["none", "4 2"] {
        let theme = theme_with(pattern);
        for style in LineStyle::ALL {
            assert_eq!(
                line_style_shown(style.name(), &theme),
                Some(style),
                "{style:?} where the theme's pattern is {pattern}"
            );
        }
    }
}

#[test]
fn a_value_without_a_pattern_shows_no_line_style() {
    let theme = theme_with("4 2");
    for value in ["{dash.series-9}", "{plugin/acme.plug/dash}", "wavy", ""] {
        assert_eq!(line_style_shown(value, &theme), None, "{value:?}");
    }
}

/// A schema of groups of the role with their fields: each a choice of `values` with `alias`.
fn choices(fields: &[(GroupRole, &str, &[&str])]) -> SettingsSchema {
    let group = |(at, &(role, alias, values)): (usize, &(GroupRole, &str, &[&str]))| Group {
        label: "Market".into(),
        role,
        fields: vec![Field {
            name: format!("choice{at}"),
            label: "Choice".into(),
            kind: FieldKind::Choice {
                default: values[0].into(),
                options: values
                    .iter()
                    .map(|&value| Choice {
                        value: value.into(),
                        label: value.into(),
                    })
                    .collect(),
            },
            importance: Importance::Primary,
            help: String::new(),
            when: None,
            local: false,
            aliases: vec!["bars".into(), alias.into()],
            keywords: Vec::new(),
        }],
    };
    SettingsSchema {
        groups: fields.iter().enumerate().map(group).collect(),
        ..SettingsSchema::default()
    }
}

#[test]
fn a_source_marks_its_timeframe_with_an_alias_on_one_choice_of_timeframes() {
    let inputs = GroupRole::Inputs;
    let marked = choices(&[
        (inputs, "market", &["spot", "perp"]),
        (inputs, TIMEFRAME_ALIAS, &["1m", "4h"]),
    ]);
    let name = marked.timeframe_field().map(|field| field.name.as_str());
    assert_eq!(name, Some("choice1"));
    assert!(marked.timeframes().eq(["1m", "4h"]));

    let intervals: &[&str] = &["1m", "4h"];
    for (schema, what) in [
        (SettingsSchema::default(), "no settings"),
        (choices(&[(inputs, "interval", intervals)]), "another alias"),
        (
            choices(&[(inputs, TIMEFRAME_ALIAS, &["1m", "60"])]),
            "a value of the source's own",
        ),
        (
            choices(&[(GroupRole::Style, TIMEFRAME_ALIAS, intervals)]),
            "a style",
        ),
        (
            choices(&[
                (inputs, TIMEFRAME_ALIAS, intervals),
                (inputs, TIMEFRAME_ALIAS, intervals),
            ]),
            "two of them",
        ),
    ] {
        assert_eq!(schema.timeframe_field(), None, "{what}");
        assert_eq!(schema.timeframes().count(), 0, "{what}");
    }

    let mut number = marked;
    number.groups[1].fields[0].kind = FieldKind::Text {
        default: "4h".into(),
    };
    assert_eq!(number.timeframe_field(), None, "not a choice");
}
