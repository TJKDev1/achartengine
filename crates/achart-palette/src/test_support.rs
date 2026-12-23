//! Shared test fixtures for `achart-palette` unit tests.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::commands::{Command, CommandFlags};
use achart_abi::manifest::{Manifest, Permission, Role};
use achart_abi::settings_schema::{
    Choice, Field, FieldKind, Group, GroupRole, Importance, SettingsSchema,
};
use achart_core::{Column, ColumnMeta, ColumnValues, Dataset, Licence, LicenceRule, Timestamp};
use achart_draw::text::{Boundary, Measure, Metrics, Run};
use achart_draw::theme::{Mode, Theme};

/// Builds a default dark theme for widget layout tests.
pub(crate) fn dark_theme() -> Theme {
    Theme::new(Mode::Dark)
}

/// Builds a minimal `Field` with default `Primary` importance and no condition.
pub(crate) fn field(name: &str, label: &str, kind: FieldKind) -> Field {
    Field {
        name: String::from(name),
        label: String::from(label),
        kind,
        importance: Importance::Primary,
        help: String::new(),
        when: None,
        local: false,
        aliases: Vec::new(),
        keywords: Vec::new(),
    }
}

/// Builds a minimal manifest with `id` and `permissions`.
pub(crate) fn manifest_with(id: &str, permissions: Vec<Permission>) -> Manifest {
    Manifest {
        id: String::from(id),
        version: String::from("0.1.0"),
        roles: vec![Role::Compute],
        permissions,
        name: None,
        icon: None,
    }
}

/// Builds a sample indicator schema with an Inputs group (`period`, `smooth`) and a Style group
/// (`colour`, `line_style`).
pub(crate) fn indicator_schema() -> SettingsSchema {
    SettingsSchema {
        version: 1,
        groups: vec![
            Group {
                label: String::from("Inputs"),
                role: GroupRole::Inputs,
                fields: vec![
                    field(
                        "period",
                        "Period",
                        FieldKind::Int {
                            default: 14,
                            min: 1,
                            max: 500,
                            step: 1,
                            slider: None,
                            unit: String::from("bars"),
                        },
                    ),
                    field("smooth", "Smooth", FieldKind::Bool { default: false }),
                ],
            },
            Group {
                label: String::from("Style"),
                role: GroupRole::Style,
                fields: vec![
                    field(
                        "colour",
                        "Colour",
                        FieldKind::Colour {
                            default: String::from("#3366ff"),
                        },
                    ),
                    field(
                        "line_style",
                        "Line style",
                        FieldKind::LineStyle {
                            default: String::from("solid"),
                        },
                    ),
                ],
            },
        ],
        presets: Vec::new(),
        steps: Vec::new(),
    }
}

fn numeric_and_toggle_fields() -> Vec<Field> {
    vec![
        field(
            "period",
            "Period",
            FieldKind::Int {
                default: 14,
                min: 1,
                max: 200,
                step: 1,
                slider: None,
                unit: String::new(),
            },
        ),
        field(
            "factor",
            "Factor",
            FieldKind::F64 {
                default: 2.0,
                min: 0.5,
                max: 10.0,
                step: 0.5,
                slider: None,
                unit: String::from("x"),
            },
        ),
        field("active", "Active", FieldKind::Bool { default: true }),
    ]
}

fn choice_and_text_fields() -> Vec<Field> {
    vec![
        field(
            "mode",
            "Mode",
            FieldKind::Choice {
                default: String::from("ema"),
                options: vec![
                    Choice {
                        value: String::from("sma"),
                        label: String::from("Simple"),
                    },
                    Choice {
                        value: String::from("ema"),
                        label: String::from("Exponential"),
                    },
                ],
            },
        ),
        field(
            "colour",
            "Colour",
            FieldKind::Colour {
                default: String::from("#112233"),
            },
        ),
        field(
            "dash",
            "Line",
            FieldKind::LineStyle {
                default: String::from("solid"),
            },
        ),
        field(
            "source",
            "Source",
            FieldKind::Column {
                default: String::from("close"),
                types: Vec::new(),
            },
        ),
        field(
            "label",
            "Label",
            FieldKind::Text {
                default: String::from("main"),
            },
        ),
    ]
}

/// Builds a schema containing every `FieldKind` inside an Inputs group.
pub(crate) fn all_kinds_schema() -> SettingsSchema {
    let mut fields = numeric_and_toggle_fields();
    fields.extend(choice_and_text_fields());
    SettingsSchema {
        version: 1,
        groups: vec![Group {
            label: String::from("Inputs"),
            role: GroupRole::Inputs,
            fields,
        }],
        presets: Vec::new(),
        steps: Vec::new(),
    }
}

