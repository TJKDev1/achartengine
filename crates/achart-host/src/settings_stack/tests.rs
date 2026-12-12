use achart_abi::settings_schema::{
    Problem, Rename, StaticField, StaticGroup, StaticSettingsSchema, Step,
};
use achart_abi::{DecodeError, Setting, Settings, SettingsSchema};
use alloc::vec;
use alloc::vec::Vec;

use super::{
    DropReason, Dropped, Layer, LayerValues, MAX_LAYER_BYTES, ReadLayer, Resolved, Source, Warning,
    WarningKind, resolve,
};
use crate::check_settings;

const RSI: StaticSettingsSchema = StaticSettingsSchema {
    groups: &[StaticGroup {
        label: "Inputs",
        fields: &[
            StaticField::int("period", "Period", 14, 1..=500, 1),
            StaticField::f64("level", "Level", 70.0, 0.0..=100.0, 1.0),
        ],
    }],
};

/// RSI's settings at version 2, whose step renamed `length` to `period`.
fn rsi() -> SettingsSchema {
    SettingsSchema {
        version: 2,
        steps: vec![Step {
            to: 2,
            renames: vec![Rename {
                old: "length".into(),
                new: "period".into(),
            }],
            transforms: Vec::new(),
            resets: Vec::new(),
        }],
        ..RSI.to_schema()
    }
}

fn bytes(settings: &Settings) -> Vec<u8> {
    settings.encode().unwrap()
}

fn layer<'a>(name: &'a str, version: u32, values: &'a [u8]) -> Layer<'a> {
    Layer {
        name,
        version,
        values,
    }
}

