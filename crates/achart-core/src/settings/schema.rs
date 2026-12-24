//! The settings schema as a plugin or a native series declares it in its source (ADR 0040,
//! ADR 0062).

use core::ops::RangeInclusive;

use super::{Setting, Settings};
use crate::ColumnType;

/// A settings schema as a plugin or a native series declares it, with lists a `const` can
/// hold.
///
/// Build one with [`StaticSettingsSchema::new`] and its `with_*` methods, or write its fields
/// out. `achart-abi` checks it against ADR 0062's rules and writes it into a plugin's
/// `achart.settings` section at compile time; `achart_abi::settings_schema::SettingsSchema` is
/// the schema as the host reads it.
///
/// ```
/// use achart_core::ColumnType;
/// use achart_core::settings::{StaticField, StaticGroup, StaticSettingsSchema};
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
/// assert_eq!(SMA.groups.len(), 1);
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StaticSettingsSchema {
    /// The settings version, from 1, which the plugin raises with each [`StaticStep`] (ADR 0062).
    pub version: u32,
    /// The groups, in the order a form shows them.
    pub groups: &'static [StaticGroup],
    /// The built-in presets, each setting fields of input groups only.
    pub presets: &'static [StaticPreset],
    /// The steps that migrate older settings, leading to consecutive versions ending at
    /// [`version`](Self::version).
    pub steps: &'static [StaticStep],
}

/// Settings that a form shows together, such as the inputs or the style.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StaticGroup {
    /// What a form shows. Not empty.
    pub label: &'static str,
    /// Whether the fields change what the node computes or only how it looks.
    pub role: GroupRole,
    /// The fields, at least one.
    pub fields: &'static [StaticField],
}

/// What a group's settings change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupRole {
    /// What the node computes, such as a period. Only these may be in a built-in preset.
    Inputs,
    /// Only how the node looks, such as a colour. A panel has none: its looks come from its
    /// plugin tokens (ADR 0060).
    Style,
}

/// One setting: its name, its label, what it holds and the form metadata of ADR 0062. The
/// functions below build each kind and attach importance, help, `when`, `local`, slider ranges
/// and units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StaticField {
    /// The setting's name: 1 to 64 bytes of `a-z`, `0-9`, `.`, `-` and `_`.
    pub name: &'static str,
    /// What a form shows. Not empty.
    pub label: &'static str,
    /// What the setting holds.
    pub kind: StaticFieldKind,
    /// Which of a form's views shows it.
    pub importance: Importance,
    /// A short text an app shows on demand, or empty for none.
    pub help: &'static str,
    /// The values of an earlier bool or choice field the setting applies with, if any.
    pub when: Option<StaticWhen>,
    /// Whether the value stays on this machine: `Some(true)` for local, `Some(false)` for
    /// explicitly not local, and `None` when not stated (encoded as `false`, and refused on
    /// str fields of plugins that ask for `net` or `user-hosts`).
    pub local: Option<bool>,
    /// The slider range for an integer or `f64` field, if any.
    pub slider: Option<StaticSlider>,
    /// A short label for the unit of an integer or `f64` field, such as `bars`, or empty for
    /// none.
    pub unit: &'static str,
    /// Other names search matches as the label, such as `len` for "Length" (ADR 0077).
    pub aliases: &'static [&'static str],
    /// Words search matches below every label and alias, such as `period` for "Length"
    /// (ADR 0077).
    pub keywords: &'static [&'static str],
}

/// Which of a form's views shows a field (ADR 0062).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Importance {
    /// The primary view, a quick panel of the few settings changed most, and the full view.
    Primary,
    /// The full view.
    Secondary,
    /// The full view, behind a switch.
    Advanced,
}

/// The range a form's slider covers, inside the field's limits, so a period from 1 to
/// `u32::MAX` can get a slider from 2 to 200 and still take any value typed in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slider<T> {
    /// The slider's left end, at least the field's min and below `max`. An `f64` one is finite.
    pub min: T,
    /// The slider's right end, at most the field's max. An `f64` one is finite.
    pub max: T,
}

