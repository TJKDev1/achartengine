//! A plugin's settings schema (ADR 0040): the settings its node takes, with their types, limits,
//! defaults and labels, in groups that a form shows as sections.
//!
//! The SDK writes a [`StaticSettingsSchema`] into the plugin's module at compile time, in the
//! [`SECTION`] custom section, with [`StaticSettingsSchema::encode`]. The host reads it back with
//! [`SettingsSchema::decode`] without running the plugin, and checks a node's [`Settings`]
//! against it with [`SettingsSchema::check`] before it builds the node.
//!
//! Every value is one of the four types [`Settings`] holds, so a schema adds no encoding of its
//! own: a choice, a colour, a line style and a column are each a `str`.
//!
//! # Layout
//!
//! The section holds one MessagePack value, the array of groups:
//!
//! | Value | Encoding |
//! |-------|----------|
//! | Schema | `[group, ...]` |
//! | Group | `[label: str, fields: [field, ...]]` |
//! | Field | `[name: str, label: str, kind]` |
//! | Integer | `[0, default: int, min: int, max: int, step: int]` |
//! | `f64` | `[1, default: f64, min: f64, max: f64, step: f64]` |
//! | Bool | `[2, default: bool]` |
//! | Text | `[3, default: str]` |
//! | Choice | `[4, default: str, options: [[value: str, label: str], ...]]` |
//! | Colour | `[5, default: str]` |
//! | Line style | `[6, default: str]` |
//! | Column | `[7, default: str, types: [type, ...]]`, with the type tags of the ABI's layout |
//!
//! [`SettingsSchema::decode`] lists the rules a schema must follow.
//!
//! # ABI version 11's layout
//!
//! ADR 0062 gives the section a new layout, with a settings version, migration steps, built-in
//! presets and what a generated form needs. It ships in ABI version 11 (#314). While
//! `ABI_VERSION` is 10, the host reads the layout above with [`SettingsSchema::decode`], and
//! this one only with [`SettingsSchema::decode_abi_11`]; #314 makes that the section's decoder
//! and drops the layout above.
//!
//! | Value | Encoding |
//! |-------|----------|
//! | Schema | `[version: int, groups: [group, ...], presets: [preset, ...], steps: [step, ...]]` |
//! | Group | `[label: str, role: int, fields: [field, ...]]`, role 0 for inputs and 1 for style |
//! | Field | `[name: str, label: str, kind, importance: int, help: str, when, local: bool]` |
//! | When | `nil`, or `[field: str, values: [value, ...]]` |
//! | Integer | `[0, default: int, min: int, max: int, step: int, slider, unit: str]` |
//! | `f64` | `[1, default: f64, min: f64, max: f64, step: f64, slider, unit: str]` |
//! | Slider | `nil`, or `[min, max]` of the number's type |
//! | Preset | `[name: str, label: str, values: map]` |
//! | Step | `[to: int, renames: [[old, new], ...], transforms: [transform, ...], resets: [name, ...]]` |
//! | Value map | `[0, field: str, pairs: [[old, new], ...]]` |
//! | Linear map | `[1, field: str, multiply: f64, offset: f64, clamp: bool]` |
//! | Copy | `[2, field: str, from: str]` |
//!
//! Importance is 0 for primary, 1 for secondary and 2 for advanced. A value is a bool, an
//! integer, an `f64` or a str, as in [`Settings`]. The other kinds of field keep the encoding
//! of the layout above. Colour and line-style defaults that name a token come with #324; until
//! then ADR 0040's rules apply.
//!
//! The host reads the section before the user approves the plugin, and checks fields, presets
//! and values against each other, so each list has a limit that keeps those checks short:
//! [`MAX_FIELDS`], [`MAX_OPTIONS`], [`MAX_PRESETS`] and [`MAX_STEPS`], and a column's types
//! list each type at most once.
//!
//! A schema read from the layout above has ADR 0062's fields at their defaults: settings
//! version 1, input groups, secondary fields with no help, `when`, unit or slider, and no
//! presets or steps.

