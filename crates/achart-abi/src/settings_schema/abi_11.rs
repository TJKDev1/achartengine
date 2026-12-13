//! The decoder of ADR 0062's layout of the settings section, which the parent module's second
//! table gives.

use achart_core::ColumnType;
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::RangeInclusive;

use super::migration::same_setting;
use super::{
    EXPECTED_FIELD_LABEL, EXPECTED_FIELDS, EXPECTED_SETTING_NAME, EXPECTED_UNIQUE_NAME, Field,
    FieldKind, Group, GroupRole, Importance, Layout, OutOfRange, Preset, Rename, SettingsSchema,
    Slider, Step, Transform, ValuePair, When, malformed, name_taken, read_kind, read_label,
    read_name,
};
use crate::data::read_type;
use crate::read::Reader;
use crate::settings::read_setting;
use crate::{DecodeError, Setting, Settings};

// Each limit is a macro as well as a constant, so the error messages can name it with `concat!`,
// which takes literals only.
macro_rules! max_fields {
    () => {
        256
    };
}
macro_rules! max_options {
    () => {
        256
    };
}
macro_rules! max_presets {
    () => {
        64
    };
}
macro_rules! max_steps {
    () => {
        256
    };
}
macro_rules! column_types {
    () => {
        5
    };
}

/// How many fields a schema may have across its groups, how many values a preset may set, and
/// how many renames, transforms and resets a step may have, each.
pub const MAX_FIELDS: usize = max_fields!();

/// How many options a choice may have, values a `when` may list and pairs a value map may have.
pub const MAX_OPTIONS: usize = max_options!();

/// How many built-in presets a schema may have.
pub const MAX_PRESETS: usize = max_presets!();

/// How many steps a schema may have.
pub const MAX_STEPS: usize = max_steps!();

/// How many types a column field may list: each of [`ColumnType`]'s, once.
const COLUMN_TYPES: usize = column_types!();

/// Whether a schema may have style groups. A panel's may not, since its looks come from its
/// plugin tokens (ADR 0060); every other role's may.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StyleGroups {
    /// Groups of either role.
    Allowed,
    /// Input groups only.
    Refused,
}

// The tags of `GroupRole`'s variants.
const INPUTS: u64 = 0;
const STYLE: u64 = 1;

// The tags of `Importance`'s variants.
const PRIMARY: u64 = 0;
const SECONDARY: u64 = 1;
const ADVANCED: u64 = 2;

// The tags of `Transform`'s variants.
const VALUE_MAP: u64 = 0;
const LINEAR_MAP: u64 = 1;
const COPY: u64 = 2;

impl SettingsSchema {
    /// Decodes a settings section of ABI version 11's layout, which the
    /// [module's](crate::settings_schema) second table gives.
    ///
    /// A schema follows [`decode`](Self::decode)'s rules, and these:
    ///
    /// - Its settings version is from 1, and its steps lead to consecutive versions from 2 up,
    ///   the last to the schema's version.
    /// - A field's `when` names a bool or choice field earlier in the schema, and lists 1 to
    ///   [`MAX_OPTIONS`] different values that field can hold.
    /// - A slider range lies inside its field's limits with its minimum below its maximum, and
    ///   an `f64` one is finite.
    /// - A column's types list each type once.
    /// - A preset's name follows [`valid_id`](crate::manifest::valid_id)'s rule and no other
    ///   preset has it, its label isn't empty, and its values fit fields of input groups.
    /// - A linear map's factor and offset are finite, and no value matches two of a value map's
    ///   pairs ([`ValuePair::matches`](super::ValuePair::matches)), so `0.0` and `-0.0` can't
    ///   both be olds.
    /// - Every name in a step follows `valid_id`'s rule, and no two of a step's renames have the
    ///   same old name or the same new one.
    /// - With [`StyleGroups::Refused`], every group is an input group.
    /// - The lists stay within [`MAX_FIELDS`], [`MAX_OPTIONS`], [`MAX_PRESETS`] and
    ///   [`MAX_STEPS`].
    ///
    /// Colour and line-style defaults that name a token come with #324; until then ADR 0040's
    /// rules apply.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one schema that follows the layout and the
    /// rules.
    pub fn decode_abi_11(bytes: &[u8], style_groups: StyleGroups) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        reader.fields(4, "a settings schema: an array of 4")?;
        let version = read_version(&mut reader, 1, "a settings version: an integer from 1")?;
        let mut schema = Self {
            version,
            ..Self::default()
        };
        read_groups(&mut reader, &mut schema, style_groups)?;
        schema.presets = read_presets(&mut reader, &schema)?;
        schema.steps = read_steps(&mut reader, version)?;
        reader.end()?;
        Ok(schema)
    }
}