/// Builds a simple command with flags.
pub(crate) fn command_with(id: &str, title: &str, flags: CommandFlags) -> Command {
    Command::new(id, title).with_flags(flags)
}

/// Builds an `AppCommand` with default flags and no shortcut or toggle.
pub(crate) fn app_cmd(id: &str, title: &str) -> crate::rows::AppCommand {
    crate::rows::AppCommand {
        command: command_with(id, title, CommandFlags::default()),
        shortcut: None,
        toggled_on: None,
    }
}

/// Builds an `AddPlugin` backed by [`indicator_schema`].
pub(crate) fn add_plugin(
    id: &str,
    name: &str,
    perms: Vec<Permission>,
    place: achart_abi::palette::PanePlace,
) -> crate::rows::AddPlugin {
    crate::rows::AddPlugin {
        plugin_id: String::from(id),
        name: String::from(name),
        aliases: Vec::new(),
        input_aliases: Vec::new(),
        keywords: Vec::new(),
        manifest: manifest_with(id, perms),
        bundled: false,
        installed_at: Timestamp(10),
        schema: indicator_schema(),
        default_place: place,
    }
}

/// Builds an `AskProvider` with the given permissions and sharing mode.
pub(crate) fn ask_provider(
    id: &str,
    name: &str,
    perms: Vec<Permission>,
    sharing: crate::routing::AskSharing,
) -> crate::rows::AskProvider {
    crate::rows::AskProvider {
        plugin_id: String::from(id),
        name: String::from(name),
        manifest: manifest_with(id, perms),
        bundled: false,
        installed_at: Timestamp(10),
        sharing,
    }
}

/// Builds a single-field text schema (`note`) for testing encoded size limits.
pub(crate) fn note_schema() -> SettingsSchema {
    SettingsSchema {
        version: 1,
        groups: vec![Group {
            label: String::from("Inputs"),
            role: GroupRole::Inputs,
            fields: vec![field(
                "note",
                "Note",
                FieldKind::Text {
                    default: String::new(),
                },
            )],
        }],
        presets: Vec::new(),
        steps: Vec::new(),
    }
}

/// Builds an Inputs schema with colour and line-style fields defaulting to `plugin_id`'s tokens.
pub(crate) fn plugin_token_schema(plugin_id: &str) -> SettingsSchema {
    SettingsSchema {
        version: 1,
        groups: vec![Group {
            label: String::from("Inputs"),
            role: GroupRole::Inputs,
            fields: vec![
                field(
                    "colour",
                    "Colour",
                    FieldKind::Colour {
                        default: alloc::format!("{{plugin/{plugin_id}/accent}}"),
                    },
                ),
                field(
                    "dash",
                    "Dash",
                    FieldKind::LineStyle {
                        default: alloc::format!("{{plugin/{plugin_id}/dash}}"),
                    },
                ),
            ],
        }],
        presets: Vec::new(),
        steps: Vec::new(),
    }
}

/// Builds a price `Dataset` with `rows` rows and explicit `licence`.
pub(crate) fn price_dataset(rows: usize, licence: Licence) -> Dataset {
    let times: Vec<Timestamp> = (0..rows)
        .map(|i| Timestamp(i64::try_from(i).unwrap_or(0) * 60_000_000_000))
        .collect();
    let closes: Vec<f64> = (0..rows)
        .map(|i| 100.0 + f64::from(u32::try_from(i).unwrap_or(0)))
        .collect();
    let meta = ColumnMeta {
        licence,
        ..ColumnMeta::default()
    };
    let columns = vec![
        Column::new("time", ColumnValues::Timestamp(times)).with_meta(meta.clone()),
        Column::new("close", ColumnValues::F64(closes)).with_meta(meta),
    ];
    Dataset::new(columns, Some("time")).expect("valid dataset")
}

/// Permissive licence allowing export and redistribution.
pub(crate) fn open_licence() -> Licence {
    Licence {
        export: LicenceRule::Allowed,
        redistribute: LicenceRule::Allowed,
    }
}

/// Monospace test measurer matching `achart-ui`'s `HalfEm`: each char is `0.5 * size` wide.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct HalfEm;

impl Measure for HalfEm {
    fn measure(&self, run: &Run<'_>) -> Metrics {
        let width = run.size * 0.5;
        let mut boundaries = Vec::new();
        let mut x = 0.0;
        for (offset, _) in run.content.char_indices() {
            boundaries.push(Boundary { offset, x });
            x += width;
        }
        boundaries.push(Boundary {
            offset: run.content.len(),
            x,
        });
        Metrics {
            advance: x,
            ascent: run.size * 0.75,
            descent: run.size * 0.25,
            boundaries,
        }
    }
}
