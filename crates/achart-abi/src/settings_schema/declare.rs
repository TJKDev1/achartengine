//! The settings schema as a plugin declares it in its source, and its checking and encoding at
//! compile time (ADR 0040, ADR 0062).
//!
//! The declaration types are `achart-core`'s (ADR 0073), so a native series can declare its
//! schema; this module checks and encodes them.

mod check;
mod write;

pub use achart_core::settings::{
    GroupRole, Importance, LineStyle, Slider, StaticChoice, StaticField, StaticFieldKind,
    StaticGroup, StaticPreset, StaticRename, StaticSettingsSchema, StaticSlider, StaticStep,
    StaticTransform, StaticValue, StaticValuePair, StaticWhen,
};

pub use check::{check_plugin_settings, check_static, check_static_for};
pub(crate) use check::{field_count, has_style_group};
pub(super) use write::write_static;
pub(crate) use write::write_static_into;

use super::{
    Choice, Field, FieldKind, Group, Preset, Rename, SettingsSchema, Step, Transform, ValuePair,
    When,
};
use crate::data::canonical;
use crate::{Setting, Settings};

/// The length of `schema` encoded, in bytes: the `N` that [`encode_static`] needs.
#[must_use]
pub const fn static_len(schema: &StaticSettingsSchema) -> usize {
    write_static::<0>(schema).len
}

/// Encodes `schema` in ADR 0062's layout, in `const`, for a plugin's
/// [`SECTION`](super::SECTION).
///
/// # Errors
///
/// A message saying why: the schema fails [`check_static`], a str or list is longer than
/// `u32::MAX`, or `N` isn't [`static_len`].
pub const fn encode_static<const N: usize>(
    schema: &StaticSettingsSchema,
) -> Result<[u8; N], &'static str> {
    encode_static_for(schema, None)
}

/// As [`encode_static`], accepting `plugin`'s own tokens `{plugin/<plugin>/<token>}` when
/// `plugin` is `Some`.
///
/// # Errors
///
/// As [`encode_static`], checking with [`check_static_for`] when `plugin` is `Some`.
pub const fn encode_static_for<const N: usize>(
    schema: &StaticSettingsSchema,
    plugin: Option<&str>,
) -> Result<[u8; N], &'static str> {
    let checked = match plugin {
        Some(plugin) => check_static_for(schema, plugin),
        None => check_static(schema),
    };
    if let Err(message) = checked {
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
        SettingsSchema {
            version: self.version,
            groups: self.groups.iter().copied().map(to_group).collect(),
            presets: self.presets.iter().copied().map(to_preset).collect(),
            steps: self.steps.iter().copied().map(to_step).collect(),
        }
    }
}

fn to_group(group: StaticGroup) -> Group {
    Group {
        label: group.label.into(),
        role: group.role,
        fields: group.fields.iter().copied().map(to_field).collect(),
    }
}

fn to_field(field: StaticField) -> Field {
    Field {
        name: field.name.into(),
        label: field.label.into(),
        kind: to_kind(field.kind, field.slider, field.unit),
        importance: field.importance,
        help: field.help.into(),
        when: field.when.map(to_when),
        local: field.local.unwrap_or(false),
        aliases: field.aliases.iter().map(|&alias| alias.into()).collect(),
        keywords: field
            .keywords
            .iter()
            .map(|&keyword| keyword.into())
            .collect(),
    }
}

fn to_when(when: StaticWhen) -> When {
    When {
        field: when.field.into(),
        values: when.values.iter().copied().map(to_setting).collect(),
    }
}

fn to_setting(value: StaticValue) -> Setting {
    match value {
        StaticValue::F64(num) => Setting::F64(canonical(num)),
        StaticValue::Bool(_) | StaticValue::Int(_) | StaticValue::Str(_) => value.to_setting(),
    }
}

fn to_kind(kind: StaticFieldKind, slider: Option<StaticSlider>, unit: &str) -> FieldKind {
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
            slider: match slider {
                Some(StaticSlider::Int(slider)) => Some(slider),
                Some(StaticSlider::F64(_)) | None => None,
            },
            unit: unit.into(),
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
            slider: match slider {
                Some(StaticSlider::F64(slider)) => Some(slider),
                Some(StaticSlider::Int(_)) | None => None,
            },
            unit: unit.into(),
        },
        StaticFieldKind::Bool { default } => FieldKind::Bool { default },
        StaticFieldKind::Text { default } => FieldKind::Text {
            default: default.into(),
        },
        StaticFieldKind::Choice { default, options } => FieldKind::Choice {
            default: default.into(),
            options: options
                .iter()
                .map(|option| Choice {
                    value: option.value.into(),
                    label: option.label.into(),
                })
                .collect(),
        },
        StaticFieldKind::Colour { default } => FieldKind::Colour {
            default: default.into(),
        },
        StaticFieldKind::LineStyle { default } => FieldKind::LineStyle {
            default: default.into(),
        },
        StaticFieldKind::Column { default, types } => FieldKind::Column {
            default: default.into(),
            types: types.to_vec(),
        },
    }
}

fn to_preset(preset: StaticPreset) -> Preset {
    let mut values = Settings::new();
    for &(name, value) in preset.values {
        values = values.with(name, to_setting(value));
    }
    Preset {
        name: preset.name.into(),
        label: preset.label.into(),
        values,
    }
}

fn to_step(step: StaticStep) -> Step {
    Step {
        to: step.to,
        renames: step
            .renames
            .iter()
            .map(|rename| Rename {
                old: rename.old.into(),
                new: rename.new.into(),
            })
            .collect(),
        transforms: step.transforms.iter().copied().map(to_transform).collect(),
        resets: step.resets.iter().map(|&name| name.into()).collect(),
    }
}

fn to_transform(transform: StaticTransform) -> Transform {
    match transform {
        StaticTransform::ValueMap { field, pairs } => Transform::ValueMap {
            field: field.into(),
            pairs: pairs
                .iter()
                .map(|pair| ValuePair {
                    old: to_setting(pair.old),
                    new: to_setting(pair.new),
                })
                .collect(),
        },
        StaticTransform::LinearMap {
            field,
            multiply,
            offset,
            out_of_range,
        } => Transform::LinearMap {
            field: field.into(),
            multiply,
            offset,
            out_of_range,
        },
        StaticTransform::Copy { field, from } => Transform::Copy {
            field: field.into(),
            from: from.into(),
        },
    }
}

#[cfg(test)]
mod tests;