/// A settings version, from `min`.
fn read_version(
    reader: &mut Reader<'_>,
    min: u32,
    expected: &'static str,
) -> Result<u32, DecodeError> {
    let at = reader.at();
    let version =
        u32::try_from(reader.uint(expected)?).map_err(|_too_large| malformed(expected, at))?;
    if version < min {
        return Err(malformed(expected, at));
    }
    Ok(version)
}

fn read_groups(
    reader: &mut Reader<'_>,
    schema: &mut SettingsSchema,
    style_groups: StyleGroups,
) -> Result<(), DecodeError> {
    let len = reader.array("a settings schema's groups: an array")?;
    schema.groups = reader.vec_for(len);
    for _ in 0..len {
        let group = read_group(reader, schema, style_groups)?;
        schema.groups.push(group);
    }
    Ok(())
}

fn read_group(
    reader: &mut Reader<'_>,
    schema: &SettingsSchema,
    style_groups: StyleGroups,
) -> Result<Group, DecodeError> {
    const EXPECTED_AT_MOST: &str = concat!("a settings schema: at most ", max_fields!(), " fields");
    reader.fields(3, "a group: an array of 3")?;
    let label = read_label(reader, "a group's label: a str that isn't empty")?;
    let role = read_role(reader, style_groups)?;
    let at = reader.at();
    let len = reader.array(EXPECTED_FIELDS)?;
    if len == 0 {
        return Err(malformed(EXPECTED_FIELDS, at));
    }
    let mut group = Group {
        label,
        role,
        fields: reader.vec_for(len),
    };
    for _ in 0..len {
        let at = reader.at();
        if schema.fields().count() + group.fields.len() >= MAX_FIELDS {
            return Err(malformed(EXPECTED_AT_MOST, at));
        }
        let field = read_field(reader, schema, &group.fields)?;
        if name_taken(schema, &group.fields, &field.name) {
            return Err(malformed(EXPECTED_UNIQUE_NAME, at));
        }
        group.fields.push(field);
    }
    Ok(group)
}

fn read_role(reader: &mut Reader<'_>, style_groups: StyleGroups) -> Result<GroupRole, DecodeError> {
    const EXPECTED: &str = "a group's role: 0 for inputs or 1 for style";
    let at = reader.at();
    let role = match reader.uint(EXPECTED)? {
        INPUTS => GroupRole::Inputs,
        STYLE => GroupRole::Style,
        _ => return Err(malformed(EXPECTED, at)),
    };
    match (role, style_groups) {
        (GroupRole::Style, StyleGroups::Refused) => Err(malformed(
            "a panel's group: inputs, since a panel's looks come from its plugin tokens",
            at,
        )),
        (GroupRole::Inputs, StyleGroups::Allowed | StyleGroups::Refused)
        | (GroupRole::Style, StyleGroups::Allowed) => Ok(role),
    }
}

/// A field of the group being read, whose earlier fields are `group`.
fn read_field(
    reader: &mut Reader<'_>,
    schema: &SettingsSchema,
    group: &[Field],
) -> Result<Field, DecodeError> {
    reader.fields(7, "a field: an array of 7")?;
    Ok(Field {
        name: read_name(reader, EXPECTED_SETTING_NAME)?,
        label: read_label(reader, EXPECTED_FIELD_LABEL)?,
        kind: read_kind(reader, Layout::Abi11)?,
        importance: read_importance(reader)?,
        help: reader.str("a field's help: a str")?.into(),
        when: read_when(reader, schema, group)?,
        local: reader.bool("whether a field is local: a bool")?,
    })
}

fn read_importance(reader: &mut Reader<'_>) -> Result<Importance, DecodeError> {
    const EXPECTED: &str = "a field's importance: 0 for primary, 1 for secondary or 2 for advanced";
    let at = reader.at();
    match reader.uint(EXPECTED)? {
        PRIMARY => Ok(Importance::Primary),
        SECONDARY => Ok(Importance::Secondary),
        ADVANCED => Ok(Importance::Advanced),
        _ => Err(malformed(EXPECTED, at)),
    }
}

