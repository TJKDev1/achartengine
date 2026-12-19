//! Compile-time checks for [`StaticSettingsSchema`], applying every rule of
//! [`SettingsSchema::decode`](super::super::SettingsSchema::decode) and ADR 0062's `local`
//! requirement for plugins that ask for `net` or `user-hosts`.
//!
//! A `const fn` can't use `?`, `for` or `==` on strs, so these functions return errors by hand
//! and walk slices with `while let [first, rest @ ..]`.

use achart_core::ColumnType;
use achart_core::settings::{
    GroupRole, Slider, StaticChoice, StaticField, StaticFieldKind, StaticGroup, StaticPreset,
    StaticRename, StaticSettingsSchema, StaticSlider, StaticStep, StaticTransform, StaticValue,
    StaticValuePair, StaticWhen,
};

use super::super::migration::number_bits;
use super::super::token::{valid_colour, valid_line_style};
use super::super::{
    MAX_FIELDS, MAX_LABEL, MAX_OPTIONS, MAX_PRESETS, MAX_STEPS, StyleGroups, f64_fits, int_fits,
};
use crate::commands::{MAX_ALIAS_BYTES, MAX_ALIASES, MAX_KEYWORD_BYTES, MAX_KEYWORDS, terms_fit};
use crate::const_write::same_str;
use crate::data::type_tag;
use crate::manifest::{StaticPermission, valid_id};

const SETTING_NAME_RULE: &str =
    "a setting's name must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'";

/// Checks `schema` against the rules [`SettingsSchema::decode`](super::super::SettingsSchema::decode)
/// applies with [`StyleGroups::Allowed`].
///
/// ```
/// use achart_abi::settings_schema::{StaticField, StaticGroup, StaticSettingsSchema, check_static};
/// use achart_core::ColumnType;
///
/// const SMA: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
///     "Inputs",
///     &[
///         StaticField::column("column", "Source", "close", &[ColumnType::F64]),
///         StaticField::int("period", "Period", 20, 1..=500, 1)
///             .primary()
///             .with_unit("bars"),
///     ],
/// )]);
/// assert_eq!(check_static(&SMA), Ok(()));
/// ```
///
/// # Errors
///
/// A message naming the first rule the schema breaks.
pub const fn check_static(schema: &StaticSettingsSchema) -> Result<(), &'static str> {
    check_schema(schema, StyleGroups::Allowed, None)
}

/// As [`check_static`], accepting `plugin`'s own tokens `{plugin/<plugin>/<token>}` in colour and
/// line-style defaults and presets.
///
/// # Errors
///
/// A message naming the first rule the schema breaks.
pub const fn check_static_for(
    schema: &StaticSettingsSchema,
    plugin: &str,
) -> Result<(), &'static str> {
    check_schema(schema, StyleGroups::Allowed, Some(plugin))
}

/// Checks `schema` for a plugin `plugin` with `style_groups` and `permissions`.
///
/// Beyond [`check_static_for`], this refuses style groups when `style_groups` is
/// [`StyleGroups::Refused`] (for panel plugins), and refuses any `str` field whose `local`
/// status wasn't set explicitly when `permissions` includes [`StaticPermission::Net`] or
/// [`StaticPermission::UserHosts`] (ADR 0062).
///
/// # Errors
///
/// A message naming the first rule the schema breaks.
pub const fn check_plugin_settings(
    schema: &StaticSettingsSchema,
    plugin: &str,
    style_groups: StyleGroups,
    permissions: &[StaticPermission],
) -> Result<(), &'static str> {
    if let Err(message) = check_schema(schema, style_groups, Some(plugin)) {
        return Err(message);
    }
    if asks_for_network(permissions) {
        return check_network_local(schema.groups);
    }
    Ok(())
}

/// Checks every rule of the decoder on `schema`.
const fn check_schema(
    schema: &StaticSettingsSchema,
    style_groups: StyleGroups,
    plugin: Option<&str>,
) -> Result<(), &'static str> {
    if schema.version < 1 {
        return Err("a settings version must be at least 1");
    }
    if field_count(schema.groups) > MAX_FIELDS {
        return Err(concat!(
            "a settings schema may have at most ",
            max_fields!(),
            " fields"
        ));
    }
    if let Err(message) = check_groups(schema.groups, style_groups, plugin) {
        return Err(message);
    }
    if let Err(message) = check_all_when(schema.groups) {
        return Err(message);
    }
    if let Err(message) = check_presets(schema.presets, schema.groups, plugin) {
        return Err(message);
    }
    check_steps(schema.steps, schema.version)
}