mod abi_11;
mod declare;
mod migration;

use achart_core::ColumnType;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::data::read_type;
use crate::manifest::valid_id;
use crate::read::Reader;
use crate::{DecodeError, Setting, Settings};

pub use abi_11::{MAX_FIELDS, MAX_OPTIONS, MAX_PRESETS, MAX_STEPS, StyleGroups};
pub use declare::{StaticChoice, StaticField, StaticFieldKind, StaticGroup, StaticSettingsSchema};
pub use migration::{OutOfRange, Rename, Step, Transform, ValuePair, same_setting};

/// The name of the custom section that holds the settings schema.
pub const SECTION: &str = "achart.settings";

// The tags of `FieldKind`'s variants.
const INT: u64 = 0;
const F64: u64 = 1;
const BOOL: u64 = 2;
const TEXT: u64 = 3;
const CHOICE: u64 = 4;
const COLOUR: u64 = 5;
const LINE_STYLE: u64 = 6;
const COLUMN: u64 = 7;

/// The settings a plugin's node takes, as the host reads them from the module.
///
/// The default is an empty schema at settings version 1.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingsSchema {
    /// The settings version, from 1, which the plugin raises with each [`Step`] (ADR 0062).
    pub version: u32,
    /// The groups, in the order a form shows them. No two fields have the same name.
    pub groups: Vec<Group>,
    /// The built-in presets, each with a name no other has. They set fields of input groups
    /// only, with values that fit.
    pub presets: Vec<Preset>,
    /// The steps that migrate older settings, which lead to consecutive versions ending at
    /// [`version`](Self::version). The oldest version a schema still migrates from is the one
    /// before its first step's; with no steps, it migrates from none.
    pub steps: Vec<Step>,
}

/// Settings that a form shows together, such as the inputs or the style.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// The section's heading, such as `Inputs`. Not empty.
    pub label: String,
    /// Whether the fields change what the node computes or only how it looks.
    pub role: GroupRole,
    /// The fields, in the order a form shows them. At least one.
    pub fields: Vec<Field>,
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

/// One setting.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    /// The setting's name in [`Settings`], such as `period`. It follows
    /// [`valid_id`]'s rule.
    pub name: String,
    /// What a form calls it, such as `Period`. Not empty.
    pub label: String,
    /// Its type, limits and default.
    pub kind: FieldKind,
    /// Which of a form's views shows it.
    pub importance: Importance,
    /// A short text an app shows on demand, or empty for none.
    pub help: String,
    /// The values of an earlier field the setting applies with, if it depends on one.
    pub when: Option<When>,
    /// Whether the value stays on this machine: share files never hold it, and a value for it
    /// in a file being read is ignored, as for a webhook URL with a token in it.
    pub local: bool,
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

/// When a field applies: while an earlier bool or choice field holds one of `values`, as
/// "band width" applies while "bands" is on. A form hides or dims a field that doesn't apply,
/// and its value still resolves and reaches the plugin.
#[derive(Clone, Debug, PartialEq)]
pub struct When {
    /// The name of the field it depends on, which comes earlier in the schema and is a bool or
    /// a choice.
    pub field: String,
    /// Values that field can hold. At least one.
    pub values: Vec<Setting>,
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

/// A built-in preset: a named set of values for the plugin's input fields (ADR 0062).
#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    /// Its name, which follows [`valid_id`]'s rule and no other preset of the plugin has.
    pub name: String,
    /// What an app shows, such as `Fast`. Not empty.
    pub label: String,
    /// The values it sets, each for a field of an input group, and fitting it.
    pub values: Settings,
}