/// A field's `when`, which may name a field of `schema` or of `group`, the earlier fields of
/// the group being read.
fn read_when(
    reader: &mut Reader<'_>,
    schema: &SettingsSchema,
    group: &[Field],
) -> Result<Option<When>, DecodeError> {
    const EXPECTED: &str = "a field's `when`: nil, or [field: str, values: [value, ...]]";
    const EXPECTED_FIELD: &str = "a `when`'s field: a bool or choice field earlier in the schema";
    const EXPECTED_VALUES: &str = concat!("a `when`'s values: an array of 1 to ", max_options!());
    const EXPECTED_VALUE: &str = "a `when`'s value: one its field can hold, listed once";
    if reader.nil() {
        return Ok(None);
    }
    reader.fields(2, EXPECTED)?;
    let at = reader.at();
    let name = reader.str(EXPECTED_FIELD)?;
    let field = schema
        .fields()
        .chain(group)
        .find(|field| field.name == name)
        .filter(|field| can_be_depended_on(&field.kind))
        .ok_or_else(|| malformed(EXPECTED_FIELD, at))?;
    let len = read_len(reader, 1..=MAX_OPTIONS, EXPECTED_VALUES)?;
    let mut values: Vec<Setting> = reader.vec_for(len);
    for _ in 0..len {
        let at = reader.at();
        let value = read_setting(reader)?;
        let listed = values.iter().any(|other| same_setting(other, &value));
        if listed || field.check(Some(&value)).is_err() {
            return Err(malformed(EXPECTED_VALUE, at));
        }
        values.push(value);
    }
    Ok(Some(When {
        field: name.into(),
        values,
    }))
}

/// Whether a field of `kind` can be the one a `when` names: a bool or a choice.
const fn can_be_depended_on(kind: &FieldKind) -> bool {
    match kind {
        FieldKind::Bool { .. } | FieldKind::Choice { .. } => true,
        FieldKind::Int { .. }
        | FieldKind::F64 { .. }
        | FieldKind::Text { .. }
        | FieldKind::Colour { .. }
        | FieldKind::LineStyle { .. }
        | FieldKind::Column { .. } => false,
    }
}

/// An integer field's slider, which lies inside `min..=max`.
pub(super) fn read_int_slider(
    reader: &mut Reader<'_>,
    min: i64,
    max: i64,
) -> Result<Option<Slider<i64>>, DecodeError> {
    const EXPECTED: &str =
        "an integer's slider: nil, or [min, max] inside its limits with min below max";
    if reader.nil() {
        return Ok(None);
    }
    let at = reader.at();
    reader.fields(2, EXPECTED)?;
    let slider = Slider {
        min: reader.int(EXPECTED)?,
        max: reader.int(EXPECTED)?,
    };
    if slider_fits(&slider, min, max) {
        Ok(Some(slider))
    } else {
        Err(malformed(EXPECTED, at))
    }
}

/// An `f64` field's slider, which is finite and lies inside `min..=max`.
pub(super) fn read_f64_slider(
    reader: &mut Reader<'_>,
    min: f64,
    max: f64,
) -> Result<Option<Slider<f64>>, DecodeError> {
    const EXPECTED: &str =
        "an f64's slider: nil, or finite [min, max] inside its limits with min below max";
    if reader.nil() {
        return Ok(None);
    }
    let at = reader.at();
    reader.fields(2, EXPECTED)?;
    let slider = Slider {
        min: reader.f64(EXPECTED)?,
        max: reader.f64(EXPECTED)?,
    };
    // An infinite end would fit an open limit, but a slider can't put it anywhere.
    if slider.min.is_finite() && slider.max.is_finite() && slider_fits(&slider, min, max) {
        Ok(Some(slider))
    } else {
        Err(malformed(EXPECTED, at))
    }
}

/// Whether `slider` lies inside `min..=max` with its minimum below its maximum. A NaN anywhere
/// fails the comparisons.
fn slider_fits<T: PartialOrd + Copy>(slider: &Slider<T>, min: T, max: T) -> bool {
    min <= slider.min && slider.min < slider.max && slider.max <= max
}

pub(super) fn read_unit(reader: &mut Reader<'_>) -> Result<String, DecodeError> {
    Ok(reader.str("a number's unit: a str")?.into())
}

/// The length of a choice's options.
pub(super) fn read_options_len(reader: &mut Reader<'_>) -> Result<usize, DecodeError> {
    read_len(
        reader,
        0..=MAX_OPTIONS,
        concat!("a choice's options: an array of at most ", max_options!()),
    )
}