/// Whether any group in `groups` is a style group.
pub(crate) const fn has_style_group(groups: &[StaticGroup]) -> bool {
    let mut rest = groups;
    while let [group, tail @ ..] = rest {
        if matches!(group.role, GroupRole::Style) {
            return true;
        }
        rest = tail;
    }
    false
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

const fn check_groups(
    groups: &[StaticGroup],
    style_groups: StyleGroups,
    plugin: Option<&str>,
) -> Result<(), &'static str> {
    let mut rest = groups;
    while let [group, later_groups @ ..] = rest {
        if !label_fits(group.label) {
            return Err(concat!(
                "a group's label must be 1 to ",
                max_label!(),
                " bytes"
            ));
        }
        if matches!(
            (group.role, style_groups),
            (GroupRole::Style, StyleGroups::Refused)
        ) {
            return Err(
                "a panel's schema may have no style groups, since its looks come from its plugin \
                 tokens",
            );
        }
        if group.fields.is_empty() {
            return Err("a group must have at least one field");
        }
        if let Err(message) = check_group_fields(group.fields, later_groups, plugin) {
            return Err(message);
        }
        rest = later_groups;
    }
    Ok(())
}

const fn check_group_fields(
    fields: &[StaticField],
    later_groups: &[StaticGroup],
    plugin: Option<&str>,
) -> Result<(), &'static str> {
    let mut rest = fields;
    while let [field, later_fields @ ..] = rest {
        if let Err(message) = check_field(field, plugin) {
            return Err(message);
        }
        if name_in(field.name, later_fields) || name_in_groups(field.name, later_groups) {
            return Err("each setting's name may be used once");
        }
        rest = later_fields;
    }
    Ok(())
}

/// Checks a field on its own, leaving out name uniqueness and `when`.
const fn check_field(field: &StaticField, plugin: Option<&str>) -> Result<(), &'static str> {
    if !valid_id(field.name) {
        return Err(SETTING_NAME_RULE);
    }
    if !label_fits(field.label) {
        return Err(concat!(
            "a field's label must be 1 to ",
            max_label!(),
            " bytes"
        ));
    }
    if !terms_fit(field.aliases, MAX_ALIASES, MAX_ALIAS_BYTES) {
        return Err("a field may have at most 4 aliases, each 1 to 32 bytes");
    }
    if !terms_fit(field.keywords, MAX_KEYWORDS, MAX_KEYWORD_BYTES) {
        return Err("a field may have at most 8 keywords, each 1 to 32 bytes");
    }
    match field.kind {
        StaticFieldKind::Int {
            default,
            min,
            max,
            step,
        } => check_int_field(default, min, max, step, field.slider),
        StaticFieldKind::F64 {
            default,
            min,
            max,
            step,
        } => check_f64_field(default, min, max, step, field.slider),
        StaticFieldKind::Bool { .. }
        | StaticFieldKind::Text { .. }
        | StaticFieldKind::Choice { .. }
        | StaticFieldKind::Colour { .. }
        | StaticFieldKind::LineStyle { .. }
        | StaticFieldKind::Column { .. } => check_non_number_field(field, plugin),
    }
}

const fn check_int_field(
    default: i64,
    min: i64,
    max: i64,
    step: u64,
    slider: Option<StaticSlider>,
) -> Result<(), &'static str> {
    if !int_fits(default, min, max, step) {
        return Err("an integer field needs min <= default <= max and a step of at least 1");
    }
    match slider {
        None => Ok(()),
        Some(StaticSlider::Int(Slider {
            min: s_min,
            max: s_max,
        })) if min <= s_min && s_min < s_max && s_max <= max => Ok(()),
        Some(StaticSlider::Int(_)) => {
            Err("an integer's slider must lie inside its limits with min below max")
        }
        Some(StaticSlider::F64(_)) => Err("an integer field's slider must be an integer range"),
    }
}

