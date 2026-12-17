//! The settings schema as a plugin declares it in its source, and its encoding at compile
//! time.
//!
//! The declaration types are `achart-core`'s (ADR 0073), so a native series can declare its
//! schema; this module checks and encodes them.

use alloc::string::String;
use alloc::vec::Vec;

use achart_core::ColumnType;
pub use achart_core::settings::{
    LineStyle, StaticChoice, StaticField, StaticFieldKind, StaticGroup, StaticSettingsSchema,
};

use super::{
    BOOL, CHOICE, COLOUR, COLUMN, Choice, F64, Field, FieldKind, Group, INPUTS, INT, LINE_STYLE,
    MAX_FIELDS, MAX_LABEL, MAX_OPTIONS, SECONDARY, SettingsSchema, TEXT, colour_rgba, f64_fits,
    int_fits,
};
use crate::const_write::{ConstWriter, same_str};
use crate::data::type_tag;
use crate::manifest::valid_id;

/// Checks `schema` against the rules [`SettingsSchema::decode`] applies.
///
/// ```
/// use achart_abi::settings_schema::{StaticField, StaticGroup, StaticSettingsSchema, check_static};
/// use achart_core::ColumnType;
///
/// const SMA: StaticSettingsSchema = StaticSettingsSchema {
///     groups: &[StaticGroup {
///         label: "Inputs",
///         fields: &[
///             StaticField::column("column", "Source", "close", &[ColumnType::F64]),
///             StaticField::int("period", "Period", 20, 1..=500, 1),
///         ],
///     }],
/// };
/// assert_eq!(check_static(&SMA), Ok(()));
/// ```
///
/// # Errors
///
/// A message naming the first rule the schema breaks.
pub const fn check_static(schema: &StaticSettingsSchema) -> Result<(), &'static str> {
    // A `const fn` can't use `?` or `for`, so this and the functions below return errors by
    // hand and walk slices with `while let` and slice patterns.
    if field_count(schema.groups) > MAX_FIELDS {
        return Err(concat!(
            "a settings schema may have at most ",
            max_fields!(),
            " fields"
        ));
    }
    let mut groups = schema.groups;
    while let [group, later_groups @ ..] = groups {
        if !label_fits(group.label) {
            return Err(concat!(
                "a group's label must be 1 to ",
                max_label!(),
                " bytes"
            ));
        }
        if group.fields.is_empty() {
            return Err("a group must have at least one field");
        }
        let mut fields = group.fields;
        while let [field, later_fields @ ..] = fields {
            if let Err(message) = check_field(field) {
                return Err(message);
            }
            if name_in(field.name, later_fields) || name_in_groups(field.name, later_groups) {
                return Err("each setting's name may be used once");
            }
            fields = later_fields;
        }
        groups = later_groups;
    }
    Ok(())
}

/// The length of `schema` encoded, in bytes: the `N` that [`encode_static`] needs.
#[must_use]
pub const fn static_len(schema: &StaticSettingsSchema) -> usize {
    write_static::<0>(schema).len
}

/// Encodes `schema` in ADR 0062's layout, in `const`, for a plugin's
/// [`SECTION`](super::SECTION).
///
/// The layout's other parts are written at their defaults: settings version 1, input groups,
/// secondary fields with no help, `when`, slider or unit, none local, and no presets or steps.
/// Their builders come with #323.
///
/// # Errors
///
/// A message saying why: the schema fails [`check_static`], a str or list is longer than
/// `u32::MAX`, or `N` isn't [`static_len`].
pub const fn encode_static<const N: usize>(
    schema: &StaticSettingsSchema,
) -> Result<[u8; N], &'static str> {
    if let Err(message) = check_static(schema) {
        return Err(message);
    }
    let writer = write_static::<N>(schema);
    if writer.too_large {
        return Err("the settings schema has a str or list longer than u32::MAX");
    }
    if writer.len != N {
        return Err("N isn't the settings schema's encoded length");
    }
    Ok(writer.bytes)
}

/// Turns a declared [`StaticSettingsSchema`] into the [`SettingsSchema`] the host reads.
///
/// It is a trait, not a `From` impl, so the call reads `SETTINGS.to_schema()` as it did when it
/// was a method: `SettingsSchema::from(SETTINGS)` reads badly through the SDK, which calls the
/// declared schema `SettingsSchema` too.
pub trait ToSchema {
    /// The schema as the host reads it, for a plugin's native tests and for an app or a native
    /// series that declares its settings this way.
    #[must_use]
    fn to_schema(self) -> SettingsSchema;
}

impl ToSchema for StaticSettingsSchema {
    fn to_schema(self) -> SettingsSchema {
        let mut groups = Vec::with_capacity(self.groups.len());
        for &group in self.groups {
            groups.push(to_group(group));
        }
        SettingsSchema {
            groups,
            ..SettingsSchema::default()
        }
    }
}