/// A number field's slider range as declared in `const`, inside the field's limits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StaticSlider {
    /// A slider range for an integer field.
    Int(Slider<i64>),
    /// A slider range for an `f64` field.
    F64(Slider<f64>),
}

/// One setting's value as a schema declares it in `const`, for a [`StaticWhen`], a
/// [`StaticPreset`] or a [`StaticValuePair`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StaticValue {
    /// A `bool`.
    Bool(bool),
    /// An integer.
    Int(i64),
    /// An `f64`.
    F64(f64),
    /// A `str`.
    Str(&'static str),
}

/// When a field applies: while an earlier bool or choice field holds one of `values`, as
/// "band width" applies while "bands" is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StaticWhen {
    /// The name of the field it depends on, which comes earlier in the schema and is a bool or
    /// a choice.
    pub field: &'static str,
    /// Values that field can hold. At least one.
    pub values: &'static [StaticValue],
}

/// A built-in preset as a plugin declares it in `const`: a named set of values for input fields
/// (ADR 0062).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StaticPreset {
    /// Its name, which follows the id rule and no other preset of the plugin has.
    pub name: &'static str,
    /// What an app shows, such as `Fast`. Not empty.
    pub label: &'static str,
    /// The input values it sets, each setting's name listed once.
    pub values: &'static [(&'static str, StaticValue)],
}

/// What changed from the settings version before [`to`](StaticStep::to). Renames apply first,
/// then transforms in order, then resets (ADR 0062).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StaticStep {
    /// The settings version the step leads to, from 2.
    pub to: u32,
    /// The settings that changed name.
    pub renames: &'static [StaticRename],
    /// The values to change, in the order they apply, after the renames.
    pub transforms: &'static [StaticTransform],
    /// The settings whose meaning changed, dropped even when they still fit.
    pub resets: &'static [&'static str],
}

/// A setting that changed name in a [`StaticStep`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticRename {
    /// The name before the step.
    pub old: &'static str,
    /// The name after it.
    pub new: &'static str,
}

/// A change to one setting's value in a [`StaticStep`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StaticTransform {
    /// Replaces each value matching a pair's `old` with its `new`, which may be of another
    /// type. Values no pair matches go through unchanged.
    ValueMap {
        /// The setting's name.
        field: &'static str,
        /// The values to replace, each `old` value listed once.
        pairs: &'static [StaticValuePair],
    },
    /// Multiplies a number by `multiply` and adds `offset`. An integer field rounds to the
    /// nearest whole number, halves up.
    LinearMap {
        /// The setting's name.
        field: &'static str,
        /// The factor. Finite.
        multiply: f64,
        /// What is added after multiplying. Finite.
        offset: f64,
        /// What happens to a result outside the field's new limits.
        out_of_range: OutOfRange,
    },
    /// Copies the value of `from` into `field`, as when one period becomes a fast and a slow
    /// one.
    Copy {
        /// The setting that gets the value.
        field: &'static str,
        /// The setting whose value it gets.
        from: &'static str,
    },
}

/// One replacement of a [`StaticTransform::ValueMap`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StaticValuePair {
    /// The value before the step.
    pub old: StaticValue,
    /// The value after it.
    pub new: StaticValue,
}