/// What a setting holds, with its default and any limits on it.
///
/// A step is how much a form's arrows or slider change the value. The host doesn't require a
/// value to be on the step's grid, because an `f64` typed in can't always land on it exactly.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldKind {
    /// A [`Setting::Int`] from `min` to `max`, both included.
    Int {
        /// The default, from `min` to `max`.
        default: i64,
        /// The smallest value.
        min: i64,
        /// The largest value.
        max: i64,
        /// The step, at least 1.
        step: u64,
        /// The range a form's slider covers, if it shows one.
        slider: Option<Slider<i64>>,
        /// A short label for the unit, such as `bars`, or empty for none.
        unit: String,
    },
    /// A [`Setting::F64`] from `min` to `max`, both included. Neither is NaN, but either may
    /// be infinite to leave that side open. NaN is never in range.
    F64 {
        /// The default, from `min` to `max`.
        default: f64,
        /// The smallest value.
        min: f64,
        /// The largest value.
        max: f64,
        /// The step, finite and above 0.
        step: f64,
        /// The range a form's slider covers, if it shows one.
        slider: Option<Slider<f64>>,
        /// A short label for the unit, such as `%`, or empty for none.
        unit: String,
    },
    /// A [`Setting::Bool`], which a form shows as a checkbox or a switch.
    Bool {
        /// The default.
        default: bool,
    },
    /// A [`Setting::Str`] of any text.
    Text {
        /// The default.
        default: String,
    },
    /// A [`Setting::Str`] that is one of the options' values.
    Choice {
        /// The default, one of the options' values.
        default: String,
        /// The options, in the order a form lists them. At least one, and no two with the same
        /// value.
        options: Vec<Choice>,
    },
    /// A [`Setting::Str`] that is a colour, `#rrggbb` or `#rrggbbaa` in hex digits of either
    /// case, which [`colour_rgba`] reads.
    Colour {
        /// The default.
        default: String,
    },
    /// A [`Setting::Str`] that is a [`LineStyle`]'s name.
    LineStyle {
        /// The default.
        default: LineStyle,
    },
    /// A [`Setting::Str`] that names a column of the node's input, such as `close` for an SMA.
    ///
    /// The host can't check that the column exists, because a node's settings are checked
    /// before it is wired: the input port the node declares asks for the column, and the graph
    /// refuses an output that lacks it (DESIGN §6.2).
    Column {
        /// The default. Not empty.
        default: String,
        /// The column types a form offers, or every type if empty. Only the form reads them: the
        /// input port the node declares says which type it needs.
        types: Vec<ColumnType>,
    },
}

/// An option of a [`FieldKind::Choice`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    /// What the setting holds when this option is picked, such as `close`.
    pub value: String,
    /// What a form shows, such as `Close`. Not empty.
    pub label: String,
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

impl SettingsSchema {
    /// Decodes the contents of a plugin's [`SECTION`].
    ///
    /// A schema follows these rules, which [`StaticSettingsSchema::check`] applies at compile
    /// time too:
    ///
    /// - Every group has a label and at least one field.
    /// - Every field has a label and a name that follows [`valid_id`]'s rule and no other field
    ///   uses.
    /// - An integer's or `f64`'s default is from its min to its max, and none of them is NaN. An
    ///   integer's step is at least 1, and an `f64`'s is finite and above 0.
    /// - A choice's options have labels and values used once, and its default is one of the
    ///   values.
    /// - A colour's default is a colour, and a column's default isn't empty.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one schema that follows the layout and the
    /// rules.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        let len = reader.array("a settings schema: an array of groups")?;
        let mut schema = Self {
            groups: reader.vec_for(len),
            ..Self::default()
        };
        for _ in 0..len {
            let group = read_group(&mut reader, &schema)?;
            schema.groups.push(group);
        }
        reader.end()?;
        Ok(schema)
    }

    /// Every field, group by group.
    pub fn fields(&self) -> impl Iterator<Item = &Field> {
        self.groups.iter().flat_map(|group| &group.fields)
    }

    /// The field called `name`, if there is one.
    #[must_use]
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields().find(|field| field.name == name)
    }

    /// Every setting at its default, which is what "reset to defaults" gives.
    #[must_use]
    pub fn defaults(&self) -> Settings {
        self.fields().fold(Settings::new(), |settings, field| {
            settings.with(field.name.as_str(), field.default_value())
        })
    }

    /// `settings` with each setting it lacks at its default, such as a setting added in a newer
    /// version of the plugin than the one that saved them. Settings it has stay as they are.
    #[must_use]
    pub fn fill_defaults(&self, settings: Settings) -> Settings {
        self.fields().fold(settings, |filled, field| {
            if filled.get(&field.name).is_some() {
                filled
            } else {
                filled.with(field.name.as_str(), field.default_value())
            }
        })
    }

    /// The names of the settings in `settings` that the schema has no field for, in byte order.
    pub fn unknown<'a>(&self, settings: &'a Settings) -> impl Iterator<Item = &'a str> {
        settings
            .iter()
            .map(|(name, _)| name)
            .filter(|name| self.field(name).is_none())
    }

    /// Checks `settings` against the schema: each field's setting must be there and fit it, and
    /// there must be no setting the schema doesn't have.
    ///
    /// # Errors
    ///
    /// [`InvalidSettings`], listing every setting that doesn't fit: first the fields' in the
    /// schema's order, then the unknown ones by name.
    pub fn check(&self, settings: &Settings) -> Result<(), InvalidSettings> {
        let unknown = self.unknown(settings).map(|name| InvalidSetting {
            name: name.into(),
            problem: Problem::Unknown,
        });
        let invalid: Vec<InvalidSetting> = self
            .fields()
            .filter_map(|field| {
                let problem = field.check(settings.get(&field.name)).err()?;
                Some(InvalidSetting {
                    name: field.name.clone(),
                    problem,
                })
            })
            .chain(unknown)
            .collect();
        if invalid.is_empty() {
            Ok(())
        } else {
            Err(InvalidSettings { invalid })
        }
    }
}

