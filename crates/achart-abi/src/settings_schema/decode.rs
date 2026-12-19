//! The decoder of the settings section, in ADR 0062's layout, which the parent module's table
//! gives.

use achart_core::ColumnType;
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::RangeInclusive;

use super::migration::same_setting;
use super::token::{valid_colour_runtime, valid_line_style};
use super::{
    ADVANCED, BOOL, CHOICE, COLOUR, COLUMN, COPY, Choice, F64, Field, FieldKind, Group, GroupRole,
    INPUTS, INT, Importance, LINE_STYLE, LINEAR_MAP, OutOfRange, PRIMARY, Preset, Rename,
    SECONDARY, STYLE, SettingsSchema, Slider, Step, TEXT, Transform, VALUE_MAP, ValuePair, When,
    f64_fits, int_fits,
};
use crate::commands::{
    MAX_ALIAS_BYTES, MAX_ALIASES, MAX_KEYWORD_BYTES, MAX_KEYWORDS, TermLimits, read_terms,
};
use crate::data::read_type;
use crate::manifest::valid_id;
use crate::read::Reader;
use crate::settings::read_setting;
use crate::{DecodeError, Setting, Settings};

/// How many fields a schema may have across its groups, how many values a preset may set, and
/// how many renames, transforms and resets a step may have, each.
pub const MAX_FIELDS: usize = max_fields!();

/// How many options a choice may have, values a `when` may list and pairs a value map may have.
pub const MAX_OPTIONS: usize = max_options!();

/// How many built-in presets a schema may have.
pub const MAX_PRESETS: usize = max_presets!();

/// How many steps a schema may have.
pub const MAX_STEPS: usize = max_steps!();

/// How many bytes a group's, field's, option's or preset's label may have. It is far more than
/// a label needs, and keeps a form that lays its labels out on every frame quick.
pub const MAX_LABEL: usize = max_label!();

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

/// Limits a caller of [`read_schema`] imposes beyond the base schema rules.
#[derive(Clone, Copy)]
pub(crate) struct SchemaLimits<'a> {
    /// Whether style groups are allowed.
    pub(crate) style_groups: StyleGroups,
    /// Error message when a style group is refused.
    pub(crate) refused_style: &'static str,
    /// How many fields the schema may hold across all groups.
    pub(crate) max_fields: usize,
    /// Error message when a schema has more than `max_fields` fields.
    pub(crate) too_many_fields: &'static str,
    /// The plugin whose `{plugin/<plugin>/<token>}` defaults and presets are accepted, if any.
    pub(crate) plugin: Option<&'a str>,
}

impl<'a> SchemaLimits<'a> {
    /// The limits of a plugin's `achart.settings` section.
    const fn settings(style_groups: StyleGroups, plugin: Option<&'a str>) -> Self {
        Self {
            style_groups,
            refused_style: "a panel's group: inputs, since a panel's looks come from its plugin tokens",
            max_fields: MAX_FIELDS,
            too_many_fields: concat!("a settings schema: at most ", max_fields!(), " fields"),
            plugin,
        }
    }
}