/// What a linear map does with a result outside the field's limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutOfRange {
    /// Moves it to the nearest limit.
    Clamp,
    /// Drops it, so the field takes its next value down the stack.
    Reset,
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
    /// A colour: `#rrggbb`, `#rrggbbaa`, CSS `oklch(...)`, an engine colour token such as
    /// `{color.series-2}`, or a plugin's own token `{plugin/<plugin>/<token>}`.
    Colour {
        /// The default.
        default: &'static str,
    },
    /// A line style: `"solid"`, `"dashed"`, `"dotted"`, an engine dash token such as
    /// `{dash.series-2}`, or a plugin's own token `{plugin/<plugin>/<token>}`.
    LineStyle {
        /// The default.
        default: &'static str,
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
    /// An empty schema at settings version 1, with no groups, presets or steps.
    pub const EMPTY: Self = Self {
        version: 1,
        groups: &[],
        presets: &[],
        steps: &[],
    };

    /// A schema at settings version 1 with `groups` and no presets or steps.
    #[must_use]
    pub const fn new(groups: &'static [StaticGroup]) -> Self {
        Self {
            groups,
            ..Self::EMPTY
        }
    }

    /// This schema at settings version `version`.
    #[must_use]
    pub const fn with_version(mut self, version: u32) -> Self {
        self.version = version;
        self
    }

    /// This schema with built-in `presets`.
    #[must_use]
    pub const fn with_presets(mut self, presets: &'static [StaticPreset]) -> Self {
        self.presets = presets;
        self
    }

    /// This schema with migration `steps`.
    #[must_use]
    pub const fn with_steps(mut self, steps: &'static [StaticStep]) -> Self {
        self.steps = steps;
        self
    }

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

impl StaticGroup {
    /// An input group, whose fields change what the node computes.
    #[must_use]
    pub const fn inputs(label: &'static str, fields: &'static [StaticField]) -> Self {
        Self {
            label,
            role: GroupRole::Inputs,
            fields,
        }
    }

    /// A style group, whose fields change only how the node looks. A panel plugin or a
    /// command's parameters may have none.
    #[must_use]
    pub const fn style(label: &'static str, fields: &'static [StaticField]) -> Self {
        Self {
            label,
            role: GroupRole::Style,
            fields,
        }
    }

    /// This group with `role`.
    #[must_use]
    pub const fn with_role(mut self, role: GroupRole) -> Self {
        self.role = role;
        self
    }
}

impl StaticValue {
    /// The same value as a [`Setting`].
    #[must_use]
    pub fn to_setting(self) -> Setting {
        match self {
            Self::Bool(value) => Setting::Bool(value),
            Self::Int(value) => Setting::Int(value),
            Self::F64(value) => Setting::F64(value),
            Self::Str(value) => Setting::Str(value.into()),
        }
    }
}

impl StaticPreset {
    /// A built-in preset called `name` and labelled `label` that sets `values`.
    #[must_use]
    pub const fn new(
        name: &'static str,
        label: &'static str,
        values: &'static [(&'static str, StaticValue)],
    ) -> Self {
        Self {
            name,
            label,
            values,
        }
    }
}

impl StaticStep {
    /// A carry-over migration step to settings version `version`, with no changes yet.
    #[must_use]
    pub const fn to(version: u32) -> Self {
        Self {
            to: version,
            renames: &[],
            transforms: &[],
            resets: &[],
        }
    }

    /// This step with `renames`.
    #[must_use]
    pub const fn with_renames(mut self, renames: &'static [StaticRename]) -> Self {
        self.renames = renames;
        self
    }

    /// This step with `transforms`.
    #[must_use]
    pub const fn with_transforms(mut self, transforms: &'static [StaticTransform]) -> Self {
        self.transforms = transforms;
        self
    }

    /// This step with `resets`.
    #[must_use]
    pub const fn with_resets(mut self, resets: &'static [&'static str]) -> Self {
        self.resets = resets;
        self
    }
}

impl StaticRename {
    /// Renames `old` to `new`.
    #[must_use]
    pub const fn new(old: &'static str, new: &'static str) -> Self {
        Self { old, new }
    }
}

impl StaticTransform {
    /// A value map on `field` replacing each pair's `old` with its `new`.
    #[must_use]
    pub const fn value_map(field: &'static str, pairs: &'static [StaticValuePair]) -> Self {
        Self::ValueMap { field, pairs }
    }

    /// A linear map on `field`: `value * multiply + offset`, handling out-of-range results as
    /// `out_of_range` says.
    #[must_use]
    pub const fn linear_map(
        field: &'static str,
        multiply: f64,
        offset: f64,
        out_of_range: OutOfRange,
    ) -> Self {
        Self::LinearMap {
            field,
            multiply,
            offset,
            out_of_range,
        }
    }