impl Default for SettingsSchema {
    fn default() -> Self {
        Self {
            version: 1,
            groups: Vec::new(),
            presets: Vec::new(),
            steps: Vec::new(),
        }
    }
}

impl Group {
    /// A group of ABI 10's layout, which has no roles, so it reads as inputs.
    fn abi_10(label: String, fields: Vec<Field>) -> Self {
        Self {
            label,
            role: GroupRole::Inputs,
            fields,
        }
    }
}

impl Field {
    /// A field of ABI 10's layout, with the fields ADR 0062 adds at their defaults.
    fn abi_10(name: String, label: String, kind: FieldKind) -> Self {
        Self {
            name,
            label,
            kind,
            importance: Importance::Secondary,
            help: String::new(),
            when: None,
            local: false,
        }
    }

    /// The setting's default value.
    #[must_use]
    pub fn default_value(&self) -> Setting {
        match &self.kind {
            FieldKind::Int { default, .. } => Setting::Int(*default),
            FieldKind::F64 { default, .. } => Setting::F64(*default),
            FieldKind::Bool { default } => Setting::Bool(*default),
            FieldKind::Text { default }
            | FieldKind::Choice { default, .. }
            | FieldKind::Colour { default }
            | FieldKind::Column { default, .. } => Setting::Str(default.clone()),
            FieldKind::LineStyle { default } => Setting::Str(default.name().into()),
        }
    }

    /// Checks the setting's value, or `None` if it isn't set.
    ///
    /// # Errors
    ///
    /// The [`Problem`] with the value.
    pub fn check(&self, value: Option<&Setting>) -> Result<(), Problem> {
        let value = value.ok_or(Problem::Missing)?;
        let wrong_type = Problem::WrongType {
            expected: self.kind.expected_type(),
        };
        match &self.kind {
            FieldKind::Int { min, max, .. } => {
                check_int(as_int(value).ok_or(wrong_type)?, *min, *max)
            }
            FieldKind::F64 { min, max, .. } => {
                check_f64(as_f64(value).ok_or(wrong_type)?, *min, *max)
            }
            FieldKind::Bool { .. } => as_bool(value).map(|_| ()).ok_or(wrong_type),
            FieldKind::Text { .. } => as_str(value).map(|_| ()).ok_or(wrong_type),
            FieldKind::Choice { options, .. } => {
                check_choice(as_str(value).ok_or(wrong_type)?, options)
            }
            FieldKind::Colour { .. } => check_colour(as_str(value).ok_or(wrong_type)?),
            FieldKind::LineStyle { .. } => check_line_style(as_str(value).ok_or(wrong_type)?),
            FieldKind::Column { .. } => check_column(as_str(value).ok_or(wrong_type)?),
        }
    }
}