const fn check_f64_field(
    default: f64,
    min: f64,
    max: f64,
    step: f64,
    slider: Option<StaticSlider>,
) -> Result<(), &'static str> {
    if !f64_fits(default, min, max, step) {
        return Err(
            "an f64 field needs min <= default <= max, none of them NaN, and a finite step above 0",
        );
    }
    match slider {
        None => Ok(()),
        Some(StaticSlider::F64(Slider {
            min: s_min,
            max: s_max,
        })) if s_min.is_finite()
            && s_max.is_finite()
            && min <= s_min
            && s_min < s_max
            && s_max <= max =>
        {
            Ok(())
        }
        Some(StaticSlider::F64(_)) => {
            Err("an f64's slider must be finite and lie inside its limits with min below max")
        }
        Some(StaticSlider::Int(_)) => Err("an f64 field's slider must be an f64 range"),
    }
}

const fn check_non_number_field(
    field: &StaticField,
    plugin: Option<&str>,
) -> Result<(), &'static str> {
    if field.slider.is_some() {
        return Err("only integer and f64 fields may have a slider");
    }
    if !field.unit.is_empty() {
        return Err("only integer and f64 fields may have a unit");
    }
    match field.kind {
        StaticFieldKind::Choice { default, options } => check_choice(default, options),
        StaticFieldKind::Colour { default } if !valid_colour(default, plugin) => {
            Err("a colour's default must be a colour or a colour token")
        }
        StaticFieldKind::LineStyle { default } if !valid_line_style(default, plugin) => {
            Err("a line style's default must be `solid`, `dashed`, `dotted` or a dash token")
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
        if choice_has(later, option.value) {
            return Err("each of a choice's values may be used once");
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

/// Checks every field's `when` once all field names are confirmed unique.
const fn check_all_when(groups: &[StaticGroup]) -> Result<(), &'static str> {
    let mut rest_groups = groups;
    while let [group, later_groups @ ..] = rest_groups {
        let mut rest_fields = group.fields;
        while let [field, later_fields @ ..] = rest_fields {
            if let Some(when) = field.when
                && let Err(message) = check_when(groups, field.name, when)
            {
                return Err(message);
            }
            rest_fields = later_fields;
        }
        rest_groups = later_groups;
    }
    Ok(())
}

const fn check_when(
    groups: &[StaticGroup],
    owner: &str,
    when: StaticWhen,
) -> Result<(), &'static str> {
    let Some(dep) = earlier_field(groups, owner, when.field) else {
        return Err("a `when` must name an earlier bool or choice field");
    };
    if !can_be_depended_on(&dep.kind) {
        return Err("a `when` must name an earlier bool or choice field");
    }
    if when.values.is_empty() || when.values.len() > MAX_OPTIONS {
        return Err(concat!(
            "a `when` must list 1 to ",
            max_options!(),
            " values"
        ));
    }
    let mut rest = when.values;
    while let [value, later @ ..] = rest {
        if !value_fits(*value, &dep.kind, None) {
            return Err("each value of a `when` must be one its field can hold");
        }
        if value_in(*value, later) {
            return Err("each value of a `when` may be listed once");
        }
        rest = later;
    }
    Ok(())
}

/// The field called `target` that appears before `before` in `groups`, if any.
const fn earlier_field<'a>(
    groups: &'a [StaticGroup],
    before: &str,
    target: &str,
) -> Option<&'a StaticField> {
    let mut rest_groups = groups;
    while let [group, later_groups @ ..] = rest_groups {
        let mut rest_fields = group.fields;
        while let [field, later_fields @ ..] = rest_fields {
            if same_str(field.name, before) {
                return None;
            }
            if same_str(field.name, target) {
                return Some(field);
            }
            rest_fields = later_fields;
        }
        rest_groups = later_groups;
    }
    None
}

const fn can_be_depended_on(kind: &StaticFieldKind) -> bool {
    match kind {
        StaticFieldKind::Bool { .. } | StaticFieldKind::Choice { .. } => true,
        StaticFieldKind::Int { .. }
        | StaticFieldKind::F64 { .. }
        | StaticFieldKind::Text { .. }
        | StaticFieldKind::Colour { .. }
        | StaticFieldKind::LineStyle { .. }
        | StaticFieldKind::Column { .. } => false,
    }
}

