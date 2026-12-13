//! Settings resolving through their layers (ADR 0062), as the host resolves every node and
//! series of the large workspace when it opens.

use achart_abi::settings_schema::ToSchema as _;
use achart_abi::settings_schema::{
    OutOfRange, Rename, StaticChoice, StaticField, StaticGroup, StaticSettingsSchema, Step,
    Transform,
};
use achart_abi::{Settings, SettingsSchema};
use achart_host::{Layer, resolve};

use crate::Error;

/// What the topmost layer of each stack, the node's or series' own, holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    /// Values for the schema's current settings version.
    Current,
    /// Values for the version before, which the resolver migrates first: a rename and a
    /// scaled number.
    Migrated,
    /// Values for a newer version than the schema's, which the resolver keeps but doesn't
    /// apply.
    Newer,
    /// Bytes that don't decode, which the resolver skips.
    Unreadable,
}

impl Variant {
    /// Every one.
    pub const ALL: [Self; 4] = [Self::Current, Self::Migrated, Self::Newer, Self::Unreadable];

    /// The variant's name in benchmark ids.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::Migrated => "migrated",
            Self::Newer => "newer",
            Self::Unreadable => "unreadable",
        }
    }
}

/// The large workspace's nodes and series: 48 and 64 (ADR 0070).
const TARGETS: usize = 48 + 64;

/// Resolving the settings of every node and series of the large workspace, each from a stack of
/// the workspace's layer, its window's, its chart's and its own, the topmost.
#[derive(Clone, Debug)]
pub struct Resolve {
    schema: SettingsSchema,
    /// The values of the workspace's, the window's and the chart's layers, from the bottom.
    shared: [Vec<u8>; 3],
    own: Vec<u8>,
    own_version: u32,
}

impl Resolve {
    /// The stacks whose own layers are `variant`.
    ///
    /// # Errors
    ///
    /// Never for these values; encoding returns a `Result`.
    pub fn new(variant: Variant) -> Result<Self, Error> {
        let encode = |settings: Settings| crate::encode(&settings);
        let shared = [
            encode(
                Settings::new()
                    .with("period", 21_i64)
                    .with("source", "close"),
            )?,
            encode(
                Settings::new()
                    .with("color", "#26a69a")
                    .with("smooth", true),
            )?,
            encode(
                Settings::new()
                    .with("period", 50_i64)
                    .with("level", 70.0)
                    .with("style", "dashed"),
            )?,
        ];
        let current = Settings::new()
            .with("period", 14_i64)
            .with("level", 80.0)
            .with("smooth", false)
            .with("source", "hl2")
            .with("color", "#ef5350");
        let (own, own_version) = match variant {
            Variant::Current => (encode(current)?, VERSION),
            Variant::Migrated => (
                encode(
                    Settings::new()
                        .with("length", 14_i64)
                        .with("level", 0.8)
                        .with("smooth", false)
                        .with("source", "hl2")
                        .with("color", "#ef5350"),
                )?,
                VERSION - 1,
            ),
            Variant::Newer => (encode(current)?, VERSION + 1),
            Variant::Unreadable => (vec![0xc1; 40], VERSION),
        };
        Ok(Self {
            schema: schema(),
            shared,
            own,
            own_version,
        })
    }

    /// Resolves each node's and series' stack. Returns how many warnings the resolver gave, so
    /// the work can't be left out.
    #[must_use]
    pub fn run(&self) -> usize {
        let [workspace, window, chart] = &self.shared;
        let layers = [
            layer("Workspace", VERSION, workspace),
            layer("Window", VERSION, window),
            layer("Chart", VERSION, chart),
            layer("Own", self.own_version, &self.own),
        ];
        (0..TARGETS)
            .map(|_| resolve(&self.schema, &layers).warnings.len())
            .sum()
    }
}

/// The schema's settings version, whose step from the version before renamed `length` to
/// `period` and turned `level` from a share into a percentage.
const VERSION: u32 = 2;

/// An indicator's settings with a field of each common kind.
const FIELDS: StaticSettingsSchema = StaticSettingsSchema {
    groups: &[
        StaticGroup {
            label: "Inputs",
            fields: &[
                StaticField::int("period", "Period", 20, 1..=500, 1),
                StaticField::f64("level", "Level", 70.0, 0.0..=100.0, 1.0),
                StaticField::choice("source", "Source", "close", SOURCES),
                StaticField::bool("smooth", "Smooth", false),
            ],
        },
        StaticGroup {
            label: "Style",
            fields: &[
                StaticField::colour("color", "Colour", "#2962ff"),
                StaticField::choice("style", "Line", "solid", STYLES),
            ],
        },
    ],
};

const SOURCES: &[StaticChoice] = &[
    StaticChoice {
        value: "close",
        label: "Close",
    },
    StaticChoice {
        value: "hl2",
        label: "High and low",
    },
];

const STYLES: &[StaticChoice] = &[
    StaticChoice {
        value: "solid",
        label: "Solid",
    },
    StaticChoice {
        value: "dashed",
        label: "Dashed",
    },
];

fn schema() -> SettingsSchema {
    SettingsSchema {
        version: VERSION,
        steps: vec![Step {
            to: VERSION,
            renames: vec![Rename {
                old: "length".into(),
                new: "period".into(),
            }],
            transforms: vec![Transform::LinearMap {
                field: "level".into(),
                multiply: 100.0,
                offset: 0.0,
                out_of_range: OutOfRange::Clamp,
            }],
            resets: Vec::new(),
        }],
        ..FIELDS.to_schema()
    }
}

fn layer<'a>(name: &'a str, version: u32, values: &'a [u8]) -> Layer<'a> {
    Layer {
        name,
        version,
        values,
    }
}