impl FieldKind {
    /// The type of [`Setting`] the field holds, as an error says it.
    fn expected_type(&self) -> &'static str {
        match self {
            Self::Int { .. } => "an integer",
            Self::F64 { .. } => "an f64",
            Self::Bool { .. } => "a bool",
            Self::Text { .. }
            | Self::Choice { .. }
            | Self::Colour { .. }
            | Self::LineStyle { .. }
            | Self::Column { .. } => "a str",
        }
    }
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

/// The red, green, blue and alpha bytes of a colour written `#rrggbb` or `#rrggbbaa`, in hex
/// digits of either case, or `None` if `value` isn't one. Without the alpha digits the colour
/// is opaque, alpha 255.
#[must_use]
pub const fn colour_rgba(value: &str) -> Option<[u8; 4]> {
    let [b'#', digits @ ..] = value.as_bytes() else {
        return None;
    };
    if digits.len() != 6 && digits.len() != 8 {
        return None;
    }
    let mut rgba = [0, 0, 0, 0xff];
    let mut channel = 0;
    let mut rest = digits;
    while let [high, low, tail @ ..] = rest {
        let (Some(high), Some(low)) = (hex_digit(*high), hex_digit(*low)) else {
            return None;
        };
        if let Some((_, [slot, ..])) = rgba.split_at_mut_checked(channel) {
            *slot = high * 16 + low;
        }
        channel += 1;
        rest = tail;
    }
    Some(rgba)
}

/// The value of a hex digit of either case.
const fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Why settings don't fit their schema.
#[derive(Clone, Debug, PartialEq)]
pub struct InvalidSettings {
    /// Each setting that doesn't fit. At least one.
    pub invalid: Vec<InvalidSetting>,
}

/// A setting that doesn't fit its schema.
#[derive(Clone, Debug, PartialEq)]
pub struct InvalidSetting {
    /// The setting's name.
    pub name: String,
    /// What is wrong with it.
    pub problem: Problem,
}

/// What is wrong with a setting.
#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    /// The schema has a field of this name, but the node's settings don't set it.
    Missing,
    /// The node's settings set it, but the schema has no field of this name.
    Unknown,
    /// Its type isn't the one its field holds.
    WrongType {
        /// The type the field holds, such as "an integer".
        expected: &'static str,
    },
    /// An integer outside its field's range.
    IntOutOfRange {
        /// The smallest value the field takes.
        min: i64,
        /// The largest value the field takes.
        max: i64,
    },
    /// An `f64` outside its field's range, or NaN.
    F64OutOfRange {
        /// The smallest value the field takes.
        min: f64,
        /// The largest value the field takes.
        max: f64,
    },
    /// A choice that isn't one of the options' values.
    NotAnOption,
    /// A colour that isn't `#rrggbb` or `#rrggbbaa`.
    NotAColour,
    /// A line style that isn't one of [`LineStyle`]'s names.
    NotALineStyle,
    /// An empty column name.
    NoColumn,
}

impl fmt::Display for InvalidSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut separator = "";
        for setting in &self.invalid {
            write!(f, "{separator}{setting}")?;
            separator = "; ";
        }
        Ok(())
    }
}

impl core::error::Error for InvalidSettings {}