/// Writes `[1, groups, [], []]`: settings version 1, with no presets or steps.
pub(super) const fn write_static<const N: usize>(schema: &StaticSettingsSchema) -> ConstWriter<N> {
    let mut writer = ConstWriter::new();
    write_static_into(&mut writer, schema);
    writer
}

/// Writes `[1, groups, [], []]` into `writer`, so a command's parameters schema can be embedded
/// directly in `achart.commands` (ADR 0075).
pub(crate) const fn write_static_into<const N: usize>(
    writer: &mut ConstWriter<N>,
    schema: &StaticSettingsSchema,
) {
    writer.array(4);
    writer.uint(1);
    writer.array(schema.groups.len());
    let mut groups = schema.groups;
    while let [group, rest @ ..] = groups {
        writer.array(3);
        writer.str(group.label);
        writer.uint(INPUTS);
        writer.array(group.fields.len());
        let mut fields = group.fields;
        while let [field, tail @ ..] = fields {
            write_field(writer, field);
            fields = tail;
        }
        groups = rest;
    }
    writer.array(0);
    writer.array(0);
}

fn to_group(group: StaticGroup) -> Group {
    let mut fields = Vec::with_capacity(group.fields.len());
    for &field in group.fields {
        fields.push(to_field(field));
    }
    Group::inputs(group.label.into(), fields)
}

fn to_field(field: StaticField) -> Field {
    Field::secondary(field.name.into(), field.label.into(), to_kind(field.kind))
}

fn to_kind(kind: StaticFieldKind) -> FieldKind {
    match kind {
        StaticFieldKind::Int {
            default,
            min,
            max,
            step,
        } => FieldKind::Int {
            default,
            min,
            max,
            step,
            slider: None,
            unit: String::new(),
        },
        StaticFieldKind::F64 {
            default,
            min,
            max,
            step,
        } => FieldKind::F64 {
            default,
            min,
            max,
            step,
            slider: None,
            unit: String::new(),
        },
        StaticFieldKind::Bool { default } => FieldKind::Bool { default },
        StaticFieldKind::Text { default } => FieldKind::Text {
            default: default.into(),
        },
        StaticFieldKind::Choice { default, options } => {
            let mut choices = Vec::with_capacity(options.len());
            for option in options {
                choices.push(Choice {
                    value: option.value.into(),
                    label: option.label.into(),
                });
            }
            FieldKind::Choice {
                default: default.into(),
                options: choices,
            }
        }
        StaticFieldKind::Colour { default } => FieldKind::Colour {
            default: default.into(),
        },
        StaticFieldKind::LineStyle { default } => FieldKind::LineStyle { default },
        StaticFieldKind::Column { default, types } => FieldKind::Column {
            default: default.into(),
            types: types.to_vec(),
        },
    }
}

/// Whether `label` has 1 to [`MAX_LABEL`] bytes, as the decoder requires.
const fn label_fits(label: &str) -> bool {
    !label.is_empty() && label.len() <= MAX_LABEL
}

/// Checks a field on its own, leaving out whether another field has its name.
const fn check_field(field: &StaticField) -> Result<(), &'static str> {
    if !valid_id(field.name) {
        return Err("a setting's name must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'");
    }
    if !label_fits(field.label) {
        return Err(concat!(
            "a field's label must be 1 to ",
            max_label!(),
            " bytes"
        ));
    }
    match field.kind {
        StaticFieldKind::Int {
            default,
            min,
            max,
            step,
        } if !int_fits(default, min, max, step) => {
            Err("an integer field needs min <= default <= max and a step of at least 1")
        }
        StaticFieldKind::F64 {
            default,
            min,
            max,
            step,
        } if !f64_fits(default, min, max, step) => Err(
            "an f64 field needs min <= default <= max, none of them NaN, and a finite step above 0",
        ),
        StaticFieldKind::Choice { default, options } => check_choice(default, options),
        StaticFieldKind::Colour { default } if colour_rgba(default).is_none() => {
            Err("a colour's default must be `#rrggbb` or `#rrggbbaa`")
        }
        StaticFieldKind::Column { default, .. } if default.is_empty() => {
            Err("a column's default must not be empty")
        }
        StaticFieldKind::Column { types, .. } if !types_once(types) => {
            Err("a column's types may list each type once")
        }
        StaticFieldKind::Int { .. }
        | StaticFieldKind::F64 { .. }
        | StaticFieldKind::Bool { .. }
        | StaticFieldKind::Text { .. }
        | StaticFieldKind::Colour { .. }
        | StaticFieldKind::LineStyle { .. }
        | StaticFieldKind::Column { .. } => Ok(()),
    }
}