impl SettingsSchema {
    /// Decodes the contents of a plugin's [`SECTION`](super::SECTION), whose layout the
    /// [module](crate::settings_schema) gives.
    ///
    /// A schema follows these rules, which [`check_static`](super::check_static) applies at
    /// compile time too.
    ///
    /// - Every group has a label and at least one field.
    /// - Every label, of a group, field, option or preset, is 1 to [`MAX_LABEL`] bytes.
    /// - Every field has a label and a name that follows [`valid_id`]'s
    ///   rule and no other field uses.
    /// - An integer's or `f64`'s default is from its min to its max, and none of them is NaN. An
    ///   integer's step is at least 1, and an `f64`'s is finite and above 0.
    /// - A choice's options have labels and values used once, and its default is one of the
    ///   values.
    /// - A colour's default is hex, CSS `oklch(...)`, a non-host-only engine colour token, or
    ///   (with [`decode_for`](Self::decode_for)) the plugin's own token `{plugin/<plugin>/<token>}`.
    /// - A line style's default is `solid`, `dashed`, `dotted`, an engine dash token, or (with
    ///   [`decode_for`](Self::decode_for)) the plugin's own token.
    /// - A column's default isn't empty.
    /// - Its settings version is from 1, and its steps lead to consecutive versions from 2 up,
    ///   the last to the schema's version.
    /// - A field's `when` names a bool or choice field earlier in the schema, and lists 1 to
    ///   [`MAX_OPTIONS`] different values that field can hold.
    /// - A slider range lies inside its field's limits with its minimum below its maximum, and
    ///   an `f64` one is finite.
    /// - A column's types list each type once.
    /// - A preset's name follows `valid_id`'s rule and no other preset has it, its label isn't
    ///   empty, and its values fit fields of input groups.
    /// - A linear map's factor and offset are finite, and no value matches two of a value map's
    ///   pairs ([`ValuePair::matches`](super::ValuePair::matches)), so `0.0` and `-0.0` can't
    ///   both be olds.
    /// - Every name in a step follows `valid_id`'s rule, and no two of a step's renames have the
    ///   same old name or the same new one.
    /// - With [`StyleGroups::Refused`], every group is an input group.
    /// - The lists stay within [`MAX_FIELDS`], [`MAX_OPTIONS`], [`MAX_PRESETS`] and
    ///   [`MAX_STEPS`].
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one schema that follows the layout and the
    /// rules.
    pub fn decode(bytes: &[u8], style_groups: StyleGroups) -> Result<Self, DecodeError> {
        Self::decode_for(bytes, style_groups, None)
    }

    /// As [`decode`](Self::decode), accepting `plugin`'s own tokens `{plugin/<plugin>/<token>}`
    /// in colour and line-style defaults and presets when `plugin` is `Some`.
    ///
    /// # Errors
    ///
    /// As [`decode`](Self::decode).
    pub fn decode_for(
        bytes: &[u8],
        style_groups: StyleGroups,
        plugin: Option<&str>,
    ) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        let schema = read_schema(&mut reader, SchemaLimits::settings(style_groups, plugin))?;
        reader.end()?;
        Ok(schema)
    }
}

/// Reads one settings schema from `reader` under `limits`, without checking for trailing bytes,
/// so a command's parameters schema can share the decoder (ADR 0075).
pub(crate) fn read_schema(
    reader: &mut Reader<'_>,
    limits: SchemaLimits<'_>,
) -> Result<SettingsSchema, DecodeError> {
    reader.fields(4, "a settings schema: an array of 4")?;
    let version = read_version(reader, 1, "a settings version: an integer from 1")?;
    let mut schema = SettingsSchema {
        version,
        ..SettingsSchema::default()
    };
    read_groups(reader, &mut schema, limits)?;
    schema.presets = read_presets(reader, &schema, limits.plugin)?;
    schema.steps = read_steps(reader, version)?;
    Ok(schema)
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
    limits: SchemaLimits<'_>,
) -> Result<(), DecodeError> {
    let len = reader.array("a settings schema's groups: an array")?;
    schema.groups = reader.vec_for(len);
    for _ in 0..len {
        let group = read_group(reader, schema, limits)?;
        schema.groups.push(group);
    }
    Ok(())
}

fn read_group(
    reader: &mut Reader<'_>,
    schema: &SettingsSchema,
    limits: SchemaLimits<'_>,
) -> Result<Group, DecodeError> {
    reader.fields(3, "a group: an array of 3")?;
    let label = read_label(
        reader,
        concat!("a group's label: a str of 1 to ", max_label!(), " bytes"),
    )?;
    let role = read_role(reader, limits)?;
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
        if schema.fields().count() + group.fields.len() >= limits.max_fields {
            return Err(malformed(limits.too_many_fields, at));
        }
        let field = read_field(reader, schema, &group.fields, limits.plugin)?;
        if name_taken(schema, &group.fields, &field.name) {
            return Err(malformed(EXPECTED_UNIQUE_NAME, at));
        }
        group.fields.push(field);
    }
    Ok(group)
}

