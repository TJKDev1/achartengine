use achart_abi::settings_schema::{
    Problem, Rename, StaticField, StaticGroup, StaticSettingsSchema, StaticStep, Step, ToSchema,
};
use achart_abi::{DecodeError, Setting, Settings, SettingsCodec, SettingsSchema};
use achart_core::{
    ChartId, ChartState, LayerScope, NodeDescription, NodeId, Owner, SavedGraph, SavedNode,
    SettingsLayer, WindowId,
};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::{
    DescriptionMismatch, FieldDiff, FieldDiffKind, LayerWarning, PresetId, SettingsDiff,
    check_description, check_saved_descriptions,
};
use crate::{DropReason, Dropped, Layer, MAX_LAYER_BYTES, WarningKind};

const RSI: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
    "Inputs",
    &[
        StaticField::int("period", "Period", 14, 1..=500, 1),
        StaticField::f64("level", "Level", 70.0, 0.0..=100.0, 1.0),
    ],
)]);

const STYLE: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::style(
    "Style",
    &[
        StaticField::colour("col", "Colour", "{plugin/acme.ind/accent}"),
        StaticField::line_style_token("dash", "Dash", "{plugin/acme.ind/dash}"),
    ],
)])
.with_version(1);

const EMA: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
    "Inputs",
    &[StaticField::int("span", "Span", 10, 1..=200, 1)],
)])
.with_version(2)
.with_steps(&[StaticStep::to(2)]);

