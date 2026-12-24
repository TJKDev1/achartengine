//! A plugin's settings schema (ADR 0040): the settings its node takes, with their types, limits,
//! defaults and labels, in groups that a form shows as sections.
//!
//! The SDK writes a [`StaticSettingsSchema`] into the plugin's module at compile time, in the
//! [`SECTION`] custom section, with [`encode_static`]. The host reads it back with
//! [`SettingsSchema::decode`] without running the plugin, and checks a node's [`Settings`]
//! against it with [`SettingsSchema::check`] before it builds the node.
//!
//! Every value is one of the four types [`Settings`] holds, so a schema adds no encoding of its
//! own: a choice, a colour, a line style and a column are each a `str`.
//!
//! # Layout
//!
//! The section holds one MessagePack value, the schema, in ADR 0062's layout:
//!
//! | Value | Encoding |
//! |-------|----------|
//! | Schema | `[version: int, groups: [group, ...], presets: [preset, ...], steps: [step, ...]]` |
//! | Group | `[label: str, role: int, fields: [field, ...]]`, role 0 for inputs and 1 for style |
//! | Field | `[name: str, label: str, kind, importance: int, help: str, when, local: bool]` |
//! | Field with search terms | `[name, label, kind, importance, help, when, local, aliases: [str, ...], keywords: [str, ...]]` |
//! | When | `nil`, or `[field: str, values: [value, ...]]` |
//! | Integer | `[0, default: int, min: int, max: int, step: int, slider, unit: str]` |
//! | `f64` | `[1, default: f64, min: f64, max: f64, step: f64, slider, unit: str]` |
//! | Slider | `nil`, or `[min, max]` of the number's type |
//! | Bool | `[2, default: bool]` |
//! | Text | `[3, default: str]` |
//! | Choice | `[4, default: str, options: [[value: str, label: str], ...]]` |
//! | Colour | `[5, default: str]` |
//! | Line style | `[6, default: str]` |
//! | Column | `[7, default: str, types: [type, ...]]`, with the type tags of the ABI's layout |
//! | Preset | `[name: str, label: str, values: map]` |
//! | Step | `[to: int, renames: [[old, new], ...], transforms: [transform, ...], resets: [name, ...]]` |
//! | Value map | `[0, field: str, pairs: [[old, new], ...]]` |
//! | Linear map | `[1, field: str, multiply: f64, offset: f64, clamp: bool]` |
//! | Copy | `[2, field: str, from: str]` |
//!
//! Importance is 0 for primary, 1 for secondary and 2 for advanced. A value is a bool, an
//! integer, an `f64` or a str, as in [`Settings`]. A colour may be hex, CSS `oklch(...)`, a
//! non-host-only engine colour token `{color.*}`, or the plugin's own token
//! `{plugin/<plugin>/<token>}`; a line style may be `solid`, `dashed`, `dotted`, an engine dash
//! token `{dash.*}`, or the plugin's own token. [`SettingsSchema::decode`] lists the rules a
//! schema must follow.
//!
//! A field may also list aliases and keywords, which search matches besides its label and name:
//! up to [`MAX_ALIASES`] and [`MAX_KEYWORDS`] of 1 to 32 bytes each, as for a command
//! (ADR 0077). A field of 7 values has neither, and one of 9 has at least one.
//!
//! The layout came with ABI version 11 (#314). ADR 0040's, the array of groups alone, is no
//! longer read: a plugin built for version 10 is refused with its manifest.
//!
//! The host reads the section before the user approves the plugin, and checks fields, presets
//! and values against each other, so each list has a limit that keeps those checks short:
//! [`MAX_FIELDS`], [`MAX_OPTIONS`], [`MAX_PRESETS`] and [`MAX_STEPS`], and a column's types
//! list each type at most once. A label is at most [`MAX_LABEL`] bytes, so a form that wraps
//! it on every frame stays quick.
//!
//! A [`StaticSettingsSchema`] declares the whole layout in `const`, and [`check_static`]
//! checks the decoder's rules at compile time.
//!
//! [`MAX_ALIASES`]: crate::commands::MAX_ALIASES
//! [`MAX_KEYWORDS`]: crate::commands::MAX_KEYWORDS