fn read_role(reader: &mut Reader<'_>, limits: SchemaLimits<'_>) -> Result<GroupRole, DecodeError> {
    const EXPECTED: &str = "a group's role: 0 for inputs or 1 for style";
    let at = reader.at();
    let role = match reader.uint(EXPECTED)? {
        INPUTS => GroupRole::Inputs,
        STYLE => GroupRole::Style,
        _ => return Err(malformed(EXPECTED, at)),
    };
    match (role, limits.style_groups) {
        (GroupRole::Style, StyleGroups::Refused) => Err(malformed(limits.refused_style, at)),
        (GroupRole::Inputs, StyleGroups::Allowed | StyleGroups::Refused)
        | (GroupRole::Style, StyleGroups::Allowed) => Ok(role),
    }
}

/// A field of the group being read, whose earlier fields are `group`.
fn read_field(
    reader: &mut Reader<'_>,
    schema: &SettingsSchema,
    group: &[Field],
    plugin: Option<&str>,
) -> Result<Field, DecodeError> {
    const EXPECTED: &str = "a field: an array of 7, or of 9 with aliases and keywords";
    const EXPECTED_TERMS: &str = "a field of 9: at least one alias or keyword";
    let at = reader.at();
    let with_terms = match reader.array(EXPECTED)? {
        7 => false,
        9 => true,
        _ => return Err(malformed(EXPECTED, at)),
    };
    let mut field = Field {
        name: read_name(reader, EXPECTED_SETTING_NAME)?,
        label: read_label(reader, EXPECTED_FIELD_LABEL)?,
        kind: read_kind(reader, plugin)?,
        importance: read_importance(reader)?,
        help: reader.str("a field's help: a str")?.into(),
        when: read_when(reader, schema, group)?,
        local: reader.bool("whether a field is local: a bool")?,
        aliases: Vec::new(),
        keywords: Vec::new(),
    };
    if with_terms {
        let terms_at = reader.at();
        field.aliases = read_terms(reader, &ALIAS_LIMITS)?;
        field.keywords = read_terms(reader, &KEYWORD_LIMITS)?;
        // One encoding for each schema: a field without terms is 7 values.
        if field.aliases.is_empty() && field.keywords.is_empty() {
            return Err(malformed(EXPECTED_TERMS, terms_at));
        }
    }
    Ok(field)
}

const ALIAS_LIMITS: TermLimits = TermLimits {
    max_count: MAX_ALIASES,
    max_bytes: MAX_ALIAS_BYTES,
    expected_list: "a field's aliases: an array of at most 4",
    expected_item: "a field's alias: a str of 1 to 32 bytes",
};

const KEYWORD_LIMITS: TermLimits = TermLimits {
    max_count: MAX_KEYWORDS,
    max_bytes: MAX_KEYWORD_BYTES,
    expected_list: "a field's keywords: an array of at most 8",
    expected_item: "a field's keyword: a str of 1 to 32 bytes",
};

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

const EXPECTED_FIELDS: &str = "a group's fields: an array of at least one";
const EXPECTED_UNIQUE_NAME: &str = "a field: one whose name no other field has";

/// Whether a field of `schema`, or of `group`, the group being read, is called `name`.
fn name_taken(schema: &SettingsSchema, group: &[Field], name: &str) -> bool {
    schema.fields().chain(group).any(|field| field.name == name)
}

const EXPECTED_SETTING_NAME: &str = "a setting's name: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'";
const EXPECTED_FIELD_LABEL: &str =
    concat!("a field's label: a str of 1 to ", max_label!(), " bytes");