/// A column field's types, each listed once.
pub(super) fn read_column_types(reader: &mut Reader<'_>) -> Result<Vec<ColumnType>, DecodeError> {
    const EXPECTED: &str = concat!(
        "a column's types: an array of at most ",
        column_types!(),
        ", each type once"
    );
    let len = read_len(reader, 0..=COLUMN_TYPES, EXPECTED)?;
    let mut types = Vec::with_capacity(len);
    for _ in 0..len {
        let at = reader.at();
        let column_type = read_type(reader)?;
        if types.contains(&column_type) {
            return Err(malformed(EXPECTED, at));
        }
        types.push(column_type);
    }
    Ok(types)
}

fn read_presets(
    reader: &mut Reader<'_>,
    schema: &SettingsSchema,
) -> Result<Vec<Preset>, DecodeError> {
    let len = read_len(
        reader,
        0..=MAX_PRESETS,
        concat!("a schema's presets: an array of at most ", max_presets!()),
    )?;
    let mut presets: Vec<Preset> = reader.vec_for(len);
    for _ in 0..len {
        let at = reader.at();
        let preset = read_preset(reader, schema)?;
        if presets.iter().any(|other| other.name == preset.name) {
            return Err(malformed(
                "a preset: one whose name no other preset has",
                at,
            ));
        }
        presets.push(preset);
    }
    Ok(presets)
}

fn read_preset(reader: &mut Reader<'_>, schema: &SettingsSchema) -> Result<Preset, DecodeError> {
    const EXPECTED_VALUES: &str = concat!("a preset's values: a map of at most ", max_fields!());
    const EXPECTED_VALUE: &str = "a preset's value: one that fits an input field, set once";
    reader.fields(3, "a preset: an array of 3")?;
    let name = read_name(
        reader,
        "a preset's name: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
    )?;
    let label = read_label(reader, "a preset's label: a str that isn't empty")?;
    let at = reader.at();
    let len = reader.map(EXPECTED_VALUES)?;
    if len > MAX_FIELDS {
        return Err(malformed(EXPECTED_VALUES, at));
    }
    let mut values = Settings::new();
    for _ in 0..len {
        let at = reader.at();
        let field = reader.str(EXPECTED_VALUE)?;
        let value = read_setting(reader)?;
        let fits =
            input_field(schema, field).is_some_and(|input| input.check(Some(&value)).is_ok());
        if !fits || values.get(field).is_some() {
            return Err(malformed(EXPECTED_VALUE, at));
        }
        values = values.with(field, value);
    }
    Ok(Preset {
        name,
        label,
        values,
    })
}

/// The field called `name` if it is in an input group.
fn input_field<'a>(schema: &'a SettingsSchema, name: &str) -> Option<&'a Field> {
    schema
        .groups
        .iter()
        .filter(|group| group.role == GroupRole::Inputs)
        .flat_map(|group| &group.fields)
        .find(|field| field.name == name)
}

/// The steps, which lead to consecutive versions ending at `version`. An error points at the
/// first step that breaks the order, or at the last if it doesn't end at `version`.
fn read_steps(reader: &mut Reader<'_>, version: u32) -> Result<Vec<Step>, DecodeError> {
    const EXPECTED_STEPS: &str = concat!("a schema's steps: an array of at most ", max_steps!());
    let len = read_len(reader, 0..=MAX_STEPS, EXPECTED_STEPS)?;
    let mut steps: Vec<Step> = reader.vec_for(len);
    let mut last_at = reader.at();
    for _ in 0..len {
        last_at = reader.at();
        let step = read_step(reader)?;
        let follows = steps
            .last()
            .is_none_or(|before| before.to.checked_add(1) == Some(step.to));
        if !follows {
            return Err(malformed(
                "a step: one to the version after the step before it",
                last_at,
            ));
        }
        steps.push(step);
    }
    match steps.last() {
        Some(last) if last.to != version => Err(malformed(
            "the last step: one to the schema's version",
            last_at,
        )),
        Some(_) | None => Ok(steps),
    }
}

fn read_step(reader: &mut Reader<'_>) -> Result<Step, DecodeError> {
    reader.fields(4, "a step: an array of 4")?;
    Ok(Step {
        to: read_version(reader, 2, "a step's version: an integer from 2")?,
        renames: read_renames(reader)?,
        transforms: read_list(
            reader,
            0..=MAX_FIELDS,
            concat!("a step's transforms: an array of at most ", max_fields!()),
            read_transform,
        )?,
        resets: read_list(
            reader,
            0..=MAX_FIELDS,
            concat!("a step's resets: an array of at most ", max_fields!()),
            |reader| read_name(reader, EXPECTED_SETTING_NAME),
        )?,
    })
}