const fn check_presets(
    presets: &[StaticPreset],
    groups: &[StaticGroup],
    plugin: Option<&str>,
) -> Result<(), &'static str> {
    if presets.len() > MAX_PRESETS {
        return Err(concat!(
            "a settings schema may have at most ",
            max_presets!(),
            " presets"
        ));
    }
    let mut rest = presets;
    while let [preset, later @ ..] = rest {
        if let Err(message) = check_preset(preset, later, groups, plugin) {
            return Err(message);
        }
        rest = later;
    }
    Ok(())
}

const fn check_preset(
    preset: &StaticPreset,
    later: &[StaticPreset],
    groups: &[StaticGroup],
    plugin: Option<&str>,
) -> Result<(), &'static str> {
    if !valid_id(preset.name) {
        return Err("a preset's name must be 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'");
    }
    if preset_name_in(preset.name, later) {
        return Err("each preset's name may be used once");
    }
    if !label_fits(preset.label) {
        return Err(concat!(
            "a preset's label must be 1 to ",
            max_label!(),
            " bytes"
        ));
    }
    if preset.values.len() > MAX_FIELDS {
        return Err(concat!(
            "a preset may set at most ",
            max_fields!(),
            " values"
        ));
    }
    check_preset_values(preset.values, groups, plugin)
}

const fn check_preset_values(
    values: &[(&str, StaticValue)],
    groups: &[StaticGroup],
    plugin: Option<&str>,
) -> Result<(), &'static str> {
    let mut rest = values;
    while let [(name, value), later @ ..] = rest {
        if pair_name_in(name, later) {
            return Err("a preset may set each field once");
        }
        let Some(field) = input_field(groups, name) else {
            return Err("a preset may set input fields only");
        };
        if !value_fits(*value, &field.kind, plugin) {
            return Err("each preset value must fit its field");
        }
        rest = later;
    }
    Ok(())
}

const fn check_steps(steps: &[StaticStep], version: u32) -> Result<(), &'static str> {
    if steps.len() > MAX_STEPS {
        return Err(concat!(
            "a settings schema may have at most ",
            max_steps!(),
            " steps"
        ));
    }
    let mut previous: Option<u32> = None;
    let mut rest = steps;
    while let [step, later @ ..] = rest {
        if step.to < 2 {
            return Err("a step's version must be at least 2");
        }
        if let Some(before) = previous {
            match before.checked_add(1) {
                Some(next) if next == step.to => {}
                Some(_) | None => return Err("steps must lead to consecutive versions"),
            }
        }
        if let Err(message) = check_step(step) {
            return Err(message);
        }
        previous = Some(step.to);
        rest = later;
    }
    if let Some(last) = previous
        && last != version
    {
        return Err("the last step must lead to the schema's version");
    }
    Ok(())
}

const fn check_step(step: &StaticStep) -> Result<(), &'static str> {
    if let Err(message) = check_renames(step.renames) {
        return Err(message);
    }
    if let Err(message) = check_transforms(step.transforms) {
        return Err(message);
    }
    check_resets(step.resets)
}

const fn check_renames(renames: &[StaticRename]) -> Result<(), &'static str> {
    if renames.len() > MAX_FIELDS {
        return Err(concat!(
            "a step may have at most ",
            max_fields!(),
            " renames"
        ));
    }
    let mut rest = renames;
    while let [rename, later @ ..] = rest {
        if !valid_id(rename.old) || !valid_id(rename.new) {
            return Err(SETTING_NAME_RULE);
        }
        if rename_repeats(rename, later) {
            return Err("a step's renames must use each old and new name once");
        }
        rest = later;
    }
    Ok(())
}

const fn check_transforms(transforms: &[StaticTransform]) -> Result<(), &'static str> {
    if transforms.len() > MAX_FIELDS {
        return Err(concat!(
            "a step may have at most ",
            max_fields!(),
            " transforms"
        ));
    }
    let mut rest = transforms;
    while let [transform, later @ ..] = rest {
        if let Err(message) = check_transform(transform) {
            return Err(message);
        }
        rest = later;
    }
    Ok(())
}