impl fmt::Display for InvalidSetting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the setting `{}` {}", self.name, self.problem)
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("is missing"),
            Self::Unknown => f.write_str("isn't a setting the plugin takes"),
            Self::WrongType { expected } => write!(f, "must be {expected}"),
            Self::IntOutOfRange { min, max } => write!(f, "must be from {min} to {max}"),
            Self::F64OutOfRange { min, max } => match (min.is_finite(), max.is_finite()) {
                (true, true) => write!(f, "must be from {min} to {max}"),
                (true, false) => write!(f, "must be at least {min}"),
                (false, true) => write!(f, "must be at most {max}"),
                (false, false) => f.write_str("must be a number"),
            },
            Self::NotAnOption => f.write_str("must be one of its options"),
            Self::NotAColour => f.write_str("must be a colour, `#rrggbb` or `#rrggbbaa`"),
            Self::NotALineStyle => f.write_str("must be `solid`, `dashed` or `dotted`"),
            Self::NoColumn => f.write_str("must name a column"),
        }
    }
}

fn check_int(value: i64, min: i64, max: i64) -> Result<(), Problem> {
    check_that(
        min <= value && value <= max,
        Problem::IntOutOfRange { min, max },
    )
}

/// Checks an `f64` against its range, which a NaN is never in, since it fails both comparisons.
fn check_f64(value: f64, min: f64, max: f64) -> Result<(), Problem> {
    check_that(
        min <= value && value <= max,
        Problem::F64OutOfRange { min, max },
    )
}

fn check_choice(value: &str, options: &[Choice]) -> Result<(), Problem> {
    let picked = options.iter().any(|option| option.value == value);
    check_that(picked, Problem::NotAnOption)
}

fn check_colour(value: &str) -> Result<(), Problem> {
    check_that(colour_rgba(value).is_some(), Problem::NotAColour)
}

fn check_line_style(value: &str) -> Result<(), Problem> {
    check_that(
        LineStyle::from_name(value).is_some(),
        Problem::NotALineStyle,
    )
}

fn check_column(value: &str) -> Result<(), Problem> {
    check_that(!value.is_empty(), Problem::NoColumn)
}

/// `Ok` if `holds`, or else `problem`.
fn check_that(holds: bool, problem: Problem) -> Result<(), Problem> {
    if holds { Ok(()) } else { Err(problem) }
}

fn as_int(value: &Setting) -> Option<i64> {
    match value {
        Setting::Int(value) => Some(*value),
        Setting::Bool(_) | Setting::F64(_) | Setting::Str(_) => None,
    }
}

fn as_f64(value: &Setting) -> Option<f64> {
    match value {
        Setting::F64(value) => Some(*value),
        Setting::Bool(_) | Setting::Int(_) | Setting::Str(_) => None,
    }
}

fn as_bool(value: &Setting) -> Option<bool> {
    match value {
        Setting::Bool(value) => Some(*value),
        Setting::Int(_) | Setting::F64(_) | Setting::Str(_) => None,
    }
}

fn as_str(value: &Setting) -> Option<&str> {
    match value {
        Setting::Str(value) => Some(value),
        Setting::Bool(_) | Setting::Int(_) | Setting::F64(_) => None,
    }
}

/// Whether an integer field's limits follow the rules: the default is from min to max, and the
/// step is at least 1. [`SettingsSchema::decode`] and [`StaticSettingsSchema::check`] share it.
const fn int_fits(default: i64, min: i64, max: i64, step: u64) -> bool {
    min <= default && default <= max && step >= 1
}

/// Whether an `f64` field's limits follow the rules: `min <= default <= max`, which a NaN in any
/// of them fails, and a step that is finite and above 0.
const fn f64_fits(default: f64, min: f64, max: f64, step: f64) -> bool {
    min <= default && default <= max && step > 0.0 && step.is_finite()
}

/// Which layout of the section a reader follows. ABI version 11 (#314) drops `Abi10`.
#[derive(Clone, Copy)]
enum Layout {
    /// ADR 0040's layout, which the module's table gives.
    Abi10,
    /// ADR 0062's layout, which the module's second table gives.
    Abi11,
}