/// A str that follows [`valid_id`]'s rule, such as a setting's or a preset's name.
fn read_name(reader: &mut Reader<'_>, expected: &'static str) -> Result<String, DecodeError> {
    let at = reader.at();
    let name = reader.str(expected)?;
    if !valid_id(name) {
        return Err(malformed(expected, at));
    }
    Ok(name.into())
}

fn read_kind(reader: &mut Reader<'_>, plugin: Option<&str>) -> Result<FieldKind, DecodeError> {
    let at = reader.at();
    let fields = reader.array("a field's kind: an array")?;
    let tag = reader.uint("a field's kind: tag 0 to 7")?;
    match (tag, fields) {
        (INT, 7) => read_int(reader),
        (F64, 7) => read_f64(reader),
        (BOOL, 2) => Ok(FieldKind::Bool {
            default: reader.bool("a bool's default: a bool")?,
        }),
        (TEXT, 2) => Ok(FieldKind::Text {
            default: reader.str("a text's default: a str")?.into(),
        }),
        (CHOICE, 3) => read_choice(reader),
        (COLOUR, 2) => read_colour(reader, plugin),
        (LINE_STYLE, 2) => read_line_style(reader, plugin),
        (COLUMN, 3) => read_column(reader),
        _ => Err(malformed("a field's kind: tag 0 to 7, with its fields", at)),
    }
}

fn read_int(reader: &mut Reader<'_>) -> Result<FieldKind, DecodeError> {
    let at = reader.at();
    let default = reader.int("an integer's default: an integer")?;
    let min = reader.int("an integer's min: an integer")?;
    let max = reader.int("an integer's max: an integer")?;
    let step = reader.uint("an integer's step: an integer above 0")?;
    if !int_fits(default, min, max, step) {
        return Err(malformed(
            "an integer field: min <= default <= max, and a step of at least 1",
            at,
        ));
    }
    let slider = read_int_slider(reader, min, max)?;
    let unit = read_unit(reader)?;
    Ok(FieldKind::Int {
        default,
        min,
        max,
        step,
        slider,
        unit,
    })
}

fn read_f64(reader: &mut Reader<'_>) -> Result<FieldKind, DecodeError> {
    let at = reader.at();
    let default = reader.f64("an f64's default: an f64")?;
    let min = reader.f64("an f64's min: an f64")?;
    let max = reader.f64("an f64's max: an f64")?;
    let step = reader.f64("an f64's step: an f64")?;
    if !f64_fits(default, min, max, step) {
        return Err(malformed(
            "an f64 field: min <= default <= max, none NaN, and a finite step above 0",
            at,
        ));
    }
    let slider = read_f64_slider(reader, min, max)?;
    let unit = read_unit(reader)?;
    Ok(FieldKind::F64 {
        default,
        min,
        max,
        step,
        slider,
        unit,
    })
}

fn read_choice(reader: &mut Reader<'_>) -> Result<FieldKind, DecodeError> {
    const EXPECTED_OPTION: &str = "an option: [value: str, label: str], with a value used once";
    let default_at = reader.at();
    let default = reader.str("a choice's default: a str")?;
    let len = read_options_len(reader)?;
    let mut options: Vec<Choice> = reader.vec_for(len);
    for _ in 0..len {
        let at = reader.at();
        reader.fields(2, EXPECTED_OPTION)?;
        let value = reader.str(EXPECTED_OPTION)?;
        let label = read_label(
            reader,
            concat!("an option's label: a str of 1 to ", max_label!(), " bytes"),
        )?;
        if options.iter().any(|option| option.value == value) {
            return Err(malformed(EXPECTED_OPTION, at));
        }
        options.push(Choice {
            value: value.into(),
            label,
        });
    }
    if !options.iter().any(|option| option.value == default) {
        return Err(malformed(
            "a choice's default: one of its options' values",
            default_at,
        ));
    }
    Ok(FieldKind::Choice {
        default: default.into(),
        options,
    })
}

