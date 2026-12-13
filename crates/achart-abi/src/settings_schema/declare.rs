//! The settings schema as a plugin declares it in its source, with lists a `const` can hold,
//! and its encoding at compile time.

use achart_core::ColumnType;
use alloc::string::String;
use core::ops::RangeInclusive;

use super::{
    BOOL, CHOICE, COLOUR, COLUMN, Choice, F64, Field, FieldKind, Group, INPUTS, INT, LINE_STYLE,
    LineStyle, MAX_FIELDS, MAX_OPTIONS, SECONDARY, SettingsSchema, TEXT, colour_rgba, f64_fits,
    int_fits,
};
use crate::const_write::{ConstWriter, same_str};
use crate::data::type_tag;
use crate::manifest::valid_id;

/// A [`SettingsSchema`] as a plugin declares it, which [`StaticSettingsSchema::encode`] turns
/// into the bytes of the plugin's [`SECTION`](super::SECTION) at compile time.
///
/// It declares groups and fields. The encoding has the rest of ADR 0062's layout at its
/// defaults: settings version 1, input groups, secondary fields with no help, `when`, slider or
/// unit, none local, and no presets or steps. Their builders come with #323.
///
/// ```
/// use achart_abi::settings_schema::{StaticField, StaticGroup, StaticSettingsSchema};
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
/// assert_eq!(SMA.check(), Ok(()));
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StaticSettingsSchema {
    /// [`SettingsSchema::groups`].
    pub groups: &'static [StaticGroup],
}

/// A [`Group`] as a plugin declares it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StaticGroup {
    /// [`Group::label`].
    pub label: &'static str,
    /// [`Group::fields`].
    pub fields: &'static [StaticField],
}

/// A [`Field`] as a plugin declares it. The functions below build each kind.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StaticField {
    /// [`Field::name`].
    pub name: &'static str,
    /// [`Field::label`].
    pub label: &'static str,
    /// [`Field::kind`].
    pub kind: StaticFieldKind,
}

/// A [`FieldKind`] as a plugin declares it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StaticFieldKind {
    /// [`FieldKind::Int`].
    Int {
        /// The default.
        default: i64,
        /// The smallest value.
        min: i64,
        /// The largest value.
        max: i64,
        /// The step.
        step: u64,
    },
    /// [`FieldKind::F64`].
    F64 {
        /// The default.
        default: f64,
        /// The smallest value.
        min: f64,
        /// The largest value.
        max: f64,
        /// The step.
        step: f64,
    },
    /// [`FieldKind::Bool`].
    Bool {
        /// The default.
        default: bool,
    },
    /// [`FieldKind::Text`].
    Text {
        /// The default.
        default: &'static str,
    },
    /// [`FieldKind::Choice`].
    Choice {
        /// The default.
        default: &'static str,
        /// The options.
        options: &'static [StaticChoice],
    },
    /// [`FieldKind::Colour`].
    Colour {
        /// The default.
        default: &'static str,
    },
    /// [`FieldKind::LineStyle`].
    LineStyle {
        /// The default.
        default: LineStyle,
    },
    /// [`FieldKind::Column`].
    Column {
        /// The default.
        default: &'static str,
        /// The column types a form offers, or every type if empty.
        types: &'static [ColumnType],
    },
}

/// A [`Choice`] as a plugin declares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticChoice {
    /// [`Choice::value`].
    pub value: &'static str,
    /// [`Choice::label`].
    pub label: &'static str,
}

impl StaticField {
    /// An integer setting in `range`, which a form changes by `step`.
    #[must_use]
    pub const fn int(
        name: &'static str,
        label: &'static str,
        default: i64,
        range: RangeInclusive<i64>,
        step: u64,
    ) -> Self {
        let kind = StaticFieldKind::Int {
            default,
            min: *range.start(),
            max: *range.end(),
            step,
        };
        Self { name, label, kind }
    }

    /// An `f64` setting in `range`, which a form changes by `step`.
    #[must_use]
    pub const fn f64(
        name: &'static str,
        label: &'static str,
        default: f64,
        range: RangeInclusive<f64>,
        step: f64,
    ) -> Self {
        let kind = StaticFieldKind::F64 {
            default,
            min: *range.start(),
            max: *range.end(),
            step,
        };
        Self { name, label, kind }
    }

    /// A `bool` setting.
    #[must_use]
    pub const fn bool(name: &'static str, label: &'static str, default: bool) -> Self {
        let kind = StaticFieldKind::Bool { default };
        Self { name, label, kind }
    }

    /// A setting of any text.
    #[must_use]
    pub const fn text(name: &'static str, label: &'static str, default: &'static str) -> Self {
        let kind = StaticFieldKind::Text { default };
        Self { name, label, kind }
    }

    /// A setting that is one of `options`' values.
    #[must_use]
    pub const fn choice(
        name: &'static str,
        label: &'static str,
        default: &'static str,
        options: &'static [StaticChoice],
    ) -> Self {
        let kind = StaticFieldKind::Choice { default, options };
        Self { name, label, kind }
    }