fn read_group(reader: &mut Reader<'_>, schema: &SettingsSchema) -> Result<Group, DecodeError> {
    reader.fields(2, "a group: an array of 2")?;
    let label = read_label(reader, "a group's label: a str that isn't empty")?;
    let at = reader.at();
    let len = reader.array(EXPECTED_FIELDS)?;
    if len == 0 {
        return Err(malformed(EXPECTED_FIELDS, at));
    }
    let mut group = Group::abi_10(label, reader.vec_for(len));
    for _ in 0..len {
        let at = reader.at();
        let field = read_field(reader)?;
        if name_taken(schema, &group.fields, &field.name) {
            return Err(malformed(EXPECTED_UNIQUE_NAME, at));
        }
        group.fields.push(field);
    }
    Ok(group)
}

const EXPECTED_FIELDS: &str = "a group's fields: an array of at least one";
const EXPECTED_UNIQUE_NAME: &str = "a field: one whose name no other field has";

/// Whether a field of `schema`, or of `group`, the group being read, is called `name`.
fn name_taken(schema: &SettingsSchema, group: &[Field], name: &str) -> bool {
    schema.fields().chain(group).any(|field| field.name == name)
}

fn read_field(reader: &mut Reader<'_>) -> Result<Field, DecodeError> {
    reader.fields(3, "a field: an array of 3")?;
    let name = read_name(reader, EXPECTED_SETTING_NAME)?;
    let label = read_label(reader, EXPECTED_FIELD_LABEL)?;
    Ok(Field::abi_10(
        name,
        label,
        read_kind(reader, Layout::Abi10)?,
    ))
}

const EXPECTED_SETTING_NAME: &str = "a setting's name: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'";
const EXPECTED_FIELD_LABEL: &str = "a field's label: a str that isn't empty";

/// A str that follows [`valid_id`]'s rule, such as a setting's or a preset's name.
fn read_name(reader: &mut Reader<'_>, expected: &'static str) -> Result<String, DecodeError> {
    let at = reader.at();
    let name = reader.str(expected)?;
    if !valid_id(name) {
        return Err(malformed(expected, at));
    }
    Ok(name.into())
}

fn read_kind(reader: &mut Reader<'_>, layout: Layout) -> Result<FieldKind, DecodeError> {
    let at = reader.at();
    let fields = reader.array("a field's kind: an array")?;
    let tag = reader.uint("a field's kind: tag 0 to 7")?;
    // ABI 11 adds a slider and a unit to the numbers.
    let number_fields = match layout {
        Layout::Abi10 => 5,
        Layout::Abi11 => 7,
    };
    match (tag, fields) {
        (INT, len) if len == number_fields => read_int(reader, layout),
        (F64, len) if len == number_fields => read_f64(reader, layout),
        (BOOL, 2) => Ok(FieldKind::Bool {
            default: reader.bool("a bool's default: a bool")?,
        }),
        (TEXT, 2) => Ok(FieldKind::Text {
            default: reader.str("a text's default: a str")?.into(),
        }),
        (CHOICE, 3) => read_choice(reader, layout),
        (COLOUR, 2) => read_colour(reader),
        (LINE_STYLE, 2) => read_line_style(reader),
        (COLUMN, 3) => read_column(reader, layout),
        _ => Err(malformed("a field's kind: tag 0 to 7, with its fields", at)),
    }
}

fn read_int(reader: &mut Reader<'_>, layout: Layout) -> Result<FieldKind, DecodeError> {
    let at = reader.at();
    let default = reader.int("an integer's default: an integer")?;
    let min = reader.int("an integer's min: an integer")?;
    let max = reader.int("an integer's max: an integer")?;
    let step = reader.uint("an integer's step: an integer above 0")?;
    if !int_fits(default, min, max, step) {
        return Err(malformed(
            "an integer field: min <= default <= max, and a step of at least 1",
            at,
        ));
    }
    let (slider, unit) = match layout {
        Layout::Abi10 => (None, String::new()),
        Layout::Abi11 => (
            abi_11::read_int_slider(reader, min, max)?,
            abi_11::read_unit(reader)?,
        ),
    };
    Ok(FieldKind::Int {
        default,
        min,
        max,
        step,
        slider,
        unit,
    })
}

