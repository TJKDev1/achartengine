//! Encodes a [`StaticSettingsSchema`] in `const`, in ADR 0062's MessagePack layout.

use achart_core::ColumnType;
use achart_core::settings::{
    GroupRole, Importance, OutOfRange, Slider, StaticChoice, StaticField, StaticFieldKind,
    StaticGroup, StaticPreset, StaticSettingsSchema, StaticSlider, StaticStep, StaticTransform,
    StaticValue, StaticValuePair, StaticWhen,
};

use super::super::{
    ADVANCED, BOOL, CHOICE, COLOUR, COLUMN, COPY, F64, INPUTS, INT, LINE_STYLE, LINEAR_MAP,
    PRIMARY, SECONDARY, STYLE, TEXT, VALUE_MAP,
};
use crate::const_write::ConstWriter;
use crate::data::type_tag;

/// Writes `[version, groups, presets, steps]` into a fresh [`ConstWriter`].
pub(crate) const fn write_static<const N: usize>(schema: &StaticSettingsSchema) -> ConstWriter<N> {
    let mut writer = ConstWriter::new();
    write_static_into(&mut writer, schema);
    writer
}

/// Writes `[version, groups, presets, steps]` into `writer`, so a command's parameters schema
/// can be embedded directly in `achart.commands` (ADR 0075).
pub(crate) const fn write_static_into<const N: usize>(
    writer: &mut ConstWriter<N>,
    schema: &StaticSettingsSchema,
) {
    writer.array(4);
    writer.uint(schema.version as u64);
    write_groups(writer, schema.groups);
    write_presets(writer, schema.presets);
    write_steps(writer, schema.steps);
}

const fn write_groups<const N: usize>(writer: &mut ConstWriter<N>, groups: &[StaticGroup]) {
    writer.array(groups.len());
    let mut rest = groups;
    while let [group, tail @ ..] = rest {
        writer.array(3);
        writer.str(group.label);
        writer.uint(role_tag(group.role));
        writer.array(group.fields.len());
        let mut fields = group.fields;
        while let [field, after @ ..] = fields {
            write_field(writer, field);
            fields = after;
        }
        rest = tail;
    }
}

const fn role_tag(role: GroupRole) -> u64 {
    match role {
        GroupRole::Inputs => INPUTS,
        GroupRole::Style => STYLE,
    }
}

const fn importance_tag(importance: Importance) -> u64 {
    match importance {
        Importance::Primary => PRIMARY,
        Importance::Secondary => SECONDARY,
        Importance::Advanced => ADVANCED,
    }
}

const fn write_field<const N: usize>(writer: &mut ConstWriter<N>, field: &StaticField) {
    // A field with no terms stays 7 values, so a plugin that declares none keeps its bytes,
    // and the decoder refuses 9 with none.
    let has_terms = !field.aliases.is_empty() || !field.keywords.is_empty();
    writer.array(if has_terms { 9 } else { 7 });
    writer.str(field.name);
    writer.str(field.label);
    write_kind(writer, &field.kind, field.slider, field.unit);
    writer.uint(importance_tag(field.importance));
    writer.str(field.help);
    write_when(writer, field.when);
    writer.bool(matches!(field.local, Some(true)));
    if has_terms {
        write_strs(writer, field.aliases);
        write_strs(writer, field.keywords);
    }
}

const fn write_strs<const N: usize>(writer: &mut ConstWriter<N>, strs: &[&str]) {
    writer.array(strs.len());
    let mut rest = strs;
    while let [first, tail @ ..] = rest {
        writer.str(first);
        rest = tail;
    }
}

const fn write_when<const N: usize>(writer: &mut ConstWriter<N>, when: Option<StaticWhen>) {
    let Some(when) = when else {
        writer.nil();
        return;
    };
    writer.array(2);
    writer.str(when.field);
    writer.array(when.values.len());
    let mut rest = when.values;
    while let [value, tail @ ..] = rest {
        write_value(writer, *value);
        rest = tail;
    }
}