/// A step's renames, of which no two have the same old name or the same new one: a setting
/// can't go to two names, and two settings can't go to one.
fn read_renames(reader: &mut Reader<'_>) -> Result<Vec<Rename>, DecodeError> {
    const EXPECTED_RENAME: &str = "a rename: [old: str, new: str], with an old and a new name \
                                   used once in its step";
    let len = read_len(
        reader,
        0..=MAX_FIELDS,
        concat!("a step's renames: an array of at most ", max_fields!()),
    )?;
    let mut renames: Vec<Rename> = reader.vec_for(len);
    for _ in 0..len {
        let at = reader.at();
        let rename = read_rename(reader)?;
        let repeats = renames
            .iter()
            .any(|other| other.old == rename.old || other.new == rename.new);
        if repeats {
            return Err(malformed(EXPECTED_RENAME, at));
        }
        renames.push(rename);
    }
    Ok(renames)
}

fn read_rename(reader: &mut Reader<'_>) -> Result<Rename, DecodeError> {
    reader.fields(2, "a rename: [old: str, new: str]")?;
    Ok(Rename {
        old: read_name(reader, EXPECTED_SETTING_NAME)?,
        new: read_name(reader, EXPECTED_SETTING_NAME)?,
    })
}

fn read_transform(reader: &mut Reader<'_>) -> Result<Transform, DecodeError> {
    let at = reader.at();
    let len = reader.array("a transform: an array")?;
    let tag = reader.uint("a transform: tag 0 to 2")?;
    match (tag, len) {
        (VALUE_MAP, 3) => read_value_map(reader),
        (LINEAR_MAP, 5) => read_linear_map(reader),
        (COPY, 3) => Ok(Transform::Copy {
            field: read_name(reader, EXPECTED_SETTING_NAME)?,
            from: read_name(reader, EXPECTED_SETTING_NAME)?,
        }),
        _ => Err(malformed("a transform: tag 0 to 2, with its fields", at)),
    }
}

fn read_value_map(reader: &mut Reader<'_>) -> Result<Transform, DecodeError> {
    const EXPECTED_PAIR: &str = "a value map's pair: [old, new], with an old value used once";
    let field = read_name(reader, EXPECTED_SETTING_NAME)?;
    let len = read_len(
        reader,
        0..=MAX_OPTIONS,
        concat!("a value map's pairs: an array of at most ", max_options!()),
    )?;
    let mut pairs: Vec<ValuePair> = reader.vec_for(len);
    for _ in 0..len {
        let at = reader.at();
        reader.fields(2, EXPECTED_PAIR)?;
        let pair = ValuePair {
            old: read_setting(reader)?,
            new: read_setting(reader)?,
        };
        if pairs.iter().any(|other| other.matches(&pair.old)) {
            return Err(malformed(EXPECTED_PAIR, at));
        }
        pairs.push(pair);
    }
    Ok(Transform::ValueMap { field, pairs })
}

fn read_linear_map(reader: &mut Reader<'_>) -> Result<Transform, DecodeError> {
    let field = read_name(reader, EXPECTED_SETTING_NAME)?;
    let at = reader.at();
    let multiply = reader.f64("a linear map's multiply: an f64")?;
    let offset = reader.f64("a linear map's offset: an f64")?;
    if !(multiply.is_finite() && offset.is_finite()) {
        return Err(malformed("a linear map: a finite multiply and offset", at));
    }
    let out_of_range = if reader.bool("a linear map's clamp: a bool")? {
        OutOfRange::Clamp
    } else {
        OutOfRange::Reset
    };
    Ok(Transform::LinearMap {
        field,
        multiply,
        offset,
        out_of_range,
    })
}

/// An array whose items `read_item` reads, with a length in `allowed`.
fn read_list<'a, T>(
    reader: &mut Reader<'a>,
    allowed: RangeInclusive<usize>,
    expected: &'static str,
    mut read_item: impl FnMut(&mut Reader<'a>) -> Result<T, DecodeError>,
) -> Result<Vec<T>, DecodeError> {
    let len = read_len(reader, allowed, expected)?;
    let mut items = reader.vec_for(len);
    for _ in 0..len {
        items.push(read_item(reader)?);
    }
    Ok(items)
}

/// An array's length, which must be in `allowed`.
fn read_len(
    reader: &mut Reader<'_>,
    allowed: RangeInclusive<usize>,
    expected: &'static str,
) -> Result<usize, DecodeError> {
    let at = reader.at();
    let len = reader.array(expected)?;
    if allowed.contains(&len) {
        Ok(len)
    } else {
        Err(malformed(expected, at))
    }
}

#[cfg(test)]
mod tests;