fn read_f64(reader: &mut Reader<'_>, layout: Layout) -> Result<FieldKind, DecodeError> {
    let at = reader.at();
    let default = reader.f64("an f64's default: an f64")?;
    let min = reader.f64("an f64's min: an f64")?;
    let max = reader.f64("an f64's max: an f64")?;
    let step = reader.f64("an f64's step: an f64")?;
    if !f64_fits(default, min, max, step) {
        return Err(malformed(
            "an f64 field: min <= default <= max, none NaN, and a finite step above 0",
            at,
        ));
    }
    let (slider, unit) = match layout {
        Layout::Abi10 => (None, String::new()),
        Layout::Abi11 => (
            abi_11::read_f64_slider(reader, min, max)?,
            abi_11::read_unit(reader)?,
        ),
    };
    Ok(FieldKind::F64 {
        default,
        min,
        max,
        step,
        slider,
        unit,
    })
}

fn read_choice(reader: &mut Reader<'_>, layout: Layout) -> Result<FieldKind, DecodeError> {
    const EXPECTED_OPTION: &str = "an option: [value: str, label: str], with a value used once";
    let default_at = reader.at();
    let default = reader.str("a choice's default: a str")?;
    let len = match layout {
        Layout::Abi10 => reader.array("a choice's options: an array")?,
        Layout::Abi11 => abi_11::read_options_len(reader)?,
    };
    let mut options: Vec<Choice> = reader.vec_for(len);
    for _ in 0..len {
        let at = reader.at();
        reader.fields(2, EXPECTED_OPTION)?;
        let value = reader.str(EXPECTED_OPTION)?;
        let label = read_label(reader, "an option's label: a str that isn't empty")?;
        if options.iter().any(|option| option.value == value) {
            return Err(malformed(EXPECTED_OPTION, at));
        }
        options.push(Choice {
            value: value.into(),
            label,
        });
    }
    if !options.iter().any(|option| option.value == default) {
        return Err(malformed(
            "a choice's default: one of its options' values",
            default_at,
        ));
    }
    Ok(FieldKind::Choice {
        default: default.into(),
        options,
    })
}

fn read_colour(reader: &mut Reader<'_>) -> Result<FieldKind, DecodeError> {
    const EXPECTED: &str = "a colour's default: `#rrggbb` or `#rrggbbaa`";
    let at = reader.at();
    let default = reader.str(EXPECTED)?;
    if colour_rgba(default).is_none() {
        return Err(malformed(EXPECTED, at));
    }
    Ok(FieldKind::Colour {
        default: default.into(),
    })
}

fn read_line_style(reader: &mut Reader<'_>) -> Result<FieldKind, DecodeError> {
    const EXPECTED: &str = "a line style's default: `solid`, `dashed` or `dotted`";
    let at = reader.at();
    let default = LineStyle::from_name(reader.str(EXPECTED)?);
    default
        .map(|default| FieldKind::LineStyle { default })
        .ok_or_else(|| malformed(EXPECTED, at))
}

fn read_column(reader: &mut Reader<'_>, layout: Layout) -> Result<FieldKind, DecodeError> {
    const EXPECTED: &str = "a column's default: a str that isn't empty";
    let at = reader.at();
    let default = reader.str(EXPECTED)?;
    if default.is_empty() {
        return Err(malformed(EXPECTED, at));
    }
    let types = match layout {
        Layout::Abi10 => {
            let len = reader.array("a column's types: an array")?;
            let mut types = reader.vec_for(len);
            for _ in 0..len {
                types.push(read_type(reader)?);
            }
            types
        }
        Layout::Abi11 => abi_11::read_column_types(reader)?,
    };
    Ok(FieldKind::Column {
        default: default.into(),
        types,
    })
}

fn read_label(reader: &mut Reader<'_>, expected: &'static str) -> Result<String, DecodeError> {
    let at = reader.at();
    let label = reader.str(expected)?;
    if label.is_empty() {
        return Err(malformed(expected, at));
    }
    Ok(label.into())
}

fn malformed(expected: &'static str, at: usize) -> DecodeError {
    DecodeError::Malformed { expected, at }
}

#[cfg(test)]
mod tests;