const fn write_kind<const N: usize>(
    writer: &mut ConstWriter<N>,
    kind: &StaticFieldKind,
    slider: Option<StaticSlider>,
    unit: &str,
) {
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
            write_int_slider(writer, slider);
            writer.str(unit);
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
            write_f64_slider(writer, slider);
            writer.str(unit);
        }
        StaticFieldKind::Bool { default } => {
            writer.array(2);
            writer.uint(BOOL);
            writer.bool(default);
        }
        StaticFieldKind::Text { default } => write_str_kind(writer, TEXT, default),
        StaticFieldKind::Choice { default, options } => write_choice(writer, default, options),
        StaticFieldKind::Colour { default } => write_str_kind(writer, COLOUR, default),
        StaticFieldKind::LineStyle { default } => write_str_kind(writer, LINE_STYLE, default),
        StaticFieldKind::Column { default, types } => write_column(writer, default, types),
    }
}

const fn write_int_slider<const N: usize>(
    writer: &mut ConstWriter<N>,
    slider: Option<StaticSlider>,
) {
    match slider {
        Some(StaticSlider::Int(Slider { min, max })) => {
            writer.array(2);
            writer.int(min);
            writer.int(max);
        }
        Some(StaticSlider::F64(_)) | None => writer.nil(),
    }
}

const fn write_f64_slider<const N: usize>(
    writer: &mut ConstWriter<N>,
    slider: Option<StaticSlider>,
) {
    match slider {
        Some(StaticSlider::F64(Slider { min, max })) => {
            writer.array(2);
            writer.f64(min);
            writer.f64(max);
        }
        Some(StaticSlider::Int(_)) | None => writer.nil(),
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

const fn write_presets<const N: usize>(writer: &mut ConstWriter<N>, presets: &[StaticPreset]) {
    writer.array(presets.len());
    let mut rest = presets;
    while let [preset, tail @ ..] = rest {
        writer.array(3);
        writer.str(preset.name);
        writer.str(preset.label);
        writer.map(preset.values.len());
        let mut values = preset.values;
        while let [(name, value), after @ ..] = values {
            writer.str(name);
            write_value(writer, *value);
            values = after;
        }
        rest = tail;
    }
}

const fn write_steps<const N: usize>(writer: &mut ConstWriter<N>, steps: &[StaticStep]) {
    writer.array(steps.len());
    let mut rest = steps;
    while let [step, tail @ ..] = rest {
        write_step(writer, step);
        rest = tail;
    }
}

const fn write_step<const N: usize>(writer: &mut ConstWriter<N>, step: &StaticStep) {
    writer.array(4);
    writer.uint(step.to as u64);
    writer.array(step.renames.len());
    let mut renames = step.renames;
    while let [rename, tail @ ..] = renames {
        writer.array(2);
        writer.str(rename.old);
        writer.str(rename.new);
        renames = tail;
    }
    writer.array(step.transforms.len());
    let mut transforms = step.transforms;
    while let [transform, tail @ ..] = transforms {
        write_transform(writer, transform);
        transforms = tail;
    }
    writer.array(step.resets.len());
    let mut resets = step.resets;
    while let [reset, tail @ ..] = resets {
        writer.str(reset);
        resets = tail;
    }
}

const fn write_transform<const N: usize>(writer: &mut ConstWriter<N>, transform: &StaticTransform) {
    match *transform {
        StaticTransform::ValueMap { field, pairs } => write_value_map(writer, field, pairs),
        StaticTransform::LinearMap {
            field,
            multiply,
            offset,
            out_of_range,
        } => {
            writer.array(5);
            writer.uint(LINEAR_MAP);
            writer.str(field);
            writer.f64(multiply);
            writer.f64(offset);
            let clamp = match out_of_range {
                OutOfRange::Clamp => true,
                OutOfRange::Reset => false,
            };
            writer.bool(clamp);
        }
        StaticTransform::Copy { field, from } => {
            writer.array(3);
            writer.uint(COPY);
            writer.str(field);
            writer.str(from);
        }
    }
}

const fn write_value_map<const N: usize>(
    writer: &mut ConstWriter<N>,
    field: &str,
    pairs: &[StaticValuePair],
) {
    writer.array(3);
    writer.uint(VALUE_MAP);
    writer.str(field);
    writer.array(pairs.len());
    let mut rest = pairs;
    while let [pair, tail @ ..] = rest {
        writer.array(2);
        write_value(writer, pair.old);
        write_value(writer, pair.new);
        rest = tail;
    }
}

const fn write_value<const N: usize>(writer: &mut ConstWriter<N>, value: StaticValue) {
    match value {
        StaticValue::Bool(val) => writer.bool(val),
        StaticValue::Int(val) => writer.int(val),
        StaticValue::F64(val) => writer.f64(val),
        StaticValue::Str(val) => writer.str(val),
    }
}