const fn check_transform(transform: &StaticTransform) -> Result<(), &'static str> {
    match *transform {
        StaticTransform::ValueMap { field, pairs } => check_value_map(field, pairs),
        StaticTransform::LinearMap {
            field,
            multiply,
            offset,
            ..
        } => {
            if !valid_id(field) {
                return Err(SETTING_NAME_RULE);
            }
            if !(multiply.is_finite() && offset.is_finite()) {
                return Err("a linear map's multiply and offset must be finite");
            }
            Ok(())
        }
        StaticTransform::Copy { field, from } => {
            if !valid_id(field) || !valid_id(from) {
                return Err(SETTING_NAME_RULE);
            }
            Ok(())
        }
    }
}

const fn check_value_map(field: &str, pairs: &[StaticValuePair]) -> Result<(), &'static str> {
    if !valid_id(field) {
        return Err(SETTING_NAME_RULE);
    }
    if pairs.len() > MAX_OPTIONS {
        return Err(concat!(
            "a value map may have at most ",
            max_options!(),
            " pairs"
        ));
    }
    let mut rest = pairs;
    while let [pair, later @ ..] = rest {
        if pair_old_in(pair.old, later) {
            return Err("a value map may list each old value once");
        }
        rest = later;
    }
    Ok(())
}

const fn check_resets(resets: &[&str]) -> Result<(), &'static str> {
    if resets.len() > MAX_FIELDS {
        return Err(concat!(
            "a step may have at most ",
            max_fields!(),
            " resets"
        ));
    }
    let mut rest = resets;
    while let [name, later @ ..] = rest {
        if !valid_id(name) {
            return Err(SETTING_NAME_RULE);
        }
        rest = later;
    }
    Ok(())
}

const fn asks_for_network(permissions: &[StaticPermission]) -> bool {
    let mut rest = permissions;
    while let [permission, tail @ ..] = rest {
        match permission {
            StaticPermission::Net(_) | StaticPermission::UserHosts => return true,
            StaticPermission::Storage
            | StaticPermission::Secrets(_)
            | StaticPermission::Orders(_)
            | StaticPermission::ReadGraph
            | StaticPermission::Notify
            | StaticPermission::Clipboard
            | StaticPermission::FilesPick
            | StaticPermission::Bus { .. } => {}
        }
        rest = tail;
    }
    false
}

const fn check_network_local(groups: &[StaticGroup]) -> Result<(), &'static str> {
    let mut rest_groups = groups;
    while let [group, later_groups @ ..] = rest_groups {
        let mut rest_fields = group.fields;
        while let [field, later_fields @ ..] = rest_fields {
            if field.kind.is_str() && field.local.is_none() {
                return Err(
                    "a plugin that asks for `net` or `user-hosts` must mark every str field \
                     `.local()` or `.not_local()`",
                );
            }
            rest_fields = later_fields;
        }
        rest_groups = later_groups;
    }
    Ok(())
}