fn read_colour(reader: &mut Reader<'_>, plugin: Option<&str>) -> Result<FieldKind, DecodeError> {
    const EXPECTED: &str = "a colour's default: a colour or a colour token";
    let at = reader.at();
    let default = reader.str(EXPECTED)?;
    if !valid_colour_runtime(default, plugin) {
        return Err(malformed(EXPECTED, at));
    }
    Ok(FieldKind::Colour {
        default: default.into(),
    })
}

fn read_line_style(
    reader: &mut Reader<'_>,
    plugin: Option<&str>,
) -> Result<FieldKind, DecodeError> {
    const EXPECTED: &str = "a line style's default: `solid`, `dashed`, `dotted` or a dash token";
    let at = reader.at();
    let default = reader.str(EXPECTED)?;
    if !valid_line_style(default, plugin) {
        return Err(malformed(EXPECTED, at));
    }
    Ok(FieldKind::LineStyle {
        default: default.into(),
    })
}

fn read_column(reader: &mut Reader<'_>) -> Result<FieldKind, DecodeError> {
    const EXPECTED: &str = "a column's default: a str that isn't empty";
    let at = reader.at();
    let default = reader.str(EXPECTED)?;
    if default.is_empty() {
        return Err(malformed(EXPECTED, at));
    }
    let types = read_column_types(reader)?;
    Ok(FieldKind::Column {
        default: default.into(),
        types,
    })
}

fn read_label(reader: &mut Reader<'_>, expected: &'static str) -> Result<String, DecodeError> {
    let at = reader.at();
    let label = reader.str(expected)?;
    if label.is_empty() || label.len() > MAX_LABEL {
        return Err(malformed(expected, at));
    }
    Ok(label.into())
}

fn malformed(expected: &'static str, at: usize) -> DecodeError {
    DecodeError::Malformed { expected, at }
}

/// An integer field's slider, which lies inside `min..=max`.
fn read_int_slider(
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
fn read_f64_slider(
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

fn read_unit(reader: &mut Reader<'_>) -> Result<String, DecodeError> {
    Ok(reader.str("a number's unit: a str")?.into())
}

/// The length of a choice's options.
fn read_options_len(reader: &mut Reader<'_>) -> Result<usize, DecodeError> {
    read_len(
        reader,
        0..=MAX_OPTIONS,
        concat!("a choice's options: an array of at most ", max_options!()),
    )
}

/// A column field's types, each listed once.
fn read_column_types(reader: &mut Reader<'_>) -> Result<Vec<ColumnType>, DecodeError> {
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
    plugin: Option<&str>,
) -> Result<Vec<Preset>, DecodeError> {
    let len = read_len(
        reader,
        0..=MAX_PRESETS,
        concat!("a schema's presets: an array of at most ", max_presets!()),
    )?;
    let mut presets: Vec<Preset> = reader.vec_for(len);
    for _ in 0..len {
        let at = reader.at();
        let preset = read_preset(reader, schema, plugin)?;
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

fn read_preset(
    reader: &mut Reader<'_>,
    schema: &SettingsSchema,
    plugin: Option<&str>,
) -> Result<Preset, DecodeError> {
    const EXPECTED_VALUES: &str = concat!("a preset's values: a map of at most ", max_fields!());
    const EXPECTED_VALUE: &str = "a preset's value: one that fits an input field, set once";
    reader.fields(3, "a preset: an array of 3")?;
    let name = read_name(
        reader,
        "a preset's name: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'",
    )?;
    let label = read_label(
        reader,
        concat!("a preset's label: a str of 1 to ", max_label!(), " bytes"),
    )?;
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
        let fits = input_field(schema, field)
            .is_some_and(|input| input.check_for(Some(&value), plugin).is_ok());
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