/// Resolves `layers` with [`rsi`], and checks that the settings pass `check_settings`.
fn resolved(layers: &[Layer<'_>]) -> Resolved {
    let schema = rsi();
    let resolved = resolve(&schema, layers);
    assert_eq!(
        check_settings(&schema, &bytes(&resolved.settings)),
        Ok(resolved.settings.clone())
    );
    resolved
}

fn warning(layer: usize, kind: WarningKind) -> Warning {
    Warning { layer, kind }
}

#[test]
fn without_layers_every_field_takes_its_default() {
    let resolved = resolved(&[]);
    assert_eq!(resolved.settings, rsi().defaults());
    assert_eq!(resolved.source("period"), Source::Base);
    assert!(resolved.setters("period").is_empty());
    assert_eq!(resolved.warnings, Vec::new());
    assert!(resolved.layers().is_empty());
}

#[test]
fn the_topmost_layer_holding_a_value_wins() {
    let workspace = bytes(&Settings::new().with("period", 21_i64).with("level", 80.0));
    let chart = bytes(&Settings::new().with("period", 9_i64));
    let empty = bytes(&Settings::new());
    let resolved = resolved(&[
        layer("Workspace", 2, &workspace),
        layer("Chart", 2, &chart),
        layer("Window", 2, &empty),
    ]);
    assert_eq!(
        resolved.settings,
        Settings::new().with("period", 9_i64).with("level", 80.0)
    );
    assert_eq!(resolved.source("period"), Source::Layer(1));
    assert_eq!(resolved.setters("period"), &[1, 0]);
    assert_eq!(resolved.source("level"), Source::Layer(0));
    assert_eq!(resolved.setters("level"), &[0]);
    assert_eq!(resolved.warnings, Vec::new());
}

#[test]
fn a_value_that_doesnt_fit_is_skipped_and_stays_in_its_layer() {
    let workspace = bytes(&Settings::new().with("period", 21_i64));
    let chart = Settings::new().with("period", 0_i64).with("level", "high");
    let chart_bytes = bytes(&chart);
    let resolved = resolved(&[
        layer("Workspace", 2, &workspace),
        layer("Chart", 2, &chart_bytes),
    ]);
    assert_eq!(resolved.settings.get("period"), Some(&Setting::Int(21)));
    assert_eq!(resolved.source("period"), Source::Layer(0));
    assert_eq!(resolved.setters("period"), &[0]);
    assert_eq!(resolved.source("level"), Source::Base);
    assert_eq!(
        resolved.warnings,
        vec![
            warning(
                1,
                WarningKind::DoesNotFit {
                    field: "period".into(),
                    problem: Problem::IntOutOfRange { min: 1, max: 500 },
                }
            ),
            warning(
                1,
                WarningKind::DoesNotFit {
                    field: "level".into(),
                    problem: Problem::WrongType { expected: "an f64" },
                }
            ),
        ]
    );
    assert_eq!(
        resolved.layer(1),
        Some(&ReadLayer {
            name: "Chart".into(),
            values: LayerValues::Applied(chart),
        })
    );
}

#[test]
fn a_name_the_schema_doesnt_have_is_skipped() {
    let values = Settings::new().with("smooth", true).with("period", 9_i64);
    let chart = bytes(&values);
    let resolved = resolved(&[layer("Chart", 2, &chart)]);
    assert_eq!(resolved.settings.get("smooth"), None);
    assert!(resolved.setters("smooth").is_empty());
    assert_eq!(
        resolved.warnings,
        vec![warning(
            0,
            WarningKind::Unknown {
                name: "smooth".into()
            }
        )]
    );
    assert_eq!(
        resolved.layer(0).map(|layer| &layer.values),
        Some(&LayerValues::Applied(values))
    );
}

#[test]
fn a_layer_from_an_older_version_is_migrated() {
    let values = bytes(&Settings::new().with("length", 9_i64).with("gone", 1_i64));
    let resolved = resolved(&[layer("Chart", 1, &values)]);
    assert_eq!(resolved.settings.get("period"), Some(&Setting::Int(9)));
    assert_eq!(resolved.source("period"), Source::Layer(0));
    assert_eq!(
        resolved.warnings,
        vec![warning(
            0,
            WarningKind::Dropped(Dropped {
                field: "gone".into(),
                value: Setting::Int(1),
                reason: DropReason::DoesNotFit(Problem::Unknown),
            })
        )]
    );
    assert_eq!(
        resolved.layer(0).map(|layer| &layer.values),
        Some(&LayerValues::Applied(Settings::new().with("period", 9_i64)))
    );
}

#[test]
fn a_layer_from_a_newer_version_isnt_applied() {
    let workspace = bytes(&Settings::new().with("period", 21_i64));
    let chart = bytes(&Settings::new().with("period", 9_i64));
    let resolved = resolved(&[layer("Workspace", 2, &workspace), layer("Chart", 3, &chart)]);
    assert_eq!(resolved.settings.get("period"), Some(&Setting::Int(21)));
    assert_eq!(resolved.setters("period"), &[0]);
    assert_eq!(resolved.warnings, vec![warning(1, WarningKind::Newer(3))]);
    assert_eq!(
        resolved.layer(1).map(|layer| &layer.values),
        Some(&LayerValues::Newer(3))
    );
}

#[test]
fn a_layer_that_doesnt_decode_isnt_applied() {
    let resolved = resolved(&[layer("Chart", 2, &[0x90])]);
    assert_eq!(resolved.settings, rsi().defaults());
    assert_eq!(
        resolved.warnings,
        vec![warning(
            0,
            WarningKind::Malformed(DecodeError::Malformed {
                expected: "settings: a map",
                at: 0
            })
        )]
    );
    assert_eq!(
        resolved.layer(0).map(|layer| &layer.values),
        Some(&LayerValues::Unreadable)
    );
}

#[test]
fn a_layer_past_the_byte_limit_isnt_decoded() {
    let at_limit = vec![0x90; MAX_LAYER_BYTES];
    let past_limit = vec![0x90; MAX_LAYER_BYTES + 1];
    let resolved = resolved(&[layer("At", 2, &at_limit), layer("Past", 2, &past_limit)]);
    assert_eq!(
        resolved.warnings,
        vec![
            warning(
                0,
                WarningKind::Malformed(DecodeError::Malformed {
                    expected: "settings: a map",
                    at: 0
                })
            ),
            warning(
                1,
                WarningKind::TooLarge {
                    len: MAX_LAYER_BYTES + 1
                }
            ),
        ]
    );
    assert_eq!(
        resolved.layer(1).map(|layer| &layer.values),
        Some(&LayerValues::Unreadable)
    );
}

#[test]
fn warnings_go_layer_by_layer_from_the_bottom() {
    let workspace = bytes(&Settings::new().with("extra", 1_i64).with("level", -1.0));
    let chart = bytes(&Settings::new().with("period", 0_i64));
    let resolved = resolved(&[layer("Workspace", 2, &workspace), layer("Chart", 2, &chart)]);
    let layers: Vec<usize> = resolved.warnings.iter().map(|w| w.layer).collect();
    assert_eq!(layers, vec![0, 0, 1]);
    assert!(matches!(
        resolved.warnings.first().map(|w| &w.kind),
        Some(WarningKind::DoesNotFit { .. })
    ));
    assert_eq!(resolved.layer(2), None);
    let names: Vec<&str> = resolved
        .layers()
        .iter()
        .map(|layer| layer.name.as_str())
        .collect();
    assert_eq!(names, ["Workspace", "Chart"]);
    assert_eq!(
        resolved.layer(0).map(|layer| layer.name.as_str()),
        Some("Workspace")
    );
}