    /// Copies the value of `from` into `field`.
    #[must_use]
    pub const fn copy(field: &'static str, from: &'static str) -> Self {
        Self::Copy { field, from }
    }
}

impl StaticValuePair {
    /// Replaces `old` with `new`.
    #[must_use]
    pub const fn new(old: StaticValue, new: StaticValue) -> Self {
        Self { old, new }
    }
}

impl StaticFieldKind {
    /// Whether this kind's setting value is a `str` (`Text`, `Choice`, `Colour`, `LineStyle` or
    /// `Column`).
    #[must_use]
    pub const fn is_str(&self) -> bool {
        match self {
            Self::Text { .. }
            | Self::Choice { .. }
            | Self::Colour { .. }
            | Self::LineStyle { .. }
            | Self::Column { .. } => true,
            Self::Int { .. } | Self::F64 { .. } | Self::Bool { .. } => false,
        }
    }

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
            | Self::LineStyle { default }
            | Self::Column { default, .. } => Setting::Str(default.into()),
        }
    }
}

impl StaticField {
    const fn new(name: &'static str, label: &'static str, kind: StaticFieldKind) -> Self {
        Self {
            name,
            label,
            kind,
            importance: Importance::Secondary,
            help: "",
            when: None,
            local: None,
            slider: None,
            unit: "",
            aliases: &[],
            keywords: &[],
        }
    }

    /// An integer setting in `range`, which a form changes by `step`.
    #[must_use]
    pub const fn int(
        name: &'static str,
        label: &'static str,
        default: i64,
        range: RangeInclusive<i64>,
        step: u64,
    ) -> Self {
        Self::new(
            name,
            label,
            StaticFieldKind::Int {
                default,
                min: *range.start(),
                max: *range.end(),
                step,
            },
        )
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
        Self::new(
            name,
            label,
            StaticFieldKind::F64 {
                default,
                min: *range.start(),
                max: *range.end(),
                step,
            },
        )
    }

    /// A `bool` setting.
    #[must_use]
    pub const fn bool(name: &'static str, label: &'static str, default: bool) -> Self {
        Self::new(name, label, StaticFieldKind::Bool { default })
    }

    /// A setting of any text.
    #[must_use]
    pub const fn text(name: &'static str, label: &'static str, default: &'static str) -> Self {
        Self::new(name, label, StaticFieldKind::Text { default })
    }

    /// A setting that is one of `options`' values.
    #[must_use]
    pub const fn choice(
        name: &'static str,
        label: &'static str,
        default: &'static str,
        options: &'static [StaticChoice],
    ) -> Self {
        Self::new(name, label, StaticFieldKind::Choice { default, options })
    }

    /// A colour setting: `#rrggbb`, `#rrggbbaa`, CSS `oklch(...)`, an engine colour token such
    /// as `"{color.series-2}"`, or a plugin's own token `"{plugin/<plugin>/<token>}"`.
    #[must_use]
    pub const fn colour(name: &'static str, label: &'static str, default: &'static str) -> Self {
        Self::new(name, label, StaticFieldKind::Colour { default })
    }

    /// A line style setting whose default is a literal [`LineStyle`].
    #[must_use]
    pub const fn line_style(name: &'static str, label: &'static str, default: LineStyle) -> Self {
        Self::new(
            name,
            label,
            StaticFieldKind::LineStyle {
                default: default.name(),
            },
        )
    }

    /// A line style setting whose default is a line style name, an engine dash token such as
    /// `"{dash.series-2}"`, or a plugin's own token `"{plugin/<plugin>/<token>}"`.
    #[must_use]
    pub const fn line_style_token(
        name: &'static str,
        label: &'static str,
        default: &'static str,
    ) -> Self {
        Self::new(name, label, StaticFieldKind::LineStyle { default })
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
        Self::new(name, label, StaticFieldKind::Column { default, types })
    }