const fn check_choice(default: &str, options: &[StaticChoice]) -> Result<(), &'static str> {
    if options.len() > MAX_OPTIONS {
        return Err(concat!(
            "a choice may have at most ",
            max_options!(),
            " options"
        ));
    }
    let mut default_found = false;
    let mut rest = options;
    while let [option, later @ ..] = rest {
        if !label_fits(option.label) {
            return Err(concat!(
                "an option's label must be 1 to ",
                max_label!(),
                " bytes"
            ));
        }
        let mut others = later;
        while let [other, tail @ ..] = others {
            if same_str(option.value, other.value) {
                return Err("each of a choice's values may be used once");
            }
            others = tail;
        }
        default_found = default_found || same_str(option.value, default);
        rest = later;
    }
    if default_found {
        Ok(())
    } else {
        Err("a choice's default must be one of its options' values")
    }
}

/// How many fields `groups` have together.
pub(crate) const fn field_count(groups: &[StaticGroup]) -> usize {
    let mut count: usize = 0;
    let mut rest = groups;
    while let [group, tail @ ..] = rest {
        count = count.saturating_add(group.fields.len());
        rest = tail;
    }
    count
}

/// Whether `types` lists no type twice.
const fn types_once(types: &[ColumnType]) -> bool {
    let mut rest = types;
    while let [column_type, tail @ ..] = rest {
        let mut others = tail;
        while let [other, later @ ..] = others {
            if type_tag(*column_type) == type_tag(*other) {
                return false;
            }
            others = later;
        }
        rest = tail;
    }
    true
}

/// Whether a field of `fields` is called `name`.
const fn name_in(name: &str, fields: &[StaticField]) -> bool {
    let mut rest = fields;
    while let [field, tail @ ..] = rest {
        if same_str(field.name, name) {
            return true;
        }
        rest = tail;
    }
    false
}

/// Whether a field of `groups` is called `name`.
const fn name_in_groups(name: &str, groups: &[StaticGroup]) -> bool {
    let mut rest = groups;
    while let [group, tail @ ..] = rest {
        if name_in(name, group.fields) {
            return true;
        }
        rest = tail;
    }
    false
}

/// Writes `[name, label, kind, 1, "", nil, false]`: a secondary field with no help or `when`,
/// which isn't local.
const fn write_field<const N: usize>(writer: &mut ConstWriter<N>, field: &StaticField) {
    writer.array(7);
    writer.str(field.name);
    writer.str(field.label);
    write_kind(writer, &field.kind);
    writer.uint(SECONDARY);
    writer.str("");
    writer.nil();
    writer.bool(false);
}

/// Writes a kind. A number has no slider and no unit.
const fn write_kind<const N: usize>(writer: &mut ConstWriter<N>, kind: &StaticFieldKind) {
    match *kind {
        StaticFieldKind::Int {
            default,
            min,
            max,
            step,
        } => {
            writer.array(7);
            writer.uint(INT);
            writer.int(default);
            writer.int(min);
            writer.int(max);
            writer.uint(step);
            writer.nil();
            writer.str("");
        }
        StaticFieldKind::F64 {
            default,
            min,
            max,
            step,
        } => {
            writer.array(7);
            writer.uint(F64);
            writer.f64(default);
            writer.f64(min);
            writer.f64(max);
            writer.f64(step);
            writer.nil();
            writer.str("");
        }
        StaticFieldKind::Bool { default } => {
            writer.array(2);
            writer.uint(BOOL);
            writer.bool(default);
        }
        StaticFieldKind::Text { default } => write_str_kind(writer, TEXT, default),
        StaticFieldKind::Choice { default, options } => write_choice(writer, default, options),
        StaticFieldKind::Colour { default } => write_str_kind(writer, COLOUR, default),
        StaticFieldKind::LineStyle { default } => {
            write_str_kind(writer, LINE_STYLE, default.name());
        }
        StaticFieldKind::Column { default, types } => write_column(writer, default, types),
    }
}

const fn write_choice<const N: usize>(
    writer: &mut ConstWriter<N>,
    default: &str,
    options: &[StaticChoice],
) {
    writer.array(3);
    writer.uint(CHOICE);
    writer.str(default);
    writer.array(options.len());
    let mut rest = options;
    while let [option, tail @ ..] = rest {
        writer.array(2);
        writer.str(option.value);
        writer.str(option.label);
        rest = tail;
    }
}

const fn write_column<const N: usize>(
    writer: &mut ConstWriter<N>,
    default: &str,
    types: &[ColumnType],
) {
    writer.array(3);
    writer.uint(COLUMN);
    writer.str(default);
    writer.array(types.len());
    let mut rest = types;
    while let [column_type, tail @ ..] = rest {
        writer.uint(type_tag(*column_type) as u64);
        rest = tail;
    }
}

/// Writes a kind whose only field is a str default.
const fn write_str_kind<const N: usize>(writer: &mut ConstWriter<N>, tag: u64, default: &str) {
    writer.array(2);
    writer.uint(tag);
    writer.str(default);
}