/// Whether `label` has 1 to [`MAX_LABEL`] bytes, as the decoder requires.
const fn label_fits(label: &str) -> bool {
    !label.is_empty() && label.len() <= MAX_LABEL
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

/// Whether `options` contains `value`.
const fn choice_has(options: &[StaticChoice], value: &str) -> bool {
    let mut rest = options;
    while let [option, tail @ ..] = rest {
        if same_str(option.value, value) {
            return true;
        }
        rest = tail;
    }
    false
}

/// Whether `value` fits a field of `kind`.
const fn value_fits(value: StaticValue, kind: &StaticFieldKind, plugin: Option<&str>) -> bool {
    match (value, kind) {
        (StaticValue::Int(val), StaticFieldKind::Int { min, max, .. }) => {
            *min <= val && val <= *max
        }
        (StaticValue::F64(val), StaticFieldKind::F64 { min, max, .. }) => {
            *min <= val && val <= *max
        }
        (StaticValue::Bool(_), StaticFieldKind::Bool { .. })
        | (StaticValue::Str(_), StaticFieldKind::Text { .. }) => true,
        (StaticValue::Str(val), StaticFieldKind::Choice { options, .. }) => {
            choice_has(options, val)
        }
        (StaticValue::Str(val), StaticFieldKind::Colour { .. }) => valid_colour(val, plugin),
        (StaticValue::Str(val), StaticFieldKind::LineStyle { .. }) => valid_line_style(val, plugin),
        (StaticValue::Str(val), StaticFieldKind::Column { .. }) => !val.is_empty(),
        (
            StaticValue::Bool(_),
            StaticFieldKind::Int { .. }
            | StaticFieldKind::F64 { .. }
            | StaticFieldKind::Text { .. }
            | StaticFieldKind::Choice { .. }
            | StaticFieldKind::Colour { .. }
            | StaticFieldKind::LineStyle { .. }
            | StaticFieldKind::Column { .. },
        )
        | (
            StaticValue::Int(_),
            StaticFieldKind::F64 { .. }
            | StaticFieldKind::Bool { .. }
            | StaticFieldKind::Text { .. }
            | StaticFieldKind::Choice { .. }
            | StaticFieldKind::Colour { .. }
            | StaticFieldKind::LineStyle { .. }
            | StaticFieldKind::Column { .. },
        )
        | (
            StaticValue::F64(_),
            StaticFieldKind::Int { .. }
            | StaticFieldKind::Bool { .. }
            | StaticFieldKind::Text { .. }
            | StaticFieldKind::Choice { .. }
            | StaticFieldKind::Colour { .. }
            | StaticFieldKind::LineStyle { .. }
            | StaticFieldKind::Column { .. },
        )
        | (
            StaticValue::Str(_),
            StaticFieldKind::Int { .. }
            | StaticFieldKind::F64 { .. }
            | StaticFieldKind::Bool { .. },
        ) => false,
    }
}

/// Whether two [`StaticValue`]s are the same, matching [`same_setting`](super::super::same_setting).
const fn same_static_value(a: StaticValue, b: StaticValue) -> bool {
    match (a, b) {
        (StaticValue::Bool(a), StaticValue::Bool(b)) => a == b,
        (StaticValue::Int(a), StaticValue::Int(b)) => a == b,
        (StaticValue::F64(a), StaticValue::F64(b)) => number_bits(a) == number_bits(b),
        (StaticValue::Str(a), StaticValue::Str(b)) => same_str(a, b),
        (StaticValue::Bool(_), StaticValue::Int(_) | StaticValue::F64(_) | StaticValue::Str(_))
        | (StaticValue::Int(_), StaticValue::Bool(_) | StaticValue::F64(_) | StaticValue::Str(_))
        | (StaticValue::F64(_), StaticValue::Bool(_) | StaticValue::Int(_) | StaticValue::Str(_))
        | (StaticValue::Str(_), StaticValue::Bool(_) | StaticValue::Int(_) | StaticValue::F64(_)) => {
            false
        }
    }
}

/// Whether `values` holds a value matching `target`.
const fn value_in(target: StaticValue, values: &[StaticValue]) -> bool {
    let mut rest = values;
    while let [value, tail @ ..] = rest {
        if same_static_value(target, *value) {
            return true;
        }
        rest = tail;
    }
    false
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

/// The field called `name` if it is in an input group.
const fn input_field<'a>(groups: &'a [StaticGroup], name: &str) -> Option<&'a StaticField> {
    let mut rest_groups = groups;
    while let [group, later_groups @ ..] = rest_groups {
        if matches!(group.role, GroupRole::Inputs) {
            let mut rest_fields = group.fields;
            while let [field, later_fields @ ..] = rest_fields {
                if same_str(field.name, name) {
                    return Some(field);
                }
                rest_fields = later_fields;
            }
        }
        rest_groups = later_groups;
    }
    None
}

const fn preset_name_in(name: &str, presets: &[StaticPreset]) -> bool {
    let mut rest = presets;
    while let [preset, tail @ ..] = rest {
        if same_str(preset.name, name) {
            return true;
        }
        rest = tail;
    }
    false
}

const fn pair_name_in(name: &str, values: &[(&str, StaticValue)]) -> bool {
    let mut rest = values;
    while let [(other, _), tail @ ..] = rest {
        if same_str(name, other) {
            return true;
        }
        rest = tail;
    }
    false
}

const fn rename_repeats(rename: &StaticRename, others: &[StaticRename]) -> bool {
    let mut rest = others;
    while let [other, tail @ ..] = rest {
        if same_str(rename.old, other.old) || same_str(rename.new, other.new) {
            return true;
        }
        rest = tail;
    }
    false
}

const fn pair_old_in(old: StaticValue, pairs: &[StaticValuePair]) -> bool {
    let mut rest = pairs;
    while let [other, tail @ ..] = rest {
        if same_static_value(old, other.old) {
            return true;
        }
        rest = tail;
    }
    false
}