/// RSI schema at settings version 2, renaming `length` to `period`.
fn rsi_v2() -> SettingsSchema {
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

fn encode(settings: &Settings) -> Vec<u8> {
    settings.encode().unwrap()
}

fn rsi_settings(period: i64, level: f64) -> Vec<u8> {
    encode(&Settings::new().with("period", period).with("level", level))
}

fn saved_node(id: usize, kind: &str, version: u32, settings: Vec<u8>) -> SavedNode {
    SavedNode {
        id: NodeId::from_index(id),
        description: NodeDescription {
            kind: kind.into(),
            settings,
            settings_version: version,
        },
    }
}

fn netstring_key(parts: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    for part in parts {
        out.extend_from_slice(part.len().to_string().as_bytes());
        out.push(b':');
        out.extend_from_slice(part.as_bytes());
        out.push(b',');
    }
    out
}

fn graph_layer(scope: LayerScope, version: u32, settings: &Settings) -> SettingsLayer {
    SettingsLayer {
        scope,
        version,
        values: encode(settings),
    }
}

/// Every scope and variant in ADR 0062's bottom-to-top stack order for node 4 on chart 3 in
/// window 7 (`BTCUSDT` at `1h`), with literal netstring keys and expected layer names.
const ORDERED_CHART_LAYERS: [(&[u8], &str, i64); 20] = [
    (b"8:acme.rsi,8:defaults,3:all,", "your defaults", 10),
    (
        b"8:acme.rsi,8:defaults,9:timeframe,2:1h,",
        "your defaults at 1h",
        11,
    ),
    (
        b"8:acme.rsi,8:defaults,6:symbol,7:BTCUSDT,",
        "your defaults for BTCUSDT",
        12,
    ),
    (
        b"8:acme.rsi,8:defaults,4:both,7:BTCUSDT,2:1h,",
        "your defaults for BTCUSDT at 1h",
        13,
    ),
    (b"8:acme.rsi,9:workspace,3:all,", "the workspace", 20),
    (
        b"8:acme.rsi,9:workspace,9:timeframe,2:1h,",
        "the workspace at 1h",
        21,
    ),
    (
        b"8:acme.rsi,9:workspace,6:symbol,7:BTCUSDT,",
        "the workspace for BTCUSDT",
        22,
    ),
    (
        b"8:acme.rsi,9:workspace,4:both,7:BTCUSDT,2:1h,",
        "the workspace for BTCUSDT at 1h",
        23,
    ),
    (b"8:acme.rsi,6:window,1:7,3:all,", "window 7", 30),
    (
        b"8:acme.rsi,6:window,1:7,9:timeframe,2:1h,",
        "window 7 at 1h",
        31,
    ),
    (
        b"8:acme.rsi,6:window,1:7,6:symbol,7:BTCUSDT,",
        "window 7 for BTCUSDT",
        32,
    ),
    (
        b"8:acme.rsi,6:window,1:7,4:both,7:BTCUSDT,2:1h,",
        "window 7 for BTCUSDT at 1h",
        33,
    ),
    (b"8:acme.rsi,5:chart,1:3,3:all,", "chart 3", 40),
    (
        b"8:acme.rsi,5:chart,1:3,9:timeframe,2:1h,",
        "chart 3 at 1h",
        41,
    ),
    (
        b"8:acme.rsi,5:chart,1:3,6:symbol,7:BTCUSDT,",
        "chart 3 for BTCUSDT",
        42,
    ),
    (
        b"8:acme.rsi,5:chart,1:3,4:both,7:BTCUSDT,2:1h,",
        "chart 3 for BTCUSDT at 1h",
        43,
    ),
    (b"8:acme.rsi,4:node,1:4,3:all,", "node 4", 50),
    (
        b"8:acme.rsi,4:node,1:4,9:timeframe,2:1h,",
        "node 4 at 1h",
        51,
    ),
    (
        b"8:acme.rsi,4:node,1:4,6:symbol,7:BTCUSDT,",
        "node 4 for BTCUSDT",
        52,
    ),
    (
        b"8:acme.rsi,4:node,1:4,4:both,7:BTCUSDT,2:1h,",
        "node 4 for BTCUSDT at 1h",
        53,
    ),
];

fn layer_scope_for(index: usize, window: WindowId, chart: ChartId, node_id: NodeId) -> LayerScope {
    match index / 4 {
        0 | 1 => LayerScope::Workspace,
        2 => LayerScope::Window(window),
        3 => LayerScope::Chart(chart),
        _ => LayerScope::Node(node_id),
    }
}

fn insert_unrelated_layers(saved: &mut SavedGraph, window: WindowId, chart: ChartId) {
    let unrelated: [(&[u8], LayerScope, i64); 6] = [
        (
            b"12:achart.theme,6:window,1:7,3:all,",
            LayerScope::Window(window),
            99,
        ),
        (b"8:acme.ema,9:workspace,3:all,", LayerScope::Workspace, 98),
        (
            b"8:acme.rsi,5:chart,1:3,6:symbol,7:ETHUSDT,",
            LayerScope::Chart(chart),
            97,
        ),
        (
            b"8:acme.rsi,5:chart,1:9,3:all,",
            LayerScope::Chart(ChartId(9)),
            96,
        ),
        (
            b"8:acme.rsi,6:window,1:8,3:all,",
            LayerScope::Window(WindowId(8)),
            95,
        ),
        (
            b"8:acme.rsi,4:node,1:5,3:all,",
            LayerScope::Node(NodeId::from_index(5)),
            94,
        ),
    ];
    for (key, scope, value) in unrelated {
        saved.layers.insert(
            key.to_vec(),
            graph_layer(scope, 1, &Settings::new().with("period", value)),
        );
    }
}

#[test]
fn preset_keys_distinguish_sources_and_require_a_valid_name_and_length() {
    let node = NodeId::from_index(4);
    let read = |key: &[u8]| PresetId::from_key(key, "acme.rsi", node);
    let builtin = PresetId::BuiltIn("fast".into());
    let user = PresetId::User("fast".into());
    assert_eq!(builtin.to_string(), "built-in preset fast");
    assert_eq!(user.to_string(), "preset fast");
    assert_eq!(
        read(b"8:acme.rsi,6:preset,1:4,7:builtin,4:fast,"),
        Some(builtin)
    );
    assert_eq!(read(b"8:acme.rsi,6:preset,1:4,4:user,4:fast,"), Some(user));
    assert_eq!(read(b"8:acme.rsi,6:preset,1:4,4:user,4:a/bc,"), None);
    assert_eq!(read(b"8:acme.rsi,6:preset,1:4,4:user,3:fast,"), None);
}

#[test]
fn a_saved_preset_only_supplies_values_to_its_own_node() {
    let schema = RSI.to_schema();
    let mut saved = SavedGraph {
        nodes: vec![saved_node(4, "acme.rsi", 1, rsi_settings(7, 70.0))],
        ..SavedGraph::default()
    };
    let node = NodeId::from_index(4);
    let key = PresetId::User("fast".into()).key("acme.rsi", node);
    for (owner, matches) in [(node, true), (NodeId::from_index(5), false)] {
        saved.layers.insert(
            key.clone(),
            graph_layer(
                LayerScope::Node(owner),
                1,
                &Settings::new().with("period", 7_i64),
            ),
        );
        assert_eq!(
            check_saved_descriptions(&saved, |_| Some(&schema)).is_empty(),
            matches
        );
    }
}

#[test]
fn matching_defaults_produces_no_warnings() {
    let schema = RSI.to_schema();
    let saved = SavedGraph {
        nodes: vec![saved_node(0, "acme.rsi", 1, rsi_settings(14, 70.0))],
        ..SavedGraph::default()
    };
    let warnings = check_saved_descriptions(&saved, |kind| (kind == "acme.rsi").then_some(&schema));
    assert_eq!(warnings, Vec::new(), "defaults match with no saved layers");
}

#[test]
fn own_plugin_token_defaults_and_layers_match() {
    let schema = STYLE.to_schema();
    let default_desc = encode(
        &Settings::new()
            .with("col", "{plugin/acme.ind/accent}")
            .with("dash", "{plugin/acme.ind/dash}"),
    );
    let node = saved_node(0, "acme.ind", 1, default_desc);
    assert_eq!(
        check_description(&node, &schema, &[]),
        None,
        "own plugin token defaults match"
    );

    let own_override = encode(&Settings::new().with("col", "{plugin/acme.ind/alt}"));
    let own_desc = encode(
        &Settings::new()
            .with("col", "{plugin/acme.ind/alt}")
            .with("dash", "{plugin/acme.ind/dash}"),
    );
    let own_node = saved_node(0, "acme.ind", 1, own_desc);
    let own_layer = [Layer {
        name: "the workspace",
        version: 1,
        values: &own_override,
    }];
    assert_eq!(
        check_description(&own_node, &schema, &own_layer),
        None,
        "own plugin token in layer is accepted"
    );
}

#[test]
fn foreign_plugin_token_in_layer_is_rejected_and_reports_mismatch() {
    let schema = STYLE.to_schema();
    let foreign_values = encode(&Settings::new().with("col", "{plugin/other.ind/alt}"));
    let foreign_desc = encode(
        &Settings::new()
            .with("col", "{plugin/other.ind/alt}")
            .with("dash", "{plugin/acme.ind/dash}"),
    );
    let foreign_node = saved_node(0, "acme.ind", 1, foreign_desc);
    let foreign_layer = [Layer {
        name: "the workspace",
        version: 1,
        values: &foreign_values,
    }];
    assert_eq!(
        check_description(&foreign_node, &schema, &foreign_layer),
        Some(DescriptionMismatch {
            node: NodeId::from_index(0),
            kind: "acme.ind".into(),
            saved_version: 1,
            schema_version: 1,
            settings: SettingsDiff::Fields(vec![FieldDiff {
                name: "col".into(),
                kind: FieldDiffKind::Changed {
                    saved: Setting::Str("{plugin/other.ind/alt}".into()),
                    resolved: Setting::Str("{plugin/acme.ind/accent}".into()),
                },
            }]),
            layer_warnings: vec![LayerWarning {
                layer: "the workspace".into(),
                kind: WarningKind::DoesNotFit {
                    field: "col".into(),
                    problem: Problem::NotAColour,
                },
            }],
        }),
        "foreign plugin token in layer is rejected and description mismatch is reported"
    );
}

#[test]
fn hand_edited_values_missing_fields_and_unknown_keys_report_in_deterministic_order() {
    let schema = RSI.to_schema();
    let edited = encode(
        &Settings::new()
            .with("level", 85.5)
            .with("zeta", true)
            .with("alpha", "hand"),
    );
    let node = saved_node(2, "acme.rsi", 1, edited);
    let mismatch = check_description(&node, &schema, &[]).unwrap();
    assert_eq!(
        mismatch,
        DescriptionMismatch {
            node: NodeId::from_index(2),
            kind: "acme.rsi".into(),
            saved_version: 1,
            schema_version: 1,
            settings: SettingsDiff::Fields(vec![
                FieldDiff {
                    name: "period".into(),
                    kind: FieldDiffKind::Missing {
                        resolved: Setting::Int(14),
                    },
                },
                FieldDiff {
                    name: "level".into(),
                    kind: FieldDiffKind::Changed {
                        saved: Setting::F64(85.5),
                        resolved: Setting::F64(70.0),
                    },
                },
                FieldDiff {
                    name: "alpha".into(),
                    kind: FieldDiffKind::Unknown {
                        saved: Setting::Str("hand".into()),
                    },
                },
                FieldDiff {
                    name: "zeta".into(),
                    kind: FieldDiffKind::Unknown {
                        saved: Setting::Bool(true),
                    },
                },
            ]),
            layer_warnings: Vec::new(),
        },
        "schema fields in schema order, then unknown fields in byte order"
    );
}

#[test]
fn type_difference_float_zeros_and_nan_are_compared_correctly() {
    let schema = RSI.to_schema();

    let wrong_type = encode(&Settings::new().with("period", 14_i64).with("level", 70_i64));
    let mismatch = check_description(&saved_node(0, "acme.rsi", 1, wrong_type), &schema, &[])
        .expect("int vs f64 must differ");
    assert_eq!(
        mismatch.settings,
        SettingsDiff::Fields(vec![FieldDiff {
            name: "level".into(),
            kind: FieldDiffKind::Changed {
                saved: Setting::Int(70),
                resolved: Setting::F64(70.0),
            },
        }]),
        "different setting types do not match"
    );
    assert_eq!(
        mismatch.to_string(),
        "node 0 (acme.rsi): `level` is 70, layers resolve to 70.0",
        "int vs f64 display distinguishes whole-number floats"
    );

    let zero_layer = encode(&Settings::new().with("level", 0.0));
    let neg_zero = saved_node(0, "acme.rsi", 1, rsi_settings(14, -0.0));
    assert_eq!(
        check_description(
            &neg_zero,
            &schema,
            &[Layer {
                name: "the workspace",
                version: 1,
                values: &zero_layer,
            }],
        ),
        None,
        "-0.0 and +0.0 are the same setting"
    );

    let nan_node = saved_node(0, "acme.rsi", 1, rsi_settings(14, f64::NAN));
    let nan_mismatch =
        check_description(&nan_node, &schema, &[]).expect("NaN must mismatch finite 70.0");
    assert!(
        matches!(
            nan_mismatch.settings,
            SettingsDiff::Fields(ref diffs)
                if diffs.len() == 1
                    && diffs[0].name == "level"
                    && matches!(
                        diffs[0].kind,
                        FieldDiffKind::Changed {
                            saved: Setting::F64(saved),
                            resolved: Setting::F64(resolved),
                        } if saved.is_nan() && resolved.to_bits() == 70.0_f64.to_bits()
                    )
        ),
        "unexpected NaN mismatch: {nan_mismatch:?}"
    );
}

#[test]
fn non_canonical_msgpack_key_order_still_matches() {
    let mut bytes = vec![0x82];
    bytes.push(0xa6);
    bytes.extend_from_slice(b"period");
    bytes.push(14);
    bytes.push(0xa5);
    bytes.extend_from_slice(b"level");
    bytes.push(0xcb);
    bytes.extend_from_slice(&70.0_f64.to_be_bytes());

    let schema = RSI.to_schema();
    let node = saved_node(0, "acme.rsi", 1, bytes);
    assert_eq!(
        check_description(&node, &schema, &[]),
        None,
        "decoded comparison is independent of map key order"
    );
}

#[test]
fn malformed_description_bytes_report_decode_error() {
    let schema = rsi_v2();
    let bad = saved_node(0, "acme.rsi", 2, vec![0x90]);
    assert_eq!(
        check_description(&bad, &schema, &[]),
        Some(DescriptionMismatch {
            node: NodeId::from_index(0),
            kind: "acme.rsi".into(),
            saved_version: 2,
            schema_version: 2,
            settings: SettingsDiff::Malformed(DecodeError::Malformed {
                expected: "settings: a map",
                at: 0,
            }),
            layer_warnings: Vec::new(),
        }),
        "malformed description reports DecodeError"
    );

    let empty_schema = SettingsSchema::default();
    let empty_bytes = saved_node(1, "acme.empty", 1, Vec::new());
    assert!(
        matches!(
            check_description(&empty_bytes, &empty_schema, &[]),
            Some(DescriptionMismatch {
                settings: SettingsDiff::Malformed(_),
                ..
            })
        ),
        "empty byte slice is not a valid MessagePack map"
    );
    let valid_empty = saved_node(1, "acme.empty", 1, encode(&Settings::new()));
    assert_eq!(
        check_description(&valid_empty, &empty_schema, &[]),
        None,
        "encoded empty Settings matches empty schema"
    );
}

#[test]
fn duplicate_key_and_trailing_byte_descriptions_report_decode_error() {
    let schema = RSI.to_schema();

    let mut duplicate = vec![0x82, 0xa6];
    duplicate.extend_from_slice(b"period");
    duplicate.push(14);
    duplicate.push(0xa6);
    duplicate.extend_from_slice(b"period");
    duplicate.push(21);
    assert_eq!(
        check_description(&saved_node(0, "acme.rsi", 1, duplicate), &schema, &[]),
        Some(DescriptionMismatch {
            node: NodeId::from_index(0),
            kind: "acme.rsi".into(),
            saved_version: 1,
            schema_version: 1,
            settings: SettingsDiff::Malformed(DecodeError::Malformed {
                expected: "a setting's name: a str not used before",
                at: 9,
            }),
            layer_warnings: Vec::new(),
        }),
        "duplicate key in description reports DecodeError::Malformed"
    );

    let mut trailing = rsi_settings(14, 70.0);
    let trailing_at = trailing.len();
    trailing.push(0x00);
    assert_eq!(
        check_description(&saved_node(1, "acme.rsi", 1, trailing), &schema, &[]),
        Some(DescriptionMismatch {
            node: NodeId::from_index(1),
            kind: "acme.rsi".into(),
            saved_version: 1,
            schema_version: 1,
            settings: SettingsDiff::Malformed(DecodeError::TrailingBytes { at: trailing_at }),
            layer_warnings: Vec::new(),
        }),
        "trailing byte after settings map reports DecodeError::TrailingBytes"
    );
}

#[test]
fn version_mismatch_warns_even_when_settings_values_match() {
    let schema = rsi_v2();
    let old_version = saved_node(0, "acme.rsi", 1, rsi_settings(14, 70.0));
    assert_eq!(
        check_description(&old_version, &schema, &[]),
        Some(DescriptionMismatch {
            node: NodeId::from_index(0),
            kind: "acme.rsi".into(),
            saved_version: 1,
            schema_version: 2,
            settings: SettingsDiff::Matches,
            layer_warnings: Vec::new(),
        }),
        "version mismatch alone emits a warning with SettingsDiff::Matches"
    );
}

fn chart_graph_with_v1_layer(node: SavedNode) -> SavedGraph {
    let chart = ChartId(0);
    let window = WindowId(1);
    let v1_layer = Settings::new().with("length", 9_i64).with("gone", 1_i64);
    SavedGraph {
        nodes: vec![node],
        windows: BTreeSet::from([window]),
        charts: BTreeMap::from([(
            chart,
            ChartState {
                symbol: "BTCUSDT".into(),
                timeframe: "1h".into(),
                window,
            },
        )]),
        owners: BTreeMap::from([(NodeId::from_index(0), Owner::Chart(chart))]),
        layers: BTreeMap::from([(
            netstring_key(&["acme.rsi", "chart", "0", "all"]),
            graph_layer(LayerScope::Chart(chart), 1, &v1_layer),
        )]),
        ..SavedGraph::default()
    }
}

#[test]
fn migrated_older_layer_warns_when_description_is_pre_migration_and_matches_when_updated() {
    let schema = rsi_v2();
    let pre_migration = encode(
        &Settings::new()
            .with("length", 9_i64)
            .with("level", 70.0)
            .with("gone", 1_i64),
    );
    let saved_old = chart_graph_with_v1_layer(saved_node(0, "acme.rsi", 1, pre_migration));
    let warnings =
        check_saved_descriptions(&saved_old, |kind| (kind == "acme.rsi").then_some(&schema));
    assert_eq!(
        warnings,
        vec![DescriptionMismatch {
            node: NodeId::from_index(0),
            kind: "acme.rsi".into(),
            saved_version: 1,
            schema_version: 2,
            settings: SettingsDiff::Fields(vec![
                FieldDiff {
                    name: "period".into(),
                    kind: FieldDiffKind::Missing {
                        resolved: Setting::Int(9),
                    },
                },
                FieldDiff {
                    name: "gone".into(),
                    kind: FieldDiffKind::Unknown {
                        saved: Setting::Int(1),
                    },
                },
                FieldDiff {
                    name: "length".into(),
                    kind: FieldDiffKind::Unknown {
                        saved: Setting::Int(9),
                    },
                },
            ]),
            layer_warnings: vec![LayerWarning {
                layer: "chart 0".into(),
                kind: WarningKind::Dropped(Dropped {
                    field: "gone".into(),
                    value: Setting::Int(1),
                    reason: DropReason::DoesNotFit(Problem::Unknown),
                }),
            }],
        }],
        "pre-migration description warns with field diffs and migration drop warning"
    );

    let saved_updated =
        chart_graph_with_v1_layer(saved_node(0, "acme.rsi", 2, rsi_settings(9, 70.0)));
    assert_eq!(
        check_saved_descriptions(&saved_updated, |kind| (kind == "acme.rsi")
            .then_some(&schema)),
        Vec::new(),
        "updated description matching migrated layers produces no mismatch"
    );
}

#[test]
fn newer_layers_are_skipped_per_adr_0062() {
    let schema = rsi_v2();
    let newer_bytes = encode(&Settings::new().with("period", 9_i64));
    let workspace_bytes = encode(&Settings::new().with("period", 21_i64));
    let layers = [
        Layer {
            name: "the workspace",
            version: 2,
            values: &workspace_bytes,
        },
        Layer {
            name: "chart 0",
            version: 3,
            values: &newer_bytes,
        },
    ];
    let matching = saved_node(0, "acme.rsi", 2, rsi_settings(21, 70.0));
    assert_eq!(
        check_description(&matching, &schema, &layers),
        None,
        "newer layer skipped leaves matching description clean"
    );

    let from_newer = saved_node(0, "acme.rsi", 3, rsi_settings(9, 70.0));
    let mismatch = check_description(&from_newer, &schema, &layers).unwrap();
    assert_eq!(mismatch.saved_version, 3);
    assert_eq!(mismatch.schema_version, 2);
    assert_eq!(
        mismatch.settings,
        SettingsDiff::Fields(vec![FieldDiff {
            name: "period".into(),
            kind: FieldDiffKind::Changed {
                saved: Setting::Int(9),
                resolved: Setting::Int(21),
            },
        }])
    );
    assert_eq!(
        mismatch.layer_warnings,
        vec![LayerWarning {
            layer: "chart 0".into(),
            kind: WarningKind::Newer(3),
        }]
    );
}

#[test]
fn oversized_layer_warning_surfaces_on_mismatch() {
    let schema = rsi_v2();
    let oversized = vec![0x80; MAX_LAYER_BYTES + 1];
    let bad_layer = [Layer {
        name: "node 0",
        version: 2,
        values: &oversized,
    }];
    let mismatch = check_description(
        &saved_node(0, "acme.rsi", 2, rsi_settings(99, 70.0)),
        &schema,
        &bad_layer,
    )
    .unwrap();
    assert_eq!(
        mismatch.layer_warnings,
        vec![LayerWarning {
            layer: "node 0".into(),
            kind: WarningKind::TooLarge {
                len: MAX_LAYER_BYTES + 1,
            },
        }]
    );
}

#[test]
fn full_adr_0062_stack_precedence_and_layer_names_for_chart_owned_node() {
    let schema = RSI.to_schema();
    let window = WindowId(7);
    let chart = ChartId(3);
    let node_id = NodeId::from_index(4);

    let mut saved = SavedGraph {
        nodes: vec![saved_node(4, "acme.rsi", 1, rsi_settings(14, 70.0))],
        windows: BTreeSet::from([window]),
        charts: BTreeMap::from([(
            chart,
            ChartState {
                symbol: "BTCUSDT".into(),
                timeframe: "1h".into(),
                window,
            },
        )]),
        owners: BTreeMap::from([(node_id, Owner::Chart(chart))]),
        ..SavedGraph::default()
    };
    insert_unrelated_layers(&mut saved, window, chart);
    assert_eq!(
        check_saved_descriptions(&saved, |kind| (kind == "acme.rsi").then_some(&schema)),
        Vec::new(),
        "unrelated layers do not affect the node"
    );

    let mut expected_names = Vec::new();
    for (index, (key, expected_name, period)) in ORDERED_CHART_LAYERS.into_iter().enumerate() {
        let scope = layer_scope_for(index, window, chart, node_id);
        let marker = format!("unknown_{period}");
        saved.layers.insert(
            key.to_vec(),
            graph_layer(
                scope,
                1,
                &Settings::new()
                    .with("period", period)
                    .with(marker.as_str(), true),
            ),
        );
        expected_names.push((String::from(expected_name), marker));

        let warnings =
            check_saved_descriptions(&saved, |kind| (kind == "acme.rsi").then_some(&schema));
        assert_eq!(
            warnings.len(),
            1,
            "{expected_name}: stale description warns"
        );
        assert_resolved_period(&warnings[0], period, expected_name);
        assert_eq!(
            unknown_warning_names(&warnings[0]),
            expected_names,
            "{expected_name}: layer names and order"
        );

        saved.nodes[0].description.settings = rsi_settings(period, 70.0);
        assert_eq!(
            check_saved_descriptions(&saved, |kind| (kind == "acme.rsi").then_some(&schema)),
            Vec::new(),
            "{expected_name}: updated description matches"
        );
    }
}

fn assert_resolved_period(mismatch: &DescriptionMismatch, period: i64, case: &str) {
    assert!(
        matches!(
            mismatch.settings,
            SettingsDiff::Fields(ref diffs)
                if diffs.len() == 1
                    && diffs[0].name == "period"
                    && matches!(
                        diffs[0].kind,
                        FieldDiffKind::Changed {
                            resolved: Setting::Int(resolved),
                            ..
                        } if resolved == period
                    )
        ),
        "{case}: expected resolved period {period}, got {:?}",
        mismatch.settings
    );
}

fn unknown_warning_names(mismatch: &DescriptionMismatch) -> Vec<(String, String)> {
    mismatch
        .layer_warnings
        .iter()
        .map(|warning| match &warning.kind {
            WarningKind::Unknown { name } => (warning.layer.clone(), name.clone()),
            WarningKind::TooLarge { .. }
            | WarningKind::Malformed(_)
            | WarningKind::Newer(_)
            | WarningKind::Dropped(_)
            | WarningKind::DoesNotFit { .. } => {
                panic!("expected Unknown warning, got {:?}", warning.kind)
            }
        })
        .collect()
}

#[test]
fn window_owned_unowned_and_missing_chart_owners_resolve_only_their_scopes() {
    let schema = RSI.to_schema();
    let window = WindowId(2);
    let missing_chart = ChartId(9);
    let period = |value: i64| Settings::new().with("period", value);
    let layers = BTreeMap::from([
        (
            netstring_key(&["acme.rsi", "workspace", "all"]),
            graph_layer(LayerScope::Workspace, 1, &period(20)),
        ),
        (
            netstring_key(&["acme.rsi", "window", "2", "all"]),
            graph_layer(LayerScope::Window(window), 1, &period(30)),
        ),
        (
            netstring_key(&["acme.rsi", "window", "2", "symbol", "BTCUSDT"]),
            graph_layer(LayerScope::Window(window), 1, &period(35)),
        ),
        (
            netstring_key(&["acme.rsi", "chart", "9", "all"]),
            graph_layer(LayerScope::Chart(missing_chart), 1, &period(40)),
        ),
    ]);

    let mut saved = SavedGraph {
        nodes: vec![
            saved_node(0, "acme.rsi", 1, rsi_settings(30, 70.0)),
            saved_node(1, "acme.rsi", 1, rsi_settings(20, 70.0)),
            saved_node(2, "acme.rsi", 1, rsi_settings(40, 70.0)),
        ],
        windows: BTreeSet::from([window]),
        owners: BTreeMap::from([
            (NodeId::from_index(0), Owner::Window(window)),
            (NodeId::from_index(2), Owner::Chart(missing_chart)),
        ]),
        layers,
        ..SavedGraph::default()
    };
    let lookup = |kind: &str| (kind == "acme.rsi").then_some(&schema);
    assert_eq!(
        check_saved_descriptions(&saved, lookup),
        Vec::new(),
        "window-owned, unowned, and chart-without-state nodes match their stacks"
    );

    saved.nodes[0].description.settings = rsi_settings(20, 70.0);
    let warnings = check_saved_descriptions(&saved, lookup);
    assert_eq!(warnings.len(), 1, "window-owned node mismatch detected");
    assert_eq!(warnings[0].node, NodeId::from_index(0));
}

#[test]
fn netstring_keys_handle_utf8_delimiters_and_empty_parts() {
    let schema = RSI.to_schema();
    let window = WindowId(0);
    let (utf8_chart, empty_chart) = (ChartId(0), ChartId(1));
    let layer = |chart, period: i64| {
        graph_layer(
            LayerScope::Chart(chart),
            1,
            &Settings::new().with("period", period),
        )
    };
    let chart = |symbol: &str, timeframe: &str| ChartState {
        symbol: symbol.into(),
        timeframe: timeframe.into(),
        window,
    };

    // Byte lengths (not char counts) frame UTF-8 and delimiter characters (`:`, `,`):
    // "BTC:€," is 8 bytes, "1:h,分" is 7 bytes.
    let utf8_key = "8:acme.rsi,5:chart,1:0,4:both,8:BTC:€,,7:1:h,分,".as_bytes();
    let mut saved = SavedGraph {
        nodes: vec![
            saved_node(0, "acme.rsi", 1, rsi_settings(14, 70.0)),
            saved_node(1, "acme.rsi", 1, rsi_settings(14, 70.0)),
        ],
        windows: BTreeSet::from([window]),
        charts: BTreeMap::from([
            (utf8_chart, chart("BTC:€,", "1:h,分")),
            (empty_chart, chart("", "")),
        ]),
        owners: BTreeMap::from([
            (NodeId::from_index(0), Owner::Chart(utf8_chart)),
            (NodeId::from_index(1), Owner::Chart(empty_chart)),
        ]),
        layers: BTreeMap::from([
            (utf8_key.to_vec(), layer(utf8_chart, 33)),
            (
                b"8:acme.rsi,5:chart,1:1,9:timeframe,0:,".to_vec(),
                layer(empty_chart, 21),
            ),
            (
                b"8:acme.rsi,5:chart,1:1,6:symbol,0:,".to_vec(),
                layer(empty_chart, 22),
            ),
            (
                b"8:acme.rsi,5:chart,1:1,4:both,0:,0:,".to_vec(),
                layer(empty_chart, 23),
            ),
        ]),
        ..SavedGraph::default()
    };

    let lookup = |kind: &str| (kind == "acme.rsi").then_some(&schema);
    let warnings = check_saved_descriptions(&saved, lookup);
    assert_eq!(warnings.len(), 2, "both stale descriptions must warn");
    assert_resolved_period(&warnings[0], 33, "utf8 and delimiter netstring key");
    assert_resolved_period(&warnings[1], 23, "empty symbol and timeframe netstring key");

    saved.nodes[0].description.settings = rsi_settings(33, 70.0);
    saved.nodes[1].description.settings = rsi_settings(23, 70.0);
    assert_eq!(check_saved_descriptions(&saved, lookup), Vec::new());
}

#[test]
fn multiple_nodes_skip_missing_schemas_and_keep_saved_order() {
    let rsi = RSI.to_schema();
    let ema = EMA.to_schema();

    let saved = SavedGraph {
        nodes: vec![
            saved_node(0, "built-in.bars", 99, vec![0xff]),
            saved_node(1, "acme.rsi", 1, rsi_settings(50, 70.0)),
            saved_node(2, "acme.rsi", 1, rsi_settings(14, 70.0)),
            saved_node(
                3,
                "acme.ema",
                1,
                encode(&Settings::new().with("span", 10_i64)),
            ),
        ],
        ..SavedGraph::default()
    };

    let warnings = check_saved_descriptions(&saved, |kind| match kind {
        "acme.rsi" => Some(&rsi),
        "acme.ema" => Some(&ema),
        _ => None,
    });
    let reported: Vec<(NodeId, &str)> = warnings
        .iter()
        .map(|warning| (warning.node, warning.kind.as_str()))
        .collect();
    assert_eq!(
        reported,
        vec![
            (NodeId::from_index(1), "acme.rsi"),
            (NodeId::from_index(3), "acme.ema"),
        ],
        "missing schema and matching node skipped; mismatches stay in saved order"
    );
}

#[test]
fn display_formats_changed_fields_for_every_setting_type() {
    let mismatch = DescriptionMismatch {
        node: NodeId::from_index(0),
        kind: "acme.plugin".into(),
        saved_version: 1,
        schema_version: 1,
        settings: SettingsDiff::Fields(vec![
            FieldDiff {
                name: "enabled".into(),
                kind: FieldDiffKind::Changed {
                    saved: Setting::Bool(false),
                    resolved: Setting::Bool(true),
                },
            },
            FieldDiff {
                name: "period".into(),
                kind: FieldDiffKind::Changed {
                    saved: Setting::Int(50),
                    resolved: Setting::Int(14),
                },
            },
            FieldDiff {
                name: "level".into(),
                kind: FieldDiffKind::Changed {
                    saved: Setting::F64(80.5),
                    resolved: Setting::F64(70.0),
                },
            },
            FieldDiff {
                name: "column".into(),
                kind: FieldDiffKind::Changed {
                    saved: Setting::Str("open".into()),
                    resolved: Setting::Str("close".into()),
                },
            },
        ]),
        layer_warnings: Vec::new(),
    };
    assert_eq!(
        mismatch.to_string(),
        "node 0 (acme.plugin): `enabled` is false, layers resolve to true; `period` is 50, \
         layers resolve to 14; `level` is 80.5, layers resolve to 70.0; `column` is \"open\", \
         layers resolve to \"close\""
    );
}

fn mismatch_for(node: usize, saved_version: u32, settings: SettingsDiff) -> DescriptionMismatch {
    DescriptionMismatch {
        node: NodeId::from_index(node),
        kind: "acme.rsi".into(),
        saved_version,
        schema_version: 2,
        settings,
        layer_warnings: Vec::new(),
    }
}

#[test]
fn display_formats_version_missing_unknown_and_malformed_shapes() {
    let decode_err = DecodeError::Malformed {
        expected: "settings: a map",
        at: 0,
    };
    let cases = [
        (
            mismatch_for(1, 1, SettingsDiff::Matches),
            "node 1 (acme.rsi): settings version is 1, schema is at version 2",
        ),
        (
            mismatch_for(
                2,
                1,
                SettingsDiff::Fields(vec![
                    FieldDiff {
                        name: "period".into(),
                        kind: FieldDiffKind::Missing {
                            resolved: Setting::Int(9),
                        },
                    },
                    FieldDiff {
                        name: "length".into(),
                        kind: FieldDiffKind::Unknown {
                            saved: Setting::Int(9),
                        },
                    },
                ]),
            ),
            "node 2 (acme.rsi): settings version is 1, schema is at version 2; `period` is \
             missing, layers resolve to 9; `length` is 9, not in the schema",
        ),
        (
            mismatch_for(3, 2, SettingsDiff::Malformed(decode_err.clone())),
            "node 3 (acme.rsi): settings don't decode: expected settings: a map at byte 0",
        ),
        (
            mismatch_for(4, 1, SettingsDiff::Malformed(decode_err)),
            "node 4 (acme.rsi): settings version is 1, schema is at version 2; settings don't \
             decode: expected settings: a map at byte 0",
        ),
    ];
    for (mismatch, expected) in cases {
        assert_eq!(mismatch.to_string(), expected);
    }
}
