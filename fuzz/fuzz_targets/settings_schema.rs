//! `SettingsSchema::decode` on any bytes: a plugin's `achart.settings` section, in ADR 0062's
//! layout. `achart-abi` has only a `const` encoder for `StaticSettingsSchema`, so there is no
//! runtime round trip; the target checks what a decoded schema promises.

#![no_main]

use achart_abi::SettingsSchema;
use achart_abi::settings_schema::{
    Field, FieldKind, GroupRole, MAX_FIELDS, MAX_OPTIONS, MAX_PRESETS, MAX_STEPS, Slider,
    StyleGroups, Transform,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    if let Ok(for_plugin) =
        SettingsSchema::decode_for(bytes, StyleGroups::Allowed, Some("acme.fuzz"))
    {
        assert_eq!(
            for_plugin.check_for(&for_plugin.defaults(), Some("acme.fuzz")),
            Ok(()),
            "a plugin schema's defaults fit for its plugin"
        );
        check_fields(&for_plugin);
        check_presets(&for_plugin, Some("acme.fuzz"));
        check_steps(&for_plugin);
    }
    let panel = SettingsSchema::decode(bytes, StyleGroups::Refused);
    let Ok(schema) = SettingsSchema::decode(bytes, StyleGroups::Allowed) else {
        assert!(
            panel.is_err(),
            "a panel's schema follows every other rule too"
        );
        return;
    };
    let style = schema
        .groups
        .iter()
        .any(|group| group.role == GroupRole::Style);
    assert_eq!(
        panel.is_ok(),
        !style,
        "a panel's schema has no style groups"
    );
    assert_eq!(
        schema.check(&schema.defaults()),
        Ok(()),
        "a schema's defaults fit it"
    );
    check_fields(&schema);
    check_presets(&schema, None);
    check_steps(&schema);
});

fn check_fields(schema: &SettingsSchema) {
    let fields: Vec<&Field> = schema.fields().collect();
    assert!(fields.len() <= MAX_FIELDS, "at most MAX_FIELDS fields");
    for (index, field) in fields.iter().enumerate() {
        check_kind(&field.kind);
        let Some(when) = &field.when else {
            continue;
        };
        let earlier = fields.get(..index).expect("index is in range");
        let named = earlier
            .iter()
            .find(|other| other.name == when.field)
            .expect("a `when` names an earlier field");
        assert!(
            matches!(
                named.kind,
                FieldKind::Bool { .. } | FieldKind::Choice { .. }
            ),
            "a `when` names a bool or a choice"
        );
        assert!(
            (1..=MAX_OPTIONS).contains(&when.values.len()),
            "a `when` lists 1 to MAX_OPTIONS values"
        );
        for value in &when.values {
            assert_eq!(named.check(Some(value)), Ok(()), "a `when`'s value fits");
        }
    }
}

fn check_kind(kind: &FieldKind) {
    match kind {
        FieldKind::Int {
            min, max, slider, ..
        } => {
            if let Some(slider) = slider {
                assert!(fits(slider, *min, *max), "an integer slider fits");
            }
        }
        FieldKind::F64 {
            min, max, slider, ..
        } => {
            if let Some(slider) = slider {
                assert!(fits(slider, *min, *max), "an f64 slider fits");
                assert!(
                    slider.min.is_finite() && slider.max.is_finite(),
                    "an f64 slider is finite"
                );
            }
        }
        FieldKind::Choice { options, .. } => {
            assert!(options.len() <= MAX_OPTIONS, "at most MAX_OPTIONS options");
        }
        FieldKind::Column { types, .. } => {
            for (index, column_type) in types.iter().enumerate() {
                assert!(
                    !types[..index].contains(column_type),
                    "a column lists each type once"
                );
            }
        }
        FieldKind::Bool { .. }
        | FieldKind::Text { .. }
        | FieldKind::Colour { .. }
        | FieldKind::LineStyle { .. } => {}
    }
}

/// Whether `slider` lies inside `min..=max` with its minimum below its maximum.
fn fits<T: PartialOrd>(slider: &Slider<T>, min: T, max: T) -> bool {
    min <= slider.min && slider.min < slider.max && slider.max <= max
}

fn check_presets(schema: &SettingsSchema, plugin: Option<&str>) {
    assert!(
        schema.presets.len() <= MAX_PRESETS,
        "at most MAX_PRESETS presets"
    );
    for preset in &schema.presets {
        assert!(
            preset.values.iter().count() <= MAX_FIELDS,
            "at most MAX_FIELDS values"
        );
        for (name, value) in preset.values.iter() {
            let input = schema
                .groups
                .iter()
                .filter(|group| group.role == GroupRole::Inputs)
                .flat_map(|group| &group.fields)
                .find(|field| field.name == name)
                .expect("a preset sets fields of input groups");
            assert_eq!(
                input.check_for(Some(value), plugin),
                Ok(()),
                "a preset's values fit"
            );
        }
    }
}

fn check_steps(schema: &SettingsSchema) {
    assert!(schema.steps.len() <= MAX_STEPS, "at most MAX_STEPS steps");
    if let Some(last) = schema.steps.last() {
        assert_eq!(
            last.to, schema.version,
            "the last step is to the schema's version"
        );
    }
    for pair in schema.steps.windows(2) {
        assert_eq!(pair[0].to + 1, pair[1].to, "steps are consecutive");
    }
    for step in &schema.steps {
        assert!(step.to >= 2, "a step leads to version 2 or later");
        assert!(
            step.renames.len() <= MAX_FIELDS,
            "at most MAX_FIELDS renames"
        );
        assert!(
            step.transforms.len() <= MAX_FIELDS,
            "at most MAX_FIELDS transforms"
        );
        assert!(step.resets.len() <= MAX_FIELDS, "at most MAX_FIELDS resets");
        for transform in &step.transforms {
            match transform {
                Transform::ValueMap { pairs, .. } => {
                    assert!(pairs.len() <= MAX_OPTIONS, "at most MAX_OPTIONS pairs");
                    for (index, pair) in pairs.iter().enumerate() {
                        assert!(
                            !pairs[..index].iter().any(|other| other.matches(&pair.old)),
                            "no value matches two pairs"
                        );
                    }
                }
                Transform::LinearMap {
                    multiply, offset, ..
                } => {
                    assert!(
                        multiply.is_finite() && offset.is_finite(),
                        "a linear map is finite"
                    );
                }
                Transform::Copy { .. } => {}
            }
        }
    }
}