// Each limit of `decode` is a macro as well as a constant, so the error messages here and in
// `declare` can name it with `concat!`, which takes literals only.
macro_rules! max_fields {
    () => {
        256
    };
}
macro_rules! max_options {
    () => {
        256
    };
}
macro_rules! max_presets {
    () => {
        64
    };
}
macro_rules! max_steps {
    () => {
        256
    };
}
macro_rules! max_label {
    () => {
        256
    };
}
macro_rules! column_types {
    () => {
        5
    };
}

mod declare;
mod decode;
mod migration;
mod token;

use achart_core::ColumnType;
use achart_draw::Dash;
use achart_draw::theme::Theme;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::catalog::Timeframe;
use crate::{Setting, Settings};

pub use declare::{
    GroupRole, Importance, LineStyle, Slider, StaticChoice, StaticField, StaticFieldKind,
    StaticGroup, StaticPreset, StaticRename, StaticSettingsSchema, StaticSlider, StaticStep,
    StaticTransform, StaticValue, StaticValuePair, StaticWhen, ToSchema, check_plugin_settings,
    check_static, check_static_for, encode_static, encode_static_for, static_len,
};
pub(crate) use declare::{field_count, has_style_group, write_static_into};
pub use decode::{MAX_FIELDS, MAX_LABEL, MAX_OPTIONS, MAX_PRESETS, MAX_STEPS, StyleGroups};
pub(crate) use decode::{SchemaLimits, read_schema};
pub use migration::{OutOfRange, Rename, Step, Transform, ValuePair, same_setting};

/// The name of the custom section that holds the settings schema.
pub const SECTION: &str = "achart.settings";

/// The alias by which a source marks the setting that picks its timeframe, such as an
/// `interval` ([`SettingsSchema::timeframe_field`]).
pub const TIMEFRAME_ALIAS: &str = "timeframe";

// The tags of `FieldKind`'s variants.
const INT: u64 = 0;
const F64: u64 = 1;
const BOOL: u64 = 2;
const TEXT: u64 = 3;
const CHOICE: u64 = 4;
const COLOUR: u64 = 5;
const LINE_STYLE: u64 = 6;
const COLUMN: u64 = 7;

// The tags of `GroupRole`'s variants.
const INPUTS: u64 = 0;
const STYLE: u64 = 1;

// The tags of `Importance`'s variants.
const PRIMARY: u64 = 0;
const SECONDARY: u64 = 1;
const ADVANCED: u64 = 2;

// The tags of `Transform`'s variants.
const VALUE_MAP: u64 = 0;
const LINEAR_MAP: u64 = 1;
const COPY: u64 = 2;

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

/// One setting.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    /// The setting's name in [`Settings`], such as `period`. It follows
    /// [`valid_id`](crate::manifest::valid_id)'s rule.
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
    /// Other names search matches as it does the label (ADR 0077): at most [`MAX_ALIASES`],
    /// each 1 to [`MAX_ALIAS_BYTES`] bytes.
    ///
    /// [`MAX_ALIASES`]: crate::commands::MAX_ALIASES
    /// [`MAX_ALIAS_BYTES`]: crate::commands::MAX_ALIAS_BYTES
    pub aliases: Vec<String>,
    /// Words search matches below every label and alias (ADR 0077): at most [`MAX_KEYWORDS`],
    /// each 1 to [`MAX_KEYWORD_BYTES`] bytes.
    ///
    /// [`MAX_KEYWORDS`]: crate::commands::MAX_KEYWORDS
    /// [`MAX_KEYWORD_BYTES`]: crate::commands::MAX_KEYWORD_BYTES
    pub keywords: Vec<String>,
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

