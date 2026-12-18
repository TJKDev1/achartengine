use achart_abi::settings_schema::ToSchema;
use achart_abi::settings_schema::{
    LineStyle, Problem, Rename, StaticChoice, StaticField, StaticGroup, StaticSettingsSchema, Step,
};
use achart_abi::{DecodeError, Setting, Settings, SettingsCodec, SettingsSchema};
use alloc::vec;
use alloc::vec::Vec;

use super::{
    DropReason, Dropped, Layer, LayerValues, MAX_LAYER_BYTES, Migration, ReadLayer, Resolved,
    Source, Warning, WarningKind, migrate_for, resolve, resolve_for,
};
use crate::check_settings;

const RSI: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
    "Inputs",
    &[
        StaticField::int("period", "Period", 14, 1..=500, 1),
        StaticField::f64("level", "Level", 70.0, 0.0..=100.0, 1.0),
    ],
)]);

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
    assert_eq!(MAX_LAYER_BYTES, 65_536, "64 KiB");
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

const KINDS: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
    "Style",
    &[
        StaticField::choice(
            "shape",
            "Shape",
            "line",
            &[
                StaticChoice {
                    value: "line",
                    label: "Line",
                },
                StaticChoice {
                    value: "area",
                    label: "Area",
                },
            ],
        ),
        StaticField::colour("colour", "Colour", "#2962ff"),
        StaticField::line_style("style", "Style", LineStyle::Solid),
        StaticField::column("column", "Source", "close", &[]),
        StaticField::text("label", "Label", "MA"),
    ],
)]);

/// Values to try for each field of [`KINDS`]: some fit it, and some don't.
fn candidates(field: &str) -> Vec<Setting> {
    let text = |value: &str| Setting::Str(value.into());
    let fitting: &[&str] = match field {
        "shape" => &["line", "area"],
        "colour" => &["#ff0000", "#00ff0080"],
        "style" => &["dashed", "dotted"],
        "column" => &["high", "low"],
        _ => &["", "RSI 14"],
    };
    let unfit: &[&str] = match field {
        "shape" => &["bars", ""],
        "colour" => &["red", "#12345"],
        "style" => &["wavy", "{dash.series-2}x"],
        "column" => &[""],
        _ => &[],
    };
    fitting
        .iter()
        .chain(unfit)
        .map(|value| text(value))
        .chain([Setting::Int(1), Setting::Bool(true)])
        .collect()
}

#[test]
fn every_stack_resolves_to_settings_that_pass_check_settings() {
    // Stacks of up to 3 layers, each field in each layer absent or one of its candidates,
    // picked by a fixed sequence of numbers (SplitMix64), so the run is the same every time.
    let schema = KINDS.to_schema();
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = |below: usize| {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        usize::try_from((z ^ (z >> 31)) % u64::try_from(below).unwrap()).unwrap()
    };
    for _ in 0..500 {
        let stack: Vec<Settings> = (0..next(4))
            .map(|_| {
                schema.fields().fold(Settings::new(), |values, field| {
                    let candidates = candidates(&field.name);
                    match candidates.get(next(candidates.len() + 1)) {
                        Some(value) => values.with(field.name.as_str(), value.clone()),
                        None => values,
                    }
                })
            })
            .collect();
        let encoded: Vec<Vec<u8>> = stack.iter().map(bytes).collect();
        let layers: Vec<Layer<'_>> = encoded.iter().map(|values| layer("L", 1, values)).collect();
        let resolved = resolve(&schema, &layers);
        assert_eq!(
            check_settings(&schema, &bytes(&resolved.settings)),
            Ok(resolved.settings.clone()),
            "{stack:?}"
        );
        for field in schema.fields() {
            let topmost = stack.iter().rev().find_map(|values| {
                let value = values.get(&field.name)?;
                field.check(Some(value)).is_ok().then_some(value)
            });
            let expected = topmost.cloned().unwrap_or_else(|| field.default_value());
            assert_eq!(
                resolved.settings.get(&field.name),
                Some(&expected),
                "{stack:?}"
            );
        }
    }
}

#[test]
fn resolve_for_and_migrate_for_keep_own_plugin_tokens_and_skip_others() {
    const V2: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::style(
        "Style",
        &[
            StaticField::colour("col", "Colour", "{color.series-1}"),
            StaticField::line_style_token("dash", "Dash", "{dash.series-1}"),
        ],
    )])
    .with_version(2)
    .with_steps(&[achart_abi::settings_schema::StaticStep::to(2)]);
    let schema = V2.to_schema();
    let own = Settings::new()
        .with("col", "{plugin/acme.ind/accent}")
        .with("dash", "{plugin/acme.ind/dash}");
    let other = Settings::new()
        .with("col", "{plugin/other.ind/accent}")
        .with("dash", "{color.live}");
    assert_eq!(
        migrate_for(&schema, 1, own.clone(), Some("acme.ind")),
        Migration::Current {
            values: own.clone(),
            dropped: Vec::new(),
        },
        "own plugin tokens survive migration"
    );
    let own_bytes = bytes(&own);
    let other_bytes = bytes(&other);
    let layers = [layer("Own", 1, &own_bytes), layer("Bad", 2, &other_bytes)];
    let resolved = resolve_for(&schema, &layers, Some("acme.ind"));
    assert_eq!(resolved.settings, own, "own layer wins over invalid top");
    assert_eq!(
        resolved.warnings.len(),
        2,
        "other plugin and host-only tokens skipped with warnings"
    );
}