    /// A colour setting, `#rrggbb` or `#rrggbbaa`.
    #[must_use]
    pub const fn colour(name: &'static str, label: &'static str, default: &'static str) -> Self {
        let kind = StaticFieldKind::Colour { default };
        Self { name, label, kind }
    }

    /// A line style setting.
    #[must_use]
    pub const fn line_style(name: &'static str, label: &'static str, default: LineStyle) -> Self {
        let kind = StaticFieldKind::LineStyle { default };
        Self { name, label, kind }
    }

    /// A setting that names a column of the node's input, of one of `types`, or of any type if
    /// `types` is empty.
    #[must_use]
    pub const fn column(
        name: &'static str,
        label: &'static str,
        default: &'static str,
        types: &'static [ColumnType],
    ) -> Self {
        let kind = StaticFieldKind::Column { default, types };
        Self { name, label, kind }
    }
}

impl StaticSettingsSchema {
    /// Checks the schema against the rules [`SettingsSchema::decode`] applies.
    ///
    /// # Errors
    ///
    /// A message naming the first rule the schema breaks.
    pub const fn check(&self) -> Result<(), &'static str> {
        // A `const fn` can't use `?` or `for`, so this and the functions below return errors by
        // hand and walk slices with `while let` and slice patterns.
        if field_count(self.groups) > MAX_FIELDS {
            return Err(concat!(
                "a settings schema may have at most ",
                max_fields!(),
                " fields"
            ));
        }
        let mut groups = self.groups;
        while let [group, later_groups @ ..] = groups {
            if group.label.is_empty() {
                return Err("a group's label must not be empty");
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

    /// The length of the encoded schema in bytes, the `N` that [`StaticSettingsSchema::encode`]
    /// needs.
    #[must_use]
    pub const fn encoded_len(&self) -> usize {
        self.write::<0>().len
    }

    /// Encodes the schema, in `const`.
    ///
    /// # Errors
    ///
    /// A message saying why: the schema fails [`StaticSettingsSchema::check`], a str or list is
    /// longer than `u32::MAX`, or `N` isn't [`StaticSettingsSchema::encoded_len`].
    pub const fn encode<const N: usize>(&self) -> Result<[u8; N], &'static str> {
        if let Err(message) = self.check() {
            return Err(message);
        }
        let writer = self.write::<N>();
        if writer.too_large {
            return Err("the settings schema has a str or list longer than u32::MAX");
        }
        if writer.len != N {
            return Err("N isn't the settings schema's encoded length");
        }
        Ok(writer.bytes)
    }

    /// The schema as the host reads it, for a plugin's native tests and for an app that
    /// declares the settings of its own nodes this way.
    #[must_use]
    pub fn to_schema(self) -> SettingsSchema {
        SettingsSchema {
            groups: self
                .groups
                .iter()
                .copied()
                .map(StaticGroup::to_group)
                .collect(),
            ..SettingsSchema::default()
        }
    }

    /// Writes `[1, groups, [], []]`: settings version 1, with no presets or steps.
    pub(super) const fn write<const N: usize>(&self) -> ConstWriter<N> {
        let mut writer = ConstWriter::new();
        writer.array(4);
        writer.uint(1);
        writer.array(self.groups.len());
        let mut groups = self.groups;
        while let [group, rest @ ..] = groups {
            writer.array(3);
            writer.str(group.label);
            writer.uint(INPUTS);
            writer.array(group.fields.len());
            let mut fields = group.fields;
            while let [field, tail @ ..] = fields {
                write_field(&mut writer, field);
                fields = tail;
            }
            groups = rest;
        }
        writer.array(0);
        writer.array(0);
        writer
    }
}

impl StaticGroup {
    fn to_group(self) -> Group {
        let fields = self.fields.iter().copied().map(StaticField::to_field);
        Group::inputs(self.label.into(), fields.collect())
    }
}

impl StaticField {
    fn to_field(self) -> Field {
        Field::secondary(self.name.into(), self.label.into(), self.kind.to_kind())
    }
}

impl StaticFieldKind {
    fn to_kind(self) -> FieldKind {
        match self {
            Self::Int {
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
            Self::F64 {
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
            Self::Bool { default } => FieldKind::Bool { default },
            Self::Text { default } => FieldKind::Text {
                default: default.into(),
            },
            Self::Choice { default, options } => FieldKind::Choice {
                default: default.into(),
                options: options
                    .iter()
                    .map(|option| Choice {
                        value: option.value.into(),
                        label: option.label.into(),
                    })
                    .collect(),
            },
            Self::Colour { default } => FieldKind::Colour {
                default: default.into(),
            },
            Self::LineStyle { default } => FieldKind::LineStyle { default },
            Self::Column { default, types } => FieldKind::Column {
                default: default.into(),
                types: types.to_vec(),
            },
        }
    }
}

/// Checks a field on its own, leaving out whether another field has its name.
const fn check_field(field: &StaticField) -> Result<(), &'static str> {
    if !valid_id(field.name) {
        return Err("a setting's name must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'");
    }
    if field.label.is_empty() {
        return Err("a field's label must not be empty");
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
        if option.label.is_empty() {
            return Err("an option's label must not be empty");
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
const fn field_count(groups: &[StaticGroup]) -> usize {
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