/// A built-in preset: a named set of values for the plugin's input fields (ADR 0062).
#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    /// Its name, which follows [`valid_id`](crate::manifest::valid_id)'s rule and no other preset of the plugin has.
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
    /// A [`Setting::Str`] that is a colour: `#rrggbb`, `#rrggbbaa`, CSS `oklch(...)`, a
    /// non-host-only engine colour token such as `{color.series-2}`, or the plugin's own token
    /// `{plugin/<plugin>/<token>}`.
    Colour {
        /// The default.
        default: String,
    },
    /// A [`Setting::Str`] that is a [`LineStyle`]'s name, an engine dash token such as
    /// `{dash.series-2}`, or the plugin's own token `{plugin/<plugin>/<token>}`.
    LineStyle {
        /// The default.
        default: String,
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

impl SettingsSchema {
    /// Every field, group by group.
    pub fn fields(&self) -> impl Iterator<Item = &Field> {
        self.groups.iter().flat_map(|group| &group.fields)
    }

    /// The field called `name`, if there is one.
    #[must_use]
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields().find(|field| field.name == name)
    }

    /// The setting that picks the timeframe a source loads, if the schema marks one: the choice in
    /// an input group that has the alias [`TIMEFRAME_ALIAS`] and whose every value is a timeframe
    /// as a chart names it, such as `5m` or `4h` ([`Timeframe::chart_timeframe`]). `None` if there
    /// are several, since nothing says which one a chart's timeframe is.
    ///
    /// The host sets it when a shell sets the timeframe of a chart that shows the source, as long
    /// as the source's other settings meet the setting's [`when`](Field::when) (ADR 0064).
    ///
    /// [`Timeframe::chart_timeframe`]: crate::catalog::Timeframe::chart_timeframe
    #[must_use]
    pub fn timeframe_field(&self) -> Option<&Field> {
        let inputs = self
            .groups
            .iter()
            .filter(|group| group.role == GroupRole::Inputs);
        let mut marked = inputs
            .flat_map(|group| &group.fields)
            .filter(|field| field.picks_timeframe());
        let field = marked.next()?;
        marked.next().is_none().then_some(field)
    }

    /// The timeframes a source can load, as a chart names them, in the order of its
    /// [`timeframe_field`](Self::timeframe_field)'s options. None if it marks no such setting.
    pub fn timeframes(&self) -> impl Iterator<Item = &str> {
        let options = match self.timeframe_field().map(|field| &field.kind) {
            Some(FieldKind::Choice { options, .. }) => options.as_slice(),
            _ => &[],
        };
        options.iter().map(|option| option.value.as_str())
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
    /// Plugin tokens `{plugin/<plugin>/<token>}` aren't accepted without a plugin id; use
    /// [`check_for`](Self::check_for) when checking settings for a plugin.
    ///
    /// # Errors
    ///
    /// [`InvalidSettings`], listing every setting that doesn't fit: first the fields' in the
    /// schema's order, then the unknown ones by name.
    pub fn check(&self, settings: &Settings) -> Result<(), InvalidSettings> {
        self.check_for(settings, None)
    }

    /// As [`check`](Self::check), accepting `plugin`'s own tokens `{plugin/<plugin>/<token>}` in
    /// colour and line-style fields when `plugin` is `Some`.
    ///
    /// # Errors
    ///
    /// As [`check`](Self::check).
    pub fn check_for(
        &self,
        settings: &Settings,
        plugin: Option<&str>,
    ) -> Result<(), InvalidSettings> {
        let mut invalid = Vec::new();
        for group in &self.groups {
            for field in &group.fields {
                if let Err(problem) = field.check_for(settings.get(&field.name), plugin) {
                    invalid.push(InvalidSetting {
                        name: field.name.clone(),
                        problem,
                    });
                }
            }
        }
        for (name, _) in settings.iter() {
            if self.field(name).is_none() {
                invalid.push(InvalidSetting {
                    name: name.into(),
                    problem: Problem::Unknown,
                });
            }
        }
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

impl Field {
    /// Whether this is a choice marked as a source's timeframe, with timeframes to choose from
    /// ([`SettingsSchema::timeframe_field`]).
    fn picks_timeframe(&self) -> bool {
        let FieldKind::Choice { options, .. } = &self.kind else {
            return false;
        };
        self.aliases.iter().any(|alias| alias == TIMEFRAME_ALIAS)
            && options
                .iter()
                .all(|option| Timeframe::read_chart_timeframe(&option.value).is_some())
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
            | FieldKind::LineStyle { default }
            | FieldKind::Column { default, .. } => Setting::Str(default.clone()),
        }
    }

    /// Checks the setting's value, or `None` if it isn't set.
    ///
    /// Plugin tokens `{plugin/<plugin>/<token>}` aren't accepted without a plugin id; use
    /// [`check_for`](Self::check_for) when checking a setting for a plugin.
    ///
    /// # Errors
    ///
    /// The [`Problem`] with the value.
    pub fn check(&self, value: Option<&Setting>) -> Result<(), Problem> {
        self.check_for(value, None)
    }

    /// As [`check`](Self::check), accepting `plugin`'s own tokens `{plugin/<plugin>/<token>}` in
    /// colour and line-style fields when `plugin` is `Some`.
    ///
    /// # Errors
    ///
    /// The [`Problem`] with the value.
    pub fn check_for(&self, value: Option<&Setting>, plugin: Option<&str>) -> Result<(), Problem> {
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
            FieldKind::Colour { .. } => check_colour(as_str(value).ok_or(wrong_type)?, plugin),
            FieldKind::LineStyle { .. } => {
                check_line_style(as_str(value).ok_or(wrong_type)?, plugin)
            }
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

/// The line style a form shows as chosen for `value`, a
/// [line-style field](FieldKind::LineStyle)'s value.
///
/// A style's name gives that style. An engine dash token such as `{dash.series-2}` gives the style
/// with the same pattern as the token has in `theme`.
///
/// `None` means the form shows no style as chosen: the token's pattern matches none of the three
/// styles, the token is a plugin's own, which a theme has no pattern for, or `value` isn't a line
/// style.
#[must_use]
pub fn line_style_shown(value: &str, theme: &Theme) -> Option<LineStyle> {
    let pattern = |value: &str| Dash::from_setting(value).map(|dash| theme.dash(dash));
    let shown = pattern(value)?;
    LineStyle::ALL
        .into_iter()
        .find(|style| pattern(style.name()) == Some(shown))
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
    /// The settings set it, but the schema has no field of this name.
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
    /// A colour that isn't hex, CSS `oklch(...)`, a non-host-only engine colour token, or the
    /// plugin's own token.
    NotAColour,
    /// A line style that isn't a [`LineStyle`] name, an engine dash token, or the plugin's own
    /// token.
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
            Self::Unknown => f.write_str("isn't in the schema"),
            Self::WrongType { expected } => write!(f, "must be {expected}"),
            Self::IntOutOfRange { min, max } => write!(f, "must be from {min} to {max}"),
            Self::F64OutOfRange { min, max } => match (min.is_finite(), max.is_finite()) {
                (true, true) => {
                    write!(f, "must be from {} to {}", plain_f64(*min), plain_f64(*max))
                }
                (true, false) => write!(f, "must be at least {}", plain_f64(*min)),
                (false, true) => write!(f, "must be at most {}", plain_f64(*max)),
                (false, false) => f.write_str("must be a number"),
            },
            Self::NotAnOption => f.write_str("must be one of its options"),
            Self::NotAColour => f.write_str("must be a colour or a colour token"),
            Self::NotALineStyle => {
                f.write_str("must be `solid`, `dashed`, `dotted` or a dash token")
            }
            Self::NoColumn => f.write_str("must name a column"),
        }
    }
}

/// Formats a finite `f64` range bound through `achart-view`'s formatter so error messages don't
/// pull `core::num::flt2dec` into the lite `.wasm` (#527).
fn plain_f64(value: f64) -> String {
    let locale = achart_view::Locale {
        grouping: achart_view::Grouping::None,
        ..achart_view::Locale::default()
    };
    locale.plain_number(Some(value))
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

fn check_colour(value: &str, plugin: Option<&str>) -> Result<(), Problem> {
    check_that(
        token::valid_colour_runtime(value, plugin),
        Problem::NotAColour,
    )
}

fn check_line_style(value: &str, plugin: Option<&str>) -> Result<(), Problem> {
    check_that(
        token::valid_line_style(value, plugin),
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
/// step is at least 1. [`SettingsSchema::decode`] and [`check_static`] share it.
const fn int_fits(default: i64, min: i64, max: i64, step: u64) -> bool {
    min <= default && default <= max && step >= 1
}

/// Whether an `f64` field's limits follow the rules: `min <= default <= max`, which a NaN in any
/// of them fails, and a step that is finite and above 0.
const fn f64_fits(default: f64, min: f64, max: f64, step: f64) -> bool {
    min <= default && default <= max && step > 0.0 && step.is_finite()
}

#[cfg(test)]
mod tests;
