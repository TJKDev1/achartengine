//! The settings schema as a plugin or a native series declares it in its source.

use core::ops::RangeInclusive;

use super::{Setting, Settings};
use crate::ColumnType;

/// A settings schema as a plugin or a native series declares it, with lists a `const` can
/// hold.
///
/// It declares groups and fields. `achart-abi` checks it against ADR 0040's rules and writes it
/// into a plugin's `achart.settings` section at compile time;
/// `achart_abi::settings_schema::SettingsSchema` is the schema as the host reads it.
///
/// ```
/// use achart_core::ColumnType;
/// use achart_core::settings::{StaticField, StaticGroup, StaticSettingsSchema};
///
/// const SMA: StaticSettingsSchema = StaticSettingsSchema {
///     groups: &[StaticGroup {
///         label: "Inputs",
///         fields: &[
///             StaticField::column("column", "Source", "close", &[ColumnType::F64]),
///             StaticField::int("period", "Period", 20, 1..=500, 1),
///         ],
///     }],
/// };
/// assert_eq!(SMA.groups.len(), 1);
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StaticSettingsSchema {
    /// The groups, in the order a form shows them.
    pub groups: &'static [StaticGroup],
}

/// Settings that a form shows together, such as the inputs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StaticGroup {
    /// What a form shows. Not empty.
    pub label: &'static str,
    /// The fields, at least one.
    pub fields: &'static [StaticField],
}

/// One setting: its name, its label and what it holds. The functions below build each kind.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StaticField {
    /// The setting's name: 1 to 64 bytes of `a-z`, `0-9`, `.`, `-` and `_`.
    pub name: &'static str,
    /// What a form shows. Not empty.
    pub label: &'static str,
    /// What the setting holds.
    pub kind: StaticFieldKind,
}

/// What a setting holds, with its default and limits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StaticFieldKind {
    /// An integer.
    Int {
        /// The default.
        default: i64,
        /// The smallest value.
        min: i64,
        /// The largest value.
        max: i64,
        /// The step.
        step: u64,
    },
    /// An `f64`.
    F64 {
        /// The default.
        default: f64,
        /// The smallest value.
        min: f64,
        /// The largest value.
        max: f64,
        /// The step.
        step: f64,
    },
    /// A `bool`.
    Bool {
        /// The default.
        default: bool,
    },
    /// Any text.
    Text {
        /// The default.
        default: &'static str,
    },
    /// One of a list of values.
    Choice {
        /// The default.
        default: &'static str,
        /// The options.
        options: &'static [StaticChoice],
    },
    /// A colour, `#rrggbb` or `#rrggbbaa`.
    Colour {
        /// The default.
        default: &'static str,
    },
    /// A line style.
    LineStyle {
        /// The default.
        default: LineStyle,
    },
    /// The name of a column of the input.
    Column {
        /// The default.
        default: &'static str,
        /// The column types a form offers, or every type if empty.
        types: &'static [ColumnType],
    },
}

/// An option of a choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticChoice {
    /// What the setting holds when this option is picked.
    pub value: &'static str,
    /// What a form shows. Not empty.
    pub label: &'static str,
}

impl StaticSettingsSchema {
    /// Every field's default: the settings "reset to defaults" gives, and what a native series
    /// draws with until the user changes something.
    #[must_use]
    pub fn defaults(&self) -> Settings {
        self.groups
            .iter()
            .flat_map(|group| group.fields)
            .fold(Settings::new(), |settings, field| {
                settings.with(field.name, field.kind.default_value())
            })
    }
}

impl StaticFieldKind {
    /// The default, as the setting holds it.
    #[must_use]
    pub fn default_value(&self) -> Setting {
        match *self {
            Self::Int { default, .. } => Setting::Int(default),
            Self::F64 { default, .. } => Setting::F64(default),
            Self::Bool { default } => Setting::Bool(default),
            Self::Text { default }
            | Self::Choice { default, .. }
            | Self::Colour { default }
            | Self::Column { default, .. } => Setting::Str(default.into()),
            Self::LineStyle { default } => Setting::Str(default.name().into()),
        }
    }
}

impl StaticField {
    /// An integer setting in `range`, which a form changes by `step`.
    #[must_use]
    pub const fn int(
        name: &'static str,
        label: &'static str,
        default: i64,
        range: RangeInclusive<i64>,
        step: u64,
    ) -> Self {
        let kind = StaticFieldKind::Int {
            default,
            min: *range.start(),
            max: *range.end(),
            step,
        };
        Self { name, label, kind }
    }

    /// An `f64` setting in `range`, which a form changes by `step`.
    #[must_use]
    pub const fn f64(
        name: &'static str,
        label: &'static str,
        default: f64,
        range: RangeInclusive<f64>,
        step: f64,
    ) -> Self {
        let kind = StaticFieldKind::F64 {
            default,
            min: *range.start(),
            max: *range.end(),
            step,
        };
        Self { name, label, kind }
    }

    /// A `bool` setting.
    #[must_use]
    pub const fn bool(name: &'static str, label: &'static str, default: bool) -> Self {
        let kind = StaticFieldKind::Bool { default };
        Self { name, label, kind }
    }

    /// A setting of any text.
    #[must_use]
    pub const fn text(name: &'static str, label: &'static str, default: &'static str) -> Self {
        let kind = StaticFieldKind::Text { default };
        Self { name, label, kind }
    }

    /// A setting that is one of `options`' values.
    #[must_use]
    pub const fn choice(
        name: &'static str,
        label: &'static str,
        default: &'static str,
        options: &'static [StaticChoice],
    ) -> Self {
        let kind = StaticFieldKind::Choice { default, options };
        Self { name, label, kind }
    }

    /// A colour setting, `#rrggbb` or `#rrggbbaa`.
    #[must_use]
    pub const fn colour(name: &'static str, label: &'static str, default: &'static str) -> Self {
        let kind = StaticFieldKind::Colour { default };
        Self { name, label, kind }
    }

    /// A line style setting.
    #[must_use]
    pub const fn line_style(name: &'static str, label: &'static str, default: LineStyle) -> Self {
        let kind = StaticFieldKind::LineStyle { default };
        Self { name, label, kind }
    }

    /// A setting that names a column of the node's input, of one of `types`, or of any type if
    /// `types` is empty.
    #[must_use]
    pub const fn column(
        name: &'static str,
        label: &'static str,
        default: &'static str,
        types: &'static [ColumnType],
    ) -> Self {
        let kind = StaticFieldKind::Column { default, types };
        Self { name, label, kind }
    }
}

/// How a line is drawn. A setting holds its [`name`](LineStyle::name), so a saved workspace
/// stays readable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineStyle {
    /// `solid`.
    Solid,
    /// `dashed`.
    Dashed,
    /// `dotted`.
    Dotted,
}

impl LineStyle {
    /// Every line style, in the order a form lists them.
    pub const ALL: [Self; 3] = [Self::Solid, Self::Dashed, Self::Dotted];

    /// The name a setting holds: `solid`, `dashed` or `dotted`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Solid => "solid",
            Self::Dashed => "dashed",
            Self::Dotted => "dotted",
        }
    }

    /// The line style called `name`, if there is one.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|style| style.name() == name)
    }
}