    /// Marks this field [`Importance::Primary`], shown in a form's primary view as well as its
    /// full view.
    #[must_use]
    pub const fn primary(self) -> Self {
        self.with_importance(Importance::Primary)
    }

    /// Marks this field [`Importance::Secondary`], shown in a form's full view.
    #[must_use]
    pub const fn secondary(self) -> Self {
        self.with_importance(Importance::Secondary)
    }

    /// Marks this field [`Importance::Advanced`], kept behind a switch in a form's full view.
    #[must_use]
    pub const fn advanced(self) -> Self {
        self.with_importance(Importance::Advanced)
    }

    /// Sets which of a form's views shows this field.
    #[must_use]
    pub const fn with_importance(mut self, importance: Importance) -> Self {
        self.importance = importance;
        self
    }

    /// Sets the short help text an app shows on demand for this field.
    #[must_use]
    pub const fn with_help(mut self, help: &'static str) -> Self {
        self.help = help;
        self
    }

    /// Sets other names search matches as this field's label: at most 4, each 1 to 32 bytes
    /// (ADR 0077).
    ///
    /// On a source, the alias `timeframe` also marks the choice that picks its timeframe, such as
    /// an `interval`. If each value is a timeframe as a chart names it (a count, then `t` for
    /// ticks, `s`, `m`, `h`, `d` or `w`, or `M` for months), the host sets it when the user picks
    /// a timeframe for the chart, and the chart's shell offers the choices (ADR 0064).
    #[must_use]
    pub const fn with_aliases(mut self, aliases: &'static [&'static str]) -> Self {
        self.aliases = aliases;
        self
    }

    /// Sets words search matches below every label and alias, such as `period` for a field
    /// labelled "Length": at most 8, each 1 to 32 bytes (ADR 0077).
    #[must_use]
    pub const fn with_keywords(mut self, keywords: &'static [&'static str]) -> Self {
        self.keywords = keywords;
        self
    }

    /// Sets the condition under which this field applies: while the earlier bool or choice
    /// field called `field` holds one of `values`.
    #[must_use]
    pub const fn with_when(mut self, field: &'static str, values: &'static [StaticValue]) -> Self {
        self.when = Some(StaticWhen { field, values });
        self
    }

    /// Marks this field local: its value stays on this machine and never goes into share files.
    #[must_use]
    pub const fn local(mut self) -> Self {
        self.local = Some(true);
        self
    }

    /// Explicitly marks this field not local, so its value may go into share files. Required on
    /// str fields of plugins that ask for `net` or `user-hosts` unless marked [`local`](Self::local).
    #[must_use]
    pub const fn not_local(mut self) -> Self {
        self.local = Some(false);
        self
    }

    /// Sets the unit shown beside an integer or `f64` field, such as `"bars"` or `"%"`.
    #[must_use]
    pub const fn with_unit(mut self, unit: &'static str) -> Self {
        self.unit = unit;
        self
    }

    /// Sets the slider range of an integer field. Must lie inside the field's limits with its
    /// start below its end.
    #[must_use]
    pub const fn with_int_slider(mut self, range: RangeInclusive<i64>) -> Self {
        self.slider = Some(StaticSlider::Int(Slider {
            min: *range.start(),
            max: *range.end(),
        }));
        self
    }

    /// Sets the slider range of an `f64` field. Must be finite and lie inside the field's
    /// limits with its start below its end.
    #[must_use]
    pub const fn with_f64_slider(mut self, range: RangeInclusive<f64>) -> Self {
        self.slider = Some(StaticSlider::F64(Slider {
            min: *range.start(),
            max: *range.end(),
        }));
        self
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
    pub const fn from_name(name: &str) -> Option<Self> {
        match name.as_bytes() {
            b"solid" => Some(Self::Solid),
            b"dashed" => Some(Self::Dashed),
            b"dotted" => Some(Self::Dotted),
            _ => None,
        }
    }
}
